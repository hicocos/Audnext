//! ABS addresses a bookmark by (book, seconds). The native API uses a stable
//! ID and a versioned track position. Keep both clients on the same records.
use axum::{
    Json, Router,
    extract::{Extension, Path, Request, State},
    http::{HeaderMap, Method, StatusCode},
    routing::{delete, get, post},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::{catalog::resource_id, media::seconds};
use crate::{
    http::{Problem, auth::Api, input::typed_input, playback::INVALID_POSITION},
    pg::{self, catalog, identity::Principal, playback},
};

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/me/bookmarks", get(all))
        .route("/api/me/bookmarks/{id}", get(for_item))
        .route("/api/me/item/{id}/bookmark", post(save).patch(save))
        .route("/api/me/item/{id}/bookmark/{time}", delete(remove))
}

fn value(item: Uuid, ms: i64, title: &str, created: DateTime<Utc>) -> Value {
    let time = if ms % 1000 == 0 {
        json!(ms / 1000)
    } else {
        json!(seconds(ms))
    };
    json!({"libraryItemId": item, "time": time, "title": title, "createdAt": created.timestamp_millis()})
}

pub(super) async fn for_user(
    conn: &mut PgConnection,
    user: Uuid,
    item: Option<Uuid>,
) -> Result<Vec<Value>, Problem> {
    let rows = sqlx::query_as::<_, (Uuid, i64, String, DateTime<Utc>)>(
        "SELECT b.item_id,(b.position->>'book_ms')::bigint,b.note,b.created_at
         FROM user_bookmarks b JOIN catalog_items i USING(item_id)
         JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=b.user_id AND g.can_read
         WHERE b.user_id=$1 AND NOT i.hidden AND ($2::uuid IS NULL OR b.item_id=$2)
         ORDER BY b.created_at,b.bookmark_id",
    )
    .bind(user)
    .bind(item)
    .fetch_all(conn)
    .await
    .map_err(pg::Error::from)?;
    Ok(rows
        .into_iter()
        .map(|(id, ms, title, created)| value(id, ms, &title, created))
        .collect())
}

async fn all(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
) -> Result<Json<Value>, Problem> {
    let mut conn = api.runtime.pg().acquire().await?;
    Ok(Json(
        json!({"bookmarks":for_user(&mut conn,user.user_id,None).await?}),
    ))
}

async fn for_item(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
) -> Result<Json<Value>, Problem> {
    let item = resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    playback::book(&mut tx, user.user_id, item, false).await?;
    let bookmarks = for_user(&mut tx, user.user_id, Some(item)).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(json!({"bookmarks":bookmarks})))
}

#[derive(Deserialize)]
struct Edit {
    time: Timestamp,
    title: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Timestamp {
    Seconds(f64),
    Text(String),
}

fn milliseconds(time: f64) -> Result<i64, Problem> {
    let ms = (time * 1000.0).round();
    if time < 0.0 || !(0.0..=catalog::MAX_SAFE as f64).contains(&ms) {
        return Err(INVALID_POSITION);
    }
    Ok(ms as i64)
}

// A native user can create several notes at the same position. ABS operations
// affect only the most recently edited one, never the whole set.
async fn existing(
    conn: &mut PgConnection,
    user: Uuid,
    item: Uuid,
    ms: i64,
) -> Result<Option<(Uuid, String, DateTime<Utc>)>, Problem> {
    Ok(sqlx::query_as(
        "SELECT bookmark_id,note,created_at FROM user_bookmarks
         WHERE user_id=$1 AND item_id=$2 AND (position->>'book_ms')::bigint=$3
         ORDER BY updated_at DESC,bookmark_id DESC LIMIT 1 FOR UPDATE",
    )
    .bind(user)
    .bind(item)
    .bind(ms)
    .fetch_optional(conn)
    .await
    .map_err(pg::Error::from)?)
}

async fn save(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path(id): Path<String>,
    method: Method,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let item = resource_id(&id)?;
    let headers = request.headers().clone();
    let Edit { time, title } = typed_input(request).await?;
    if !catalog::valid_text(&title, 2048) || title.trim().is_empty() {
        return Err(Problem::InvalidFields);
    }
    let ms = milliseconds(match time {
        Timestamp::Seconds(n) => n,
        Timestamp::Text(s) => s.parse().map_err(|_| Problem::InvalidFields)?,
    })?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &user).await?;
    let version = playback::book(&mut tx, user.user_id, item, true).await?;
    let created = if let Some((id, note, created)) =
        existing(&mut tx, user.user_id, item, ms).await?
    {
        if note != title {
            sqlx::query(
                "UPDATE user_bookmarks SET note=$2,revision=revision+1,updated_at=clock_timestamp()
                         WHERE bookmark_id=$1 AND user_id=$3",
            )
            .bind(id)
            .bind(&title)
            .bind(user.user_id)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
        }
        created
    } else {
        if method == Method::PATCH {
            return Err(Problem::Missing);
        }
        let position = playback::position_at(&mut tx, item, version.ok_or(INVALID_POSITION)?, ms)
            .await?
            .ok_or(INVALID_POSITION)?;
        sqlx::query_scalar(
            "INSERT INTO user_bookmarks(bookmark_id,user_id,item_id,position,note)
             VALUES($1,$2,$3,$4,$5) RETURNING created_at",
        )
        .bind(Uuid::new_v4())
        .bind(user.user_id)
        .bind(item)
        .bind(sqlx::types::Json(position))
        .bind(&title)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?
    };
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(value(item, ms, &title, created)))
}

async fn remove(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    Path((id, time)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<StatusCode, Problem> {
    let item = resource_id(&id)?;
    let ms = milliseconds(time.parse().map_err(|_| Problem::Invalid)?)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &user).await?;
    playback::book(&mut tx, user.user_id, item, true).await?;
    let (id, _, _) = existing(&mut tx, user.user_id, item, ms)
        .await?
        .ok_or(Problem::Missing)?;
    sqlx::query("DELETE FROM user_bookmarks WHERE bookmark_id=$1 AND user_id=$2")
        .bind(id)
        .bind(user.user_id)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::OK)
}
