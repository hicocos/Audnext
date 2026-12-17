use axum::http::StatusCode;
use serde::Serialize;

use super::*;
use crate::http::catalog::{NumberedPage, NumberedQuery, check_page};
use crate::pg::catalog;
use crate::pg::identity::Principal;

#[derive(sqlx::FromRow, Serialize)]
struct Bookmark {
    bookmark_id: Uuid,
    item_id: Uuid,
    revision: i64,
    position: SqlJson<Position>,
    note: String,
    updated_at: DateTime<Utc>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    position: Position,
    note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    expected_revision: i64,
    #[serde(default, deserialize_with = "super::super::books::present")]
    position: Option<Position>,
    #[serde(default, deserialize_with = "super::super::books::present")]
    note: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delete {
    expected_revision: i64,
}

pub(super) async fn list(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<NumberedQuery>, QueryRejection>,
) -> Result<Json<NumberedPage<Value>>, Problem> {
    let item = path_id(path)?;
    let Query(NumberedQuery {
        limit,
        cursor,
        include_total,
    }) = query.map_err(|_| Problem::Invalid)?;
    check_page(limit, cursor.as_deref())?;
    let after = decode_cursor(cursor.as_deref(), "bookmark")?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    store::book(&mut tx, principal.user_id, item, false).await?;
    let rows: Vec<Bookmark> = sqlx::query_as(
        "SELECT * FROM user_bookmarks WHERE user_id=$1 AND item_id=$2
         AND ($3::timestamptz IS NULL OR (updated_at,bookmark_id)<($3,$4))
         ORDER BY updated_at DESC,bookmark_id DESC LIMIT $5",
    )
    .bind(principal.user_id)
    .bind(item)
    .bind(after.map(|r| r.0))
    .bind(after.map(|r| r.1))
    .bind((limit + 1) as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let rows = page(rows, limit, |row| {
        encode_cursor("bookmark", row.updated_at, row.bookmark_id)
    });
    let response = Page {
        items: rows.items.into_iter().map(|row| json!(row)).collect(),
        next_cursor: rows.next_cursor,
    };
    let counts = sqlx::query_as(
        "SELECT count(*),count(*) FILTER (WHERE (updated_at,bookmark_id)>=($3,$4))
         FROM user_bookmarks WHERE user_id=$1 AND item_id=$2",
    )
    .bind(principal.user_id)
    .bind(item)
    .bind(after.map(|r| r.0))
    .bind(after.map(|r| r.1))
    .fetch_one(&mut *tx);
    let response = response
        .numbered(include_total, limit, after.is_none(), counts)
        .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(response))
}

pub(super) async fn create(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let item = path_id(path)?;
    let headers = request.headers().clone();
    let (cmd, digest) = input::<Create>(request).await?;
    if !catalog::valid_text(&cmd.note, 2048) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    store::book(&mut tx, principal.user_id, item, false).await?;
    let receipt = Receipt::new(
        &headers,
        &principal,
        "createBookmark",
        item.to_string(),
        digest,
    )?;
    if let Some(value) = receipt.lookup(&mut tx).await? {
        return Ok((StatusCode::CREATED, Json(value)));
    }
    verify_position(&mut tx, item, cmd.position).await?;
    let bookmark: Bookmark = sqlx::query_as(
        "INSERT INTO user_bookmarks(bookmark_id,user_id,item_id,position,note) VALUES($1,$2,$3,$4,$5) RETURNING *",
    ).bind(Uuid::new_v4()).bind(principal.user_id).bind(item).bind(SqlJson(cmd.position)).bind(cmd.note)
        .fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
    let value = json!(bookmark);
    receipt.save(&mut tx, &value).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((StatusCode::CREATED, Json(value)))
}

type BookmarkPath = Result<Path<(String, String)>, PathRejection>;

fn ids(path: BookmarkPath) -> Result<(Uuid, Uuid), Problem> {
    let Path((item, id)) = path.map_err(|_| Problem::Invalid)?;
    Ok((uuid(&item)?, uuid(&id)?))
}

async fn locked(
    conn: &mut PgConnection,
    principal: &Principal,
    item: Uuid,
    id: Uuid,
    expected: i64,
) -> Result<Bookmark, Problem> {
    let row: Bookmark = sqlx::query_as(
        "SELECT * FROM user_bookmarks WHERE user_id=$1 AND item_id=$2 AND bookmark_id=$3 FOR UPDATE",
    ).bind(principal.user_id).bind(item).bind(id)
        .fetch_optional(conn).await.map_err(pg::Error::from)?.ok_or(Problem::Missing)?;
    if row.revision != expected {
        return Err(Problem::Revision(row.revision));
    }
    Ok(row)
}

pub(super) async fn update(
    State(api): State<Api>,
    path: BookmarkPath,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let (item, id) = ids(path)?;
    let headers = request.headers().clone();
    let (cmd, digest) = input::<Update>(request).await?;
    valid_revision(cmd.expected_revision)?;
    if cmd
        .note
        .as_ref()
        .is_some_and(|note| !catalog::valid_text(note, 2048))
        || (cmd.position.is_none() && cmd.note.is_none())
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    store::book(&mut tx, principal.user_id, item, false).await?;
    let receipt = Receipt::new(
        &headers,
        &principal,
        "updateBookmark",
        format!("{item}/{id}"),
        digest,
    )?;
    if let Some(value) = receipt.lookup(&mut tx).await? {
        return Ok(Json(value));
    }
    let previous = locked(&mut tx, &principal, item, id, cmd.expected_revision).await?;
    if let Some(position) = cmd.position {
        verify_position(&mut tx, item, position).await?;
    }
    let bookmark: Bookmark = sqlx::query_as(
        "UPDATE user_bookmarks SET revision=revision+1,position=$2,note=$3,updated_at=now() WHERE bookmark_id=$1 RETURNING *",
    ).bind(id).bind(SqlJson(cmd.position.unwrap_or(previous.position.0))).bind(cmd.note.unwrap_or(previous.note))
        .fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
    let value = json!(bookmark);
    receipt.save(&mut tx, &value).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(value))
}

pub(super) async fn delete(
    State(api): State<Api>,
    path: BookmarkPath,
    headers: HeaderMap,
    query: Result<Query<Delete>, QueryRejection>,
) -> Result<StatusCode, Problem> {
    let (item, id) = ids(path)?;
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    valid_revision(query.expected_revision)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    store::book(&mut tx, principal.user_id, item, false).await?;
    let receipt = Receipt::new(
        &headers,
        &principal,
        "deleteBookmark",
        format!("{item}/{id}"),
        catalog::digest(
            &json!({"body":null,"query":{"expected_revision":query.expected_revision}}),
        ),
    )?;
    if receipt.lookup(&mut tx).await?.is_some() {
        return Ok(StatusCode::NO_CONTENT);
    }
    locked(&mut tx, &principal, item, id, query.expected_revision).await?;
    sqlx::query("DELETE FROM user_bookmarks WHERE bookmark_id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    receipt.save(&mut tx, &Value::Null).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}
