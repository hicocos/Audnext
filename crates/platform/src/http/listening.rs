pub(super) mod batches;
mod bookmarks;
mod conflicts;
mod removal;
mod skip;

use axum::{
    Json, Router,
    extract::{
        Path, Query, Request, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::HeaderMap,
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, types::Json as SqlJson};
use uuid::Uuid;

use super::{
    Problem,
    auth::{Api, uuid},
    books::{Receipt, input, path_id},
    catalog::{Page, PageQuery, page, page_query},
    playback::INVALID_POSITION,
};
use crate::pg::{
    self,
    catalog::MAX_SAFE,
    playback::{self as store, Position},
};

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .merge(removal::routes())
        .route("/api/v1/items/{item_id}/progress", get(progress))
        .route("/api/v1/items/{item_id}/history", get(history))
        .route(
            "/api/v1/items/{item_id}/skip-settings",
            get(skip::get).put(skip::set),
        )
        .route(
            "/api/v1/items/{item_id}/completion",
            get(completion).put(set_completion),
        )
        .route(
            "/api/v1/items/{item_id}/bookmarks",
            get(bookmarks::list).post(bookmarks::create),
        )
        .route(
            "/api/v1/items/{item_id}/bookmarks/{bookmark_id}",
            axum::routing::patch(bookmarks::update).delete(bookmarks::delete),
        )
        .route("/api/v1/sync/batches", post(batches::commit))
        .route("/api/v1/sync/batches/{batch_id}", get(batches::receipt))
        .route("/api/v1/sync/conflicts", get(conflicts::list))
        .route("/api/v1/sync/conflicts/{conflict_id}", get(conflicts::read))
        .route(
            "/api/v1/sync/conflicts/{conflict_id}/resolve",
            post(conflicts::resolve),
        )
}

async fn progress(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<store::Progress>, Problem> {
    let item = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    store::book(&mut conn, principal.user_id, item, false).await?;
    Ok(Json(
        store::progress(&mut conn, principal.user_id, item).await?,
    ))
}

async fn history(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Page<Value>>, Problem> {
    let item = path_id(path)?;
    let PageQuery { limit, cursor } = page_query(query)?;
    let after = decode_cursor(cursor.as_deref(), "history")?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    store::book(&mut conn, principal.user_id, item, false).await?;
    let rows: Vec<(DateTime<Utc>, Uuid, SqlJson<Value>)> = sqlx::query_as(
        "SELECT committed_at,event_id,entry FROM playback_events
         WHERE user_id=$1 AND item_id=$2 AND entry IS NOT NULL AND NOT hidden_from_history AND ($3::timestamptz IS NULL OR (committed_at,event_id)<($3,$4))
         ORDER BY committed_at DESC,event_id DESC LIMIT $5",
    ).bind(principal.user_id).bind(item).bind(after.map(|v| v.0)).bind(after.map(|v| v.1))
        .bind((limit + 1) as i64).fetch_all(&mut *conn).await.map_err(pg::Error::from)?;
    let rows = page(rows, limit, |(time, id, _)| {
        encode_cursor("history", *time, *id)
    });
    Ok(Json(Page {
        items: rows.items.into_iter().map(|(_, _, v)| v.0).collect(),
        next_cursor: rows.next_cursor,
    }))
}

fn encode_cursor(prefix: &str, time: DateTime<Utc>, id: Uuid) -> String {
    format!("{prefix}.{}.{id}", time.timestamp_micros())
}

fn decode_cursor(
    raw: Option<&str>,
    prefix: &str,
) -> Result<Option<(DateTime<Utc>, Uuid)>, Problem> {
    raw.map(|raw| {
        let (kind, value) = raw.split_once('.').ok_or(Problem::Invalid)?;
        if kind != prefix {
            return Err(Problem::Invalid);
        }
        let (time, id) = value.split_once('.').ok_or(Problem::Invalid)?;
        let time = DateTime::from_timestamp_micros(time.parse().map_err(|_| Problem::Invalid)?)
            .ok_or(Problem::Invalid)?;
        Ok((time, uuid(id)?))
    })
    .transpose()
}

async fn completion(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let item = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    store::book(&mut conn, principal.user_id, item, false).await?;
    let (revision, completed): (i64, bool) = sqlx::query_as(
        "SELECT revision,completed FROM user_completion WHERE user_id=$1 AND item_id=$2",
    )
    .bind(principal.user_id)
    .bind(item)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .unwrap_or_default();
    Ok(Json(
        json!({"item_id":item,"revision":revision,"completed":completed}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Completion {
    expected_revision: i64,
    completed: bool,
}

fn valid_revision(revision: i64) -> Result<(), Problem> {
    (0..=MAX_SAFE)
        .contains(&revision)
        .then_some(())
        .ok_or(Problem::InvalidFields)
}

async fn set_completion(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let item = path_id(path)?;
    let headers = request.headers().clone();
    let (cmd, digest) = input::<Completion>(request).await?;
    valid_revision(cmd.expected_revision)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    store::book(&mut tx, principal.user_id, item, false).await?;
    let receipt = Receipt::new(
        &headers,
        &principal,
        "setCompletion",
        item.to_string(),
        digest,
    )?;
    if let Some(value) = receipt.lookup(&mut tx).await? {
        return Ok(Json(value));
    }
    sqlx::query(
        "INSERT INTO user_completion(user_id,item_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(principal.user_id)
    .bind(item)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let revision: i64 = sqlx::query_scalar(
        "SELECT revision FROM user_completion WHERE user_id=$1 AND item_id=$2 FOR UPDATE",
    )
    .bind(principal.user_id)
    .bind(item)
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if revision != cmd.expected_revision {
        return Err(Problem::Revision(revision));
    }
    let revision = revision + 1;
    sqlx::query(
        "UPDATE user_completion SET revision=$3,completed=$4 WHERE user_id=$1 AND item_id=$2",
    )
    .bind(principal.user_id)
    .bind(item)
    .bind(revision)
    .bind(cmd.completed)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let result = json!({"item_id":item,"revision":revision,"completed":cmd.completed});
    receipt.save(&mut tx, &result).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(result))
}

async fn verify_position(
    conn: &mut PgConnection,
    item: Uuid,
    position: Position,
) -> Result<(), Problem> {
    store::PositionIndex::load(conn, item, position.media_version_id, &[position.track_id])
        .await?
        .includes(position)
        .then_some(())
        .ok_or(INVALID_POSITION)
}
