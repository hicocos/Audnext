//! ABS syncs a cumulative listening duration per local session. Treat these
//! as historical observations, never as a stream of reward-bearing deltas.
use super::media::{book_ms, set_completed};
use crate::{
    http::{
        Problem,
        auth::Api,
        input::typed_input,
        media_access::{self, Channel},
        playback::{INVALID_POSITION, MEDIA_UNAVAILABLE},
    },
    pg::{self, identity::Principal, playback},
};
use axum::{
    Json, Router,
    extract::{Extension, Request, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/session/local", post(single))
        .route("/api/session/local-all", post(batch))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Local {
    id: String,
    library_item_id: Uuid,
    episode_id: Option<String>,
    media_type: Option<String>,
    current_time: f64,
    #[serde(default)]
    start_time: f64,
    #[serde(default)]
    time_listening: f64,
    updated_at: i64,
    started_at: Option<i64>,
}

#[derive(Deserialize)]
struct Batch {
    sessions: Vec<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResultRow {
    id: String,
    success: bool,
    progress_synced: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'static str>,
}
#[derive(Serialize)]
struct Results {
    results: Vec<ResultRow>,
}

async fn single(
    State(api): State<Api>,
    Extension(p): Extension<Principal>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let headers = request.headers().clone();
    let row: Local = typed_input(request).await?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock(&api, &p, &headers, &mut tx).await?;
    save(&mut tx, p.user_id, &row).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::OK)
}

async fn batch(
    State(api): State<Api>,
    Extension(p): Extension<Principal>,
    request: Request,
) -> Result<Json<Results>, Problem> {
    let headers = request.headers().clone();
    let batch: Batch = typed_input(request).await?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock(&api, &p, &headers, &mut tx).await?;
    let limit: i32 = sqlx::query_scalar("SELECT sync_batch FROM account_limits($1)")
        .bind(p.user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    if batch.sessions.len() > limit as usize {
        return Err(Problem::TooLarge);
    }
    let mut results = Vec::with_capacity(batch.sessions.len());
    for raw in batch.sessions {
        let id = raw["id"].as_str().unwrap_or_default().to_owned();
        let result = match serde_json::from_value::<Local>(raw) {
            Ok(row) => save(&mut tx, p.user_id, &row).await,
            Err(_) => Err(Problem::InvalidFields),
        };
        let (progress_synced, error) = match result {
            Ok(synced) => (synced, None),
            Err(Problem::Missing | Problem::Forbidden) => (false, Some("Media item not found")),
            Err(Problem::InvalidFields | Problem::Domain(..) | Problem::Conflict) => {
                (false, Some("Invalid playback session"))
            }
            Err(error) => return Err(error),
        };
        results.push(ResultRow {
            id,
            progress_synced,
            success: error.is_none(),
            error,
        });
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(Results { results }))
}

async fn lock(
    api: &Api,
    p: &Principal,
    headers: &HeaderMap,
    conn: &mut sqlx::Transaction<'_, sqlx::Postgres>,
) -> Result<(), Problem> {
    api.lock_write(conn, headers, p).await?;
    media_access::lock(conn).await?;
    Channel::Audiobookshelf.playback(conn).await?;
    Ok(())
}

async fn save(conn: &mut PgConnection, user: Uuid, row: &Local) -> Result<bool, Problem> {
    let item = row.library_item_id;
    let now = Utc::now();
    if row.episode_id.is_some()
        || row.media_type.as_deref().is_some_and(|v| v != "book")
        || row.id.is_empty()
        || row.id.len() > 128
        || !row
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        || !(0.0..=pg::catalog::MAX_SAFE as f64).contains(&(row.time_listening * 1000.0))
        || row.updated_at < 0
        || row.updated_at > now.timestamp_millis() + 300_000
    {
        return Err(Problem::InvalidFields);
    }
    let ms = (row.time_listening * 1000.0).round() as i64;
    let start = row
        .started_at
        .unwrap_or_else(|| row.updated_at.saturating_sub(ms));
    if start < 0 || start > row.updated_at {
        return Err(Problem::InvalidFields);
    }
    let started = DateTime::from_timestamp_millis(start).ok_or(Problem::InvalidFields)?;
    let updated = DateTime::from_timestamp_millis(row.updated_at).ok_or(Problem::InvalidFields)?;
    let version = playback::playable_book(conn, user, item, true)
        .await?
        .ok_or(MEDIA_UNAVAILABLE)?;
    let duration = playback::duration(conn, item, version).await?;
    let at = book_ms(row.current_time, duration)?;
    let start_ms = book_ms(row.start_time, duration)?;
    let pos = playback::position_at(conn, item, version, at)
        .await?
        .ok_or(INVALID_POSITION)?;
    let prev:Option<(Uuid,Uuid,DateTime<Utc>)>=sqlx::query_as(
        "SELECT item_id,version_id,updated_at FROM abs_local_sessions WHERE user_id=$1 AND local_id=$2")
        .bind(user).bind(&row.id).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
    if let Some((old, edition, stamp)) = prev {
        if old != item || edition != version {
            return Err(Problem::Conflict);
        }
        if stamp >= updated {
            return Ok(false);
        }
    }
    let prior = playback::progress(conn, user, item).await?;
    let stamp = updated.min(now);
    let newer:bool=sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM user_progress WHERE user_id=$1 AND item_id=$2 AND last_confirmed_at>$3)
             OR EXISTS(SELECT FROM user_completion WHERE user_id=$1 AND item_id=$2 AND finished_at>$3)")
        .bind(user).bind(item).bind(stamp).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
    sqlx::query(
        "INSERT INTO abs_local_sessions(user_id,local_id,item_id,version_id,started_at,updated_at,start_ms,book_ms,listened_ms)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)
         ON CONFLICT(user_id,local_id) DO UPDATE SET updated_at=excluded.updated_at,
              book_ms=excluded.book_ms,listened_ms=greatest(abs_local_sessions.listened_ms,excluded.listened_ms)")
        .bind(user).bind(&row.id).bind(item).bind(version).bind(started).bind(updated)
        .bind(start_ms).bind(at).bind(ms.min(row.updated_at-start))
        .execute(&mut *conn).await.map_err(pg::Error::from)?;
    if newer {
        return Ok(false);
    }
    if prior.position != Some(pos) {
        playback::set_progress(conn, user, item, prior.revision + 1, Some(pos)).await?;
    }
    sqlx::query("UPDATE user_progress SET last_confirmed_at=$3,started_at=least(started_at,$4) WHERE user_id=$1 AND item_id=$2")
        .bind(user)
        .bind(item)
        .bind(stamp)
        .bind(started.min(stamp))
        .execute(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    set_completed(conn, user, item, at == duration).await?;
    if at == duration && prior.position != Some(pos) {
        sqlx::query("UPDATE user_completion SET finished_at=$3 WHERE user_id=$1 AND item_id=$2")
            .bind(user)
            .bind(item)
            .bind(stamp)
            .execute(conn)
            .await
            .map_err(pg::Error::from)?;
    }
    Ok(true)
}
