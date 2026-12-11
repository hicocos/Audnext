use axum::{
    Json,
    extract::{
        Path, Query, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderMap, Uri},
};
use serde::{Deserialize, Serialize};
use serde_json::{
    json,
    value::{RawValue, to_raw_value},
};
use sqlx::{PgConnection, types::Json as SqlJson};
use uuid::Uuid;

use crate::pg::{
    self,
    catalog::{Fields, ITEM_VIEW, normalized},
};

use super::manifest::{Endpoint, Manifest, MatchField, MatchOperator, Source, endpoint_name, text};
use super::{Api, Problem, plugin_id, uuid};

const MAX_ITEM_BYTES: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ExportQuery {
    limit: Option<u16>,
    q: Option<String>,
    library_id: Option<String>,
}

#[derive(Serialize)]
pub(super) struct Export {
    items: Vec<Box<RawValue>>,
    has_more: bool,
}

pub(super) async fn export(
    State(api): State<Api>,
    headers: HeaderMap,
    uri: Uri,
    path: Result<Path<(String, String)>, PathRejection>,
    query: Result<Query<ExportQuery>, QueryRejection>,
) -> Result<Json<Export>, Problem> {
    let Path((id, name)) = path.map_err(|_| Problem::Missing)?;
    if !plugin_id(&id) || !endpoint_name(&name) {
        return Err(Problem::Missing);
    }
    let mut conn = api.runtime.pg().acquire().await?;
    let (SqlJson(manifest), revision): (SqlJson<Manifest>, Uuid) =
        sqlx::query_as("SELECT manifest,revision FROM plugin_packages WHERE id=$1 AND enabled")
            .bind(&id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(pg::Error::from)?
            .ok_or(Problem::Missing)?;
    let endpoint = manifest
        .endpoints
        .iter()
        .find(|e| e.name == name)
        .ok_or(Problem::Missing)?;
    let credential = api.credential(&headers, false, true)?;
    let principal = api.authenticate_credential(&mut conn, &credential).await?;

    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let limit = query.limit.unwrap_or(endpoint.limit);
    if !(1..=endpoint.limit).contains(&limit)
        || query.q.as_deref().is_some_and(|q| !text(q, 128))
        || uri.query().is_some_and(|raw| raw.len() > 2048)
    {
        return Err(Problem::Invalid);
    }
    let library = query.library_id.as_deref().map(uuid).transpose()?;
    let books = visible_books(
        &mut conn,
        principal.user_id,
        library,
        endpoint,
        query.q.as_deref(),
        limit,
    )
    .await?;
    // Recheck the revision after reading so a concurrent disable, update, or removal takes effect.
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM plugin_packages WHERE id=$1 AND revision=$2 AND enabled)",
    )
    .bind(id)
    .bind(revision)
    .fetch_one(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    if !active {
        return Err(Problem::Missing);
    }
    drop(conn);

    let count = books.len();
    let mut bytes_remaining = MAX_ITEM_BYTES;
    let mut items = Vec::new();
    for book in books.into_iter().take(usize::from(limit)) {
        let item = book.project(endpoint);
        let bytes = item.get().len() + 1;
        if bytes > bytes_remaining {
            break;
        }
        bytes_remaining -= bytes;
        items.push(item);
    }
    Ok(Json(Export {
        has_more: items.len() < count,
        items,
    }))
}

#[derive(sqlx::FromRow)]
struct Book {
    item_id: Uuid,
    library_id: Uuid,
    title: String,
    duration_ms: Option<i64>,
    availability: String,
    display_fields: SqlJson<Fields>,
}

impl Book {
    fn project(self, endpoint: &Endpoint) -> Box<RawValue> {
        let metadata = &self.display_fields.0;
        let item: serde_json::Map<_, _> = endpoint
            .fields
            .iter()
            .map(|field| {
                let value = match field.source {
                    Source::ItemId => json!(self.item_id),
                    Source::LibraryId => json!(self.library_id),
                    Source::Title => json!(self.title),
                    Source::Description => json!(metadata.description),
                    Source::Authors => json!(metadata.authors.as_deref().unwrap_or_default()),
                    Source::Narrators => json!(metadata.narrators.as_deref().unwrap_or_default()),
                    Source::Series => json!(metadata.series.as_deref().unwrap_or_default()),
                    Source::Tags => json!(metadata.tags.as_deref().unwrap_or_default()),
                    Source::Aliases => json!(metadata.aliases.as_deref().unwrap_or_default()),
                    Source::DurationMs => json!(self.duration_ms),
                    Source::Availability => json!(self.availability),
                };
                (field.name.clone(), value)
            })
            .collect();
        to_raw_value(&item).expect("JSON values serialize")
    }
}

async fn visible_books(
    conn: &mut PgConnection,
    reader: Uuid,
    library: Option<Uuid>,
    endpoint: &Endpoint,
    q: Option<&str>,
    limit: u16,
) -> Result<Vec<Book>, Problem> {
    let mut needles = Vec::new();
    let mut title_only = Vec::new();
    let mut exact = Vec::new();
    for rule in &endpoint.filters {
        needles.push(normalized(&rule.value));
        title_only.push(matches!(rule.field, MatchField::Title));
        exact.push(matches!(rule.operator, MatchOperator::Equals));
    }
    if let Some(q) = q {
        needles.push(normalized(q));
        title_only.push(false);
        exact.push(false);
    }
    // Interpolate only server-defined SQL constants. Every package/caller value is a bind parameter.
    let statement = format!(
        "WITH summary AS ({ITEM_VIEW})
         SELECT s.item_id,s.library_id,s.title,s.duration_ms,s.availability,
                COALESCE(i.metadata->'fields','{{}}') || i.overrides AS display_fields
         FROM summary s JOIN catalog_items i USING(item_id)
         JOIN library_grants g ON g.library_id=s.library_id AND g.user_id=$1 AND g.can_read
         WHERE NOT i.hidden AND i.publication='published' AND ($2::uuid IS NULL OR s.library_id=$2)
           AND NOT EXISTS (
               SELECT FROM unnest($3::text[],$4::boolean[],$5::boolean[]) rule(needle,title_only,exact)
               WHERE NOT EXISTS (
                   SELECT FROM unnest(CASE WHEN rule.title_only THEN ARRAY[i.title_key]
                                           ELSE i.search_fields END) f(candidate)
                   WHERE CASE WHEN rule.exact THEN f.candidate COLLATE \"C\"=rule.needle
                              ELSE strpos(f.candidate COLLATE \"C\",rule.needle)>0 END))
         ORDER BY {} LIMIT $6",
        endpoint.sort.order_by(),
    );
    Ok(sqlx::query_as(&statement)
        .bind(reader)
        .bind(library)
        .bind(needles)
        .bind(title_only)
        .bind(exact)
        .bind(i64::from(limit) + 1)
        .fetch_all(conn)
        .await
        .map_err(pg::Error::from)?)
}
