use axum::{
    Json,
    extract::{
        Path, Query, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::HeaderMap,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    Problem,
    auth::{Api, uuid},
};
use crate::pg::{
    self,
    identity::{self, Device, Library},
};
use axum::http::StatusCode;
use sqlx::Connection;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PageQuery {
    #[serde(default = "default_limit")]
    pub(super) limit: usize,
    pub(super) cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NumberedQuery {
    #[serde(default = "default_limit")]
    pub(super) limit: usize,
    pub(super) cursor: Option<String>,
    #[serde(default)]
    pub(super) include_total: bool,
}

pub(super) fn default_limit() -> usize {
    50
}

#[derive(Serialize)]
pub(super) struct Page<T> {
    pub(super) items: Vec<T>,
    pub(super) next_cursor: Option<String>,
}

#[derive(Serialize)]
pub(super) struct NumberedPage<T> {
    #[serde(flatten)]
    page: Page<T>,
    #[serde(flatten)]
    numbers: Option<PageNumbers>,
}

#[derive(Serialize)]
struct PageNumbers {
    total_pages: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_page: Option<u64>,
}

impl<T> Page<T> {
    /// Count matches and rows up to the cursor in the page's read snapshot.
    /// Skip the count entirely for unnumbered requests and single-page results.
    pub(super) async fn numbered(
        self,
        include_total: bool,
        limit: usize,
        first: bool,
        counts: impl Future<Output = Result<(i64, i64), sqlx::Error>>,
    ) -> Result<NumberedPage<T>, Problem> {
        let numbers = if include_total {
            let (total, skipped) = if first && self.next_cursor.is_none() {
                (self.items.len() as i64, 0)
            } else {
                counts.await.map_err(pg::Error::from)?
            };
            Some(PageNumbers {
                total_pages: (total as u64).div_ceil(limit as u64),
                current_page: (!self.items.is_empty()).then_some(skipped as u64 / limit as u64 + 1),
            })
        } else {
            None
        };
        Ok(NumberedPage {
            page: self,
            numbers,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Devices {
    #[serde(default = "default_limit")]
    limit: usize,
    cursor: Option<String>,
    state: Option<String>,
}

pub(super) async fn devices(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<Devices>, QueryRejection>,
) -> Result<Json<Page<Device>>, Problem> {
    let Query(Devices {
        limit,
        cursor,
        state,
    }) = query.map_err(|_| Problem::Invalid)?;
    check_page(limit, cursor.as_deref())?;
    let revoked = match state.as_deref() {
        None => None,
        Some("active") => Some(false),
        Some("revoked") => Some(true),
        _ => return Err(Problem::Invalid),
    };
    let after = cursor.as_deref().map(device_cursor).transpose()?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let rows = api
        .runtime
        .pg()
        .measure(
            "devices",
            identity::devices(
                &mut conn,
                principal.user_id,
                after,
                (limit + 1) as i64,
                revoked,
            ),
        )
        .await?;
    Ok(Json(page(rows, limit, |device| {
        format!(
            "d2.{}.{}",
            device.device_id,
            device.created_at.timestamp_micros()
        )
    })))
}

pub(super) async fn libraries(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Page<Library>>, Problem> {
    let PageQuery { limit, cursor } = page_query(query)?;
    let after = cursor.as_deref().map(library_cursor).transpose()?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let rows = api
        .runtime
        .pg()
        .measure(
            "libraries",
            identity::libraries(&mut conn, principal.user_id, after, (limit + 1) as i64),
        )
        .await?;
    Ok(Json(page(rows, limit, |library| {
        format!("l2.{}.{}", library.library_id, library.name)
    })))
}

pub(super) async fn library(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Library>, Problem> {
    let Path(id) = path.map_err(|_| Problem::Invalid)?;
    let id = uuid(&id)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let library = api
        .runtime
        .pg()
        .measure(
            "library",
            identity::library(&mut conn, principal.user_id, id),
        )
        .await?;
    Ok(Json(library))
}

pub(super) async fn remove_device(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let id = uuid(&path.map_err(|_| Problem::Invalid)?.0)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    identity::remove_device(&mut tx, principal.user_id, id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ClearDevices {
    state: String,
}

pub(super) async fn clear_devices(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<ClearDevices>, QueryRejection>,
) -> Result<Json<serde_json::Value>, Problem> {
    let Query(input) = query.map_err(|_| Problem::Invalid)?;
    if input.state != "revoked" {
        return Err(Problem::Invalid);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let count = sqlx::query(
        "UPDATE devices SET name='已删除设备',removed_at=clock_timestamp()
        WHERE user_id=$1 AND revoked_at IS NOT NULL AND removed_at IS NULL",
    )
    .bind(principal.user_id)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .rows_affected();
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(serde_json::json!({"removed":count})))
}

pub(super) async fn revoke(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Device>, Problem> {
    let Path(id) = path.map_err(|_| Problem::Invalid)?;
    let id = uuid(&id)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let device = api
        .runtime
        .pg()
        .measure("revoke", identity::revoke(&mut conn, principal.user_id, id))
        .await?;
    Ok(Json(device))
}

pub(super) fn page_query(
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<PageQuery, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    check_page(query.limit, query.cursor.as_deref())?;
    Ok(query)
}

pub(super) fn check_page(limit: usize, cursor: Option<&str>) -> Result<(), Problem> {
    if !(1..=100).contains(&limit)
        || cursor.is_some_and(|cursor| !(1..=1024).contains(&cursor.chars().count()))
    {
        return Err(Problem::Invalid);
    }
    Ok(())
}

fn cursor_parts<'a>(cursor: &'a str, prefix: &str) -> Result<(Uuid, &'a str), Problem> {
    let (id, value) = cursor
        .strip_prefix(prefix)
        .and_then(|rest| rest.split_once('.'))
        .ok_or(Problem::Invalid)?;
    Ok((uuid(id)?, value))
}

fn device_cursor(cursor: &str) -> Result<(DateTime<Utc>, Uuid), Problem> {
    let (id, created) = cursor_parts(cursor, "d2.")?;
    let timestamp = created.parse().map_err(|_| Problem::Invalid)?;
    let created = DateTime::from_timestamp_micros(timestamp).ok_or(Problem::Invalid)?;
    Ok((created, id))
}

pub(super) fn library_cursor(cursor: &str) -> Result<(&str, Uuid), Problem> {
    let (id, name) = cursor_parts(cursor, "l2.")?;
    if !(1..=256).contains(&name.chars().count()) || name.contains('\0') {
        return Err(Problem::Invalid);
    }
    Ok((name, id))
}

pub(super) fn page<T>(mut rows: Vec<T>, limit: usize, cursor: impl Fn(&T) -> String) -> Page<T> {
    let next_cursor = if rows.len() > limit {
        rows.truncate(limit);
        Some(cursor(&rows[limit - 1]))
    } else {
        None
    };
    Page {
        items: rows,
        next_cursor,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_contains_the_last_returned_sort_key_and_is_scoped() {
        let id = Uuid::from_u128(2);
        let rows = ["alpha", "Café.📚", "zulu"];
        let first = page(rows.to_vec(), 2, |name| format!("l2.{id}.{name}"));
        assert_eq!(first.items, ["alpha", "Café.📚"]);
        let next = first.next_cursor.unwrap();
        assert_eq!(library_cursor(&next).unwrap(), ("Café.📚", id));
        assert!(device_cursor(&next).is_err());
        let next_device = format!("d2.{id}.1234567");
        assert_eq!(
            device_cursor(&next_device).unwrap().0.timestamp_micros(),
            1_234_567
        );
        assert!(library_cursor(&next_device).is_err());
    }

    #[test]
    fn cursor_can_carry_a_full_length_unicode_library_name() {
        let id = Uuid::from_u128(2);
        let name = "📚".repeat(256);
        let cursor = format!("l2.{id}.{name}");
        assert!(cursor.chars().count() <= 1024);
        assert_eq!(library_cursor(&cursor).unwrap(), (name.as_str(), id));
        assert!(library_cursor(&format!("{cursor}x")).is_err());
        assert!(library_cursor(&format!("l2.{id}.\0")).is_err());
    }
}
