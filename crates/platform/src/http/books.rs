use std::collections::BTreeSet;

use axum::{
    Json, Router,
    extract::{
        Extension, Path, Query, Request, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode, header},
    routing::{get, patch, post, put},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, FromRow, PgConnection, types::Json as SqlJson};
use uuid::Uuid;

use super::{
    Problem, RequestId,
    auth::{Api, single_header, uuid},
    catalog::{NumberedPage, NumberedQuery, Page, default_limit, page},
    media_access::Channel,
};
use crate::{
    derived::store as derived,
    pg::{
        self,
        catalog::{self, Fields, ITEM_VIEW, ItemSummary, MAX_SAFE, Metadata},
        identity::Principal,
        jobs::{self, Attempt, Job},
        playback,
    },
    scan,
};
mod collections;
mod discovery;
mod home;
mod job_history;
mod track_favorites;

pub(super) fn routes(max_queue: u32) -> Router<Api> {
    Router::new()
        .route("/api/v1/items", get(items))
        .route("/api/v1/discovery", get(discovery))
        .merge(discovery::routes())
        .merge(job_history::routes())
        .merge(collections::routes())
        .merge(track_favorites::routes())
        .route("/api/v1/me/library-home", get(home::get_home))
        .route("/api/v1/items/{item_id}", get(item))
        .route("/api/v1/items/{item_id}/metadata", patch(metadata))
        .route(
            "/api/v1/items/{item_id}/media-versions/{media_version_id}/download",
            get(super::media::downloads::manifest),
        )
        .route("/api/v1/me/shelf", get(shelf))
        .route(
            "/api/v1/me/shelf/{item_id}",
            put(add_shelf).delete(remove_shelf),
        )
        .route(
            "/api/v1/jobs",
            get(list_jobs).post(move |state, request| submit_job(state, request, max_queue)),
        )
        .route("/api/v1/jobs/{job_id}", get(get_job))
        .route("/api/v1/jobs/{job_id}/attempts", get(attempts))
        .route("/api/v1/jobs/{job_id}/cancel", post(cancel))
        .route(
            "/api/v1/jobs/{job_id}/retry",
            post(move |state, path, headers| retry(state, path, headers, max_queue)),
        )
        .route(
            "/api/v1/media/{media_version_id}/{kind}/{resource_id}",
            get(super::media::serve),
        )
        .route(
            "/api/v1/media/{media_version_id}/covers/{resource_id}/{width}",
            get(super::media::thumbnails::serve),
        )
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ItemQuery {
    #[serde(default = "default_limit", skip_serializing)]
    limit: usize,
    #[serde(skip_serializing)]
    cursor: Option<String>,
    #[serde(default, skip_serializing)]
    include_total: bool,
    q: Option<String>,
    library_id: Option<String>,
    author_id: Option<String>,
    narrator_id: Option<String>,
    series_id: Option<String>,
    availability: Option<Availability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sort: Option<discovery::Sort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cards: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    listening: Option<Listening>,
    #[serde(skip_serializing_if = "Option::is_none")]
    has_audio: Option<bool>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Listening {
    InProgress,
    Completed,
    CompletedHistory,
    NotStarted,
}

impl ItemQuery {
    // Both the literal-title query and ranked discovery use these table aliases.
    // Keep filters before pagination so anchors, page sizes and counts agree.
    fn card_filters(&self) -> String {
        let mut sql = String::new();
        if let Some(recorded) = self.has_audio {
            sql.push_str(if recorded { " AND " } else { " AND NOT " });
            sql.push_str("EXISTS (SELECT FROM media_tracks t WHERE t.version_id=i.version_id)");
        }
        if let Some(listening) = self.listening {
            let finished = "EXISTS (SELECT FROM user_completion c
                WHERE c.user_id=$1 AND c.item_id=i.item_id AND c.completed)";
            let started = "EXISTS (SELECT FROM user_progress p
                WHERE p.user_id=$1 AND p.item_id=i.item_id AND p.position IS NOT NULL)";
            match listening {
                Listening::CompletedHistory => sql.push_str(
                    " AND EXISTS (SELECT FROM user_completion c WHERE c.user_id=$1 AND c.item_id=i.item_id
                       AND c.completed AND c.hidden_revision IS DISTINCT FROM c.revision)"
                ),
                Listening::Completed => sql.push_str(&format!(" AND {finished}")),
                Listening::NotStarted => {
                    sql.push_str(&format!(" AND NOT {finished} AND NOT {started}"))
                }
                Listening::InProgress => sql.push_str(&format!(
                    " AND NOT {finished} AND {started} AND coalesce(g.can_play,g.can_read)
                      AND health.reason='available'"
                )),
            }
        }
        sql
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Availability {
    Available,
    Processing,
    Unavailable,
}

impl Availability {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Processing => "processing",
            Self::Unavailable => "unavailable",
        }
    }
}

pub(super) fn cursor_scope(prefix: &str, user: Uuid, filter: impl Serialize) -> String {
    let scope = scan::cover::path_hash(&catalog::digest(&(prefix, user, filter)));
    format!("{prefix}.{scope}.")
}

pub(super) fn time_cursor(
    prefix: &str,
    cursor: Option<&str>,
) -> Result<Option<(Uuid, DateTime<Utc>)>, Problem> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    let (id, micros) = cursor
        .strip_prefix(prefix)
        .and_then(|value| value.split_once('.'))
        .ok_or(Problem::Invalid)?;
    let micros = micros.parse().map_err(|_| Problem::Invalid)?;
    let time = DateTime::from_timestamp_micros(micros).ok_or(Problem::Invalid)?;
    Ok(Some((uuid(id)?, time)))
}

pub(super) fn encode_time_cursor(prefix: &str, id: Uuid, time: DateTime<Utc>) -> String {
    format!("{prefix}{id}.{}", time.timestamp_micros())
}

fn book_cursor(prefix: &str, cursor: &str) -> Result<(Uuid, String), Problem> {
    let (id, title) = cursor
        .strip_prefix(prefix)
        .and_then(|value| value.split_once('.'))
        .ok_or(Problem::Invalid)?;
    if !catalog::valid_text(title, 512) {
        return Err(Problem::Invalid);
    }
    Ok((uuid(id)?, catalog::normalized(title)))
}

async fn discovery(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let result = sqlx::query_scalar(
        "WITH visible AS (
            SELECT i.item_id FROM catalog_items i JOIN library_grants g ON g.library_id=i.library_id
              WHERE g.user_id=$1 AND g.can_read AND NOT i.hidden
         ), authors AS (
            SELECT e.entity_id,e.name,count(*) AS item_count FROM visible v JOIN item_entities a USING(item_id)
            JOIN named_entities e USING(entity_id) WHERE e.kind='authors'
            GROUP BY e.entity_id ORDER BY e.name,e.entity_id LIMIT 50
         ) SELECT jsonb_build_object('item_count',(SELECT count(*) FROM visible),
            'authors',COALESCE((SELECT jsonb_agg(a ORDER BY a.name,a.entity_id) FROM authors a),'[]'))",
    ).bind(principal.user_id).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(result))
}

async fn items(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<ItemQuery>, QueryRejection>,
) -> Result<Json<NumberedPage<Value>>, Problem> {
    let Query(mut query) = query.map_err(|_| Problem::Invalid)?;
    super::catalog::check_page(query.limit, query.cursor.as_deref())?;
    if let Some(q) = query.q.as_mut() {
        if !catalog::valid_text(q, 128) {
            return Err(Problem::Invalid);
        }
        *q = catalog::normalized(q);
    }
    discovery::items(api, headers, query).await
}

/// Fetch metadata only for the already authorized, bounded page, in the same
/// repeatable-read snapshot. Never expose a position from a different edition.
async fn item_page(
    conn: &mut PgConnection,
    user: Uuid,
    cards: Option<bool>,
    series: Option<Uuid>,
    page: Page<ItemSummary>,
) -> Result<Page<Value>, Problem> {
    let mut items: Vec<Value> = page.items.iter().map(ItemSummary::value).collect();
    if cards == Some(true) && !items.is_empty() {
        let ids: Vec<_> = page.items.iter().map(|s| s.item_id).collect();
        let labels: Vec<Value> = sqlx::query_scalar(
            "SELECT jsonb_build_object(
                'authors', ARRAY(SELECT e.name FROM item_entities a JOIN named_entities e USING(entity_id)
                    WHERE a.item_id=i.item_id AND e.kind='authors' ORDER BY e.name,e.entity_id LIMIT 3),
                'narrators', ARRAY(SELECT e.name FROM item_entities a JOIN named_entities e USING(entity_id)
                    WHERE a.item_id=i.item_id AND e.kind='narrators' ORDER BY e.name,e.entity_id LIMIT 3),
                'series_volume', v.volume,
                'has_audio', EXISTS (SELECT FROM media_tracks t WHERE t.version_id=i.version_id),
                'favorite', f.item_id IS NOT NULL,
                'completed', coalesce(c.completed,false),
                'completion_revision', coalesce(c.revision,0),
                'progress_ms', CASE WHEN p.position->>'media_version_id'=i.version_id::text
                                    THEN p.position->'book_ms' END
             )
             FROM unnest($2::uuid[]) WITH ORDINALITY AS page(item_id,ord)
             JOIN catalog_items i USING(item_id)
             LEFT JOIN item_entities v ON v.item_id=i.item_id AND v.entity_id=$3
             LEFT JOIN user_shelf f ON f.item_id=i.item_id AND f.user_id=$1
             LEFT JOIN user_completion c ON c.item_id=i.item_id AND c.user_id=$1
             LEFT JOIN user_progress p ON p.item_id=i.item_id AND p.user_id=$1
             ORDER BY page.ord",
        )
        .bind(user)
        .bind(ids)
        .bind(series)
        .fetch_all(conn)
        .await
        .map_err(pg::Error::from)?;
        for (item, label) in items.iter_mut().zip(labels) {
            item["card"] = label;
        }
    }
    Ok(Page {
        items,
        next_cursor: page.next_cursor,
    })
}

fn optional_id(raw: Option<&str>) -> Result<Option<Uuid>, Problem> {
    raw.map(uuid).transpose()
}

pub(super) fn path_id(path: Result<Path<String>, PathRejection>) -> Result<Uuid, Problem> {
    uuid(&path.map_err(|_| Problem::Invalid)?.0)
}

async fn item(
    State(api): State<Api>,
    headers: HeaderMap,
    channel: Option<Extension<super::AppChannel>>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let mut item = catalog::get_item(&mut conn, principal.user_id, id, false).await?;
    Channel::native(channel.as_deref(), &headers, &principal)
        .apply_to_item(
            &mut conn,
            &mut item,
            super::playback::playback_channel(channel.as_deref(), &headers),
        )
        .await?;
    Ok(Json(item))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    expected_revision: i64,
    fields: Changes,
    #[serde(default)]
    clear_overrides: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Changes {
    #[serde(default, deserialize_with = "present")]
    title: Option<String>,
    #[serde(default, deserialize_with = "present")]
    description: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    author_ids: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    author_names: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    narrator_ids: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    narrator_names: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    series_ids: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    series_names: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    tags: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    aliases: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    work_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    series_volumes: Option<std::collections::BTreeMap<Uuid, Option<i32>>>,
}

pub(super) fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub(super) async fn input<T: serde::de::DeserializeOwned>(
    request: Request,
) -> Result<(T, Vec<u8>), Problem> {
    let (typed, body) = super::input::with_body(request).await?;
    let mut command = json!({"query": {}});
    command["body"] = body;
    Ok((typed, catalog::digest(&command)))
}

pub(super) struct Receipt<'a> {
    principal: &'a Principal,
    operation: &'static str,
    target: String,
    key: &'a str,
    digest: Vec<u8>,
}

impl<'a> Receipt<'a> {
    pub(super) fn new(
        headers: &'a HeaderMap,
        principal: &'a Principal,
        operation: &'static str,
        target: String,
        digest: Vec<u8>,
    ) -> Result<Self, Problem> {
        let key = single_header(headers, http_header())
            .map_err(|_| Problem::Invalid)?
            .ok_or(Problem::Invalid)?;
        if !(16..=128).contains(&key.len())
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        {
            return Err(Problem::Invalid);
        }
        Ok(Self {
            principal,
            operation,
            target,
            key,
            digest,
        })
    }

    pub(super) async fn lookup(&self, conn: &mut PgConnection) -> Result<Option<Value>, pg::Error> {
        self.lock(conn).await?;
        self.read(conn).await
    }

    pub(super) async fn lock(&self, conn: &mut PgConnection) -> Result<(), pg::Error> {
        let scope = format!(
            "{}/{}/{}/{}/{}",
            self.principal.user_id, self.principal.device_id, self.operation, self.target, self.key
        );
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,1))")
            .bind(scope)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    pub(super) async fn read_pair(
        &self,
        other: &Self,
        conn: &mut PgConnection,
    ) -> Result<(Option<Value>, Option<Value>), pg::Error> {
        debug_assert_eq!(self.principal.user_id, other.principal.user_id);
        debug_assert_eq!(self.principal.device_id, other.principal.device_id);
        debug_assert_eq!(self.target, other.target);
        debug_assert_eq!(self.key, other.key);
        let rows: Vec<(String, Vec<u8>, SqlJson<Value>)> = sqlx::query_as(
            "SELECT operation,request_sha256,response FROM catalog_receipts
             WHERE user_id=$1 AND device_id=$2 AND target=$3 AND key=$4 AND operation IN ($5,$6)",
        )
        .bind(self.principal.user_id)
        .bind(self.principal.device_id)
        .bind(&self.target)
        .bind(self.key)
        .bind(self.operation)
        .bind(other.operation)
        .fetch_all(conn)
        .await?;
        let (mut first, mut second) = (None, None);
        for (operation, digest, response) in rows {
            let (output, expected) = if operation == self.operation {
                (&mut first, &self.digest)
            } else {
                (&mut second, &other.digest)
            };
            if digest != *expected {
                return Err(pg::Error::Reused);
            }
            *output = Some(response.0);
        }
        Ok((first, second))
    }

    pub(super) async fn read(&self, conn: &mut PgConnection) -> Result<Option<Value>, pg::Error> {
        let row: Option<(Vec<u8>,SqlJson<Value>)> = sqlx::query_as(
            "SELECT request_sha256,response FROM catalog_receipts WHERE user_id=$1 AND device_id=$2 AND operation=$3 AND target=$4 AND key=$5",
        ).bind(self.principal.user_id).bind(self.principal.device_id).bind(self.operation).bind(&self.target).bind(self.key)
            .fetch_optional(conn).await?;
        match row {
            Some((digest, response)) if digest == self.digest => Ok(Some(response.0)),
            Some(_) => Err(pg::Error::Reused),
            None => Ok(None),
        }
    }

    pub(super) async fn save(
        &self,
        conn: &mut PgConnection,
        response: &(impl Serialize + Sync),
    ) -> Result<(), pg::Error> {
        sqlx::query(
            "INSERT INTO catalog_receipts(user_id,device_id,operation,target,key,request_sha256,response) VALUES($1,$2,$3,$4,$5,$6,$7)",
        ).bind(self.principal.user_id).bind(self.principal.device_id).bind(self.operation).bind(&self.target).bind(self.key)
            .bind(&self.digest).bind(SqlJson(response)).execute(conn).await?;
        Ok(())
    }
}

fn http_header() -> header::HeaderName {
    header::HeaderName::from_static("idempotency-key")
}

async fn edit_names(
    conn: &mut PgConnection,
    ids: Option<Vec<String>>,
    kind: &str,
    principal: &Principal,
    item: Uuid,
) -> Result<Option<Vec<String>>, Problem> {
    let Some(ids) = ids else { return Ok(None) };
    if ids.len() > 64 || ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
        return Err(Problem::InvalidFields);
    }
    let ids = ids
        .iter()
        .map(|id| uuid(id).map_err(|_| Problem::InvalidFields))
        .collect::<Result<Vec<_>, _>>()?;
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT e.name FROM unnest($1::uuid[]) WITH ORDINALITY AS r(id,ord)
         JOIN named_entities e ON e.entity_id=r.id AND kind=$2
         WHERE EXISTS (SELECT 1 FROM item_entities a JOIN catalog_items i USING(item_id)
           LEFT JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$3
           WHERE a.entity_id=e.entity_id AND (a.item_id=$4 OR (g.can_read AND NOT i.hidden)))
         ORDER BY r.ord",
    )
    .bind(&ids)
    .bind(kind)
    .bind(principal.user_id)
    .bind(item)
    .fetch_all(conn)
    .await
    .map_err(pg::Error::from)?;
    if names.len() != ids.len() {
        return Err(Problem::InvalidFields);
    }
    Ok(Some(names))
}

async fn metadata(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let headers = request.headers().clone();
    let channel = request.extensions().get::<super::AppChannel>().copied();
    let playback_allowed = super::playback::playback_channel(channel.as_ref(), &headers);
    let request_id = request.extensions().get::<RequestId>().map(|r| r.0);
    let (edit, digest) = input::<Edit>(request).await?;
    if !(0..=MAX_SAFE).contains(&edit.expected_revision) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let client = Channel::native(channel.as_ref(), &headers, &principal);
    let library = item_library(&mut tx, id).await?;
    let rights: Option<(bool,bool)> = sqlx::query_as(
        "SELECT can_read,COALESCE(can_edit,can_manage) FROM library_grants WHERE user_id=$1 AND library_id=$2",
    ).bind(principal.user_id).bind(library).fetch_optional(&mut *tx).await.map_err(pg::Error::from)?;
    match rights {
        Some((_, true)) => {}
        Some((true, false)) => return Err(Problem::Forbidden),
        _ => return Err(Problem::Missing),
    }
    let receipt = Receipt::new(
        &headers,
        &principal,
        "updateMetadata",
        id.to_string(),
        digest,
    )?;
    if let Some(mut response) = receipt.lookup(&mut tx).await? {
        let current = catalog::get_item(&mut tx, principal.user_id, id, true).await?;
        response["permissions"] = current["permissions"].clone();
        client
            .apply_to_item(&mut tx, &mut response, playback_allowed)
            .await?;
        return Ok(Json(response));
    }
    let (_, revision, base, overrides) = catalog::lock_item(&mut tx, id).await?;
    if revision != edit.expected_revision {
        return Err(Problem::Revision(revision));
    }
    let mut previous_overrides = serde_json::to_value(&overrides.0).expect("serializable fields");
    let clear = edit.clear_overrides;
    if clear.len() > 7
        || clear.iter().collect::<BTreeSet<_>>().len() != clear.len()
        || clear.iter().any(|name| {
            !matches!(
                name.as_str(),
                "title" | "description" | "authors" | "narrators" | "series" | "tags" | "aliases"
            )
        })
    {
        return Err(Problem::InvalidFields);
    }
    for key in &clear {
        previous_overrides
            .as_object_mut()
            .expect("metadata fields object")
            .remove(key);
    }
    let changes = edit.fields;
    if (changes.author_names.is_some() && changes.author_ids.is_some())
        || (changes.narrator_names.is_some() && changes.narrator_ids.is_some())
        || (changes.series_names.is_some() && changes.series_ids.is_some())
    {
        return Err(Problem::InvalidFields);
    }
    let work = changes
        .work_id
        .as_ref()
        .and_then(|value| value.as_deref())
        .map(uuid)
        .transpose()?;
    let volumes = changes.series_volumes.unwrap_or_default();
    if volumes.len() > 64
        || volumes
            .values()
            .flatten()
            .any(|n| !(1..=1_000_000).contains(n))
    {
        return Err(Problem::InvalidFields);
    }
    let fields = Fields {
        title: changes.title,
        description: changes.description,
        tags: changes.tags,
        aliases: changes.aliases,
        authors: changes.author_names.or(edit_names(
            &mut tx,
            changes.author_ids,
            "authors",
            &principal,
            id,
        )
        .await?),
        narrators: changes.narrator_names.or(edit_names(
            &mut tx,
            changes.narrator_ids,
            "narrators",
            &principal,
            id,
        )
        .await?),
        series: changes.series_names.or(edit_names(
            &mut tx,
            changes.series_ids,
            "series",
            &principal,
            id,
        )
        .await?),
    };
    if (fields == Fields::default()
        && changes.work_id.is_none()
        && volumes.is_empty()
        && clear.is_empty())
        || !fields.valid()
    {
        return Err(Problem::InvalidFields);
    }
    let mut merged = Metadata {
        fields: serde_json::from_value(previous_overrides).expect("validated stored fields"),
        ..Default::default()
    };
    merged.overlay(fields, "manual");
    let fields_changed = merged.fields != overrides.0;
    if fields_changed {
        let projection = catalog::project(&mut tx, base.0, merged.fields.clone()).await?;
        sqlx::query("UPDATE catalog_items SET revision=revision+1,title=$2,title_key=$3,search_fields=$4,overrides=$5 WHERE item_id=$1")
            .bind(id).bind(projection.title).bind(projection.key).bind(projection.search).bind(SqlJson(merged.fields))
            .execute(&mut *tx).await.map_err(pg::Error::from)?;
        catalog::set_entities(&mut tx, id, &projection.entities, &projection.volumes).await?;
    }
    let mut relations_changed = false;
    if let Some(work) = work {
        let visible: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM catalog_items i JOIN library_grants g USING(library_id)
             WHERE i.work_id=$1 AND (i.item_id=$2 OR (g.user_id=$3 AND g.can_read AND NOT i.hidden)))",
        ).bind(work).bind(id).bind(principal.user_id).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
        if !visible {
            return Err(Problem::InvalidFields);
        }
    }
    if changes.work_id.is_some() {
        let changed_work = work.unwrap_or_else(Uuid::new_v4);
        relations_changed =
            sqlx::query("UPDATE catalog_items SET work_id=$2 WHERE item_id=$1 AND work_id<>$2")
                .bind(id)
                .bind(changed_work)
                .execute(&mut *tx)
                .await
                .map_err(pg::Error::from)?
                .rows_affected()
                != 0;
    }
    if !volumes.is_empty() {
        let (series, values): (Vec<_>, Vec<_>) = volumes.into_iter().unzip();
        let (matched, changed): (i64, bool) = sqlx::query_as(
            "WITH requested AS MATERIALIZED (
                 SELECT a.entity_id,v.volume
                 FROM unnest($2::uuid[],$3::int[]) AS v(entity_id,volume)
                 JOIN item_entities a USING(entity_id)
                 JOIN named_entities e USING(entity_id)
                 WHERE a.item_id=$1 AND e.kind='series'
             ), updated AS (
                 UPDATE item_entities a SET volume=r.volume, volume_manual=true
                 FROM requested r WHERE a.item_id=$1 AND a.entity_id=r.entity_id
                     AND (NOT a.volume_manual OR a.volume IS DISTINCT FROM r.volume)
                 RETURNING a.entity_id
             )
             SELECT count(*),EXISTS(SELECT FROM updated) FROM requested",
        )
        .bind(id)
        .bind(&series)
        .bind(values)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
        if matched != series.len() as i64 {
            return Err(Problem::InvalidFields);
        }
        relations_changed |= changed;
    }
    if relations_changed && !fields_changed {
        sqlx::query("UPDATE catalog_items SET revision=revision+1 WHERE item_id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    }
    let mut response = catalog::get_item(&mut tx, principal.user_id, id, true).await?;
    if fields_changed || relations_changed {
        pg::accounts::audit(
            &mut tx,
            None,
            Some(principal.user_id),
            "metadata_updated",
            json!({"item_id":id,"revision":response["revision"],"request_id":request_id}),
        )
        .await?;
    }
    receipt.save(&mut tx, &response).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    client
        .apply_to_item(&mut conn, &mut response, playback_allowed)
        .await?;
    Ok(Json(response))
}

async fn item_library(conn: &mut PgConnection, id: Uuid) -> Result<Uuid, pg::Error> {
    sqlx::query_scalar("SELECT library_id FROM catalog_items WHERE item_id=$1")
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or(pg::Error::Missing)
}

// A compact, optional view used by the queue and recent list. Playback
// always re-checks permissions and the latest version on the detail endpoint.
const LIST_PREVIEW: &str = "
    jsonb_build_object(
        'cover_url',CASE WHEN s.cover_id IS NOT NULL AND s.media_version_id IS NOT NULL
            THEN format('/api/v1/media/%s/covers/%s',s.media_version_id,s.cover_id) END,
        'duration_ms',s.duration_ms,
        'has_audio',EXISTS (SELECT FROM media_tracks t WHERE t.version_id=s.media_version_id),
        'playable',coalesce(s.availability='available' AND coalesce(g.can_play,g.can_read)
            AND EXISTS (SELECT FROM media_tracks t WHERE t.version_id=s.media_version_id),false))";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShelfQuery {
    #[serde(default = "default_limit")]
    limit: usize,
    cursor: Option<String>,
    #[serde(default)]
    include_total: bool,
    cards: Option<bool>,
    #[serde(default)]
    recent: bool,
}

async fn shelf(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<ShelfQuery>, QueryRejection>,
) -> Result<Json<NumberedPage<Value>>, Problem> {
    #[derive(sqlx::FromRow)]
    struct ShelfEntry {
        #[sqlx(flatten)]
        item: ItemSummary,
        added_at: DateTime<Utc>,
    }

    let Query(ShelfQuery {
        limit,
        cursor,
        include_total,
        cards,
        recent,
    }) = query.map_err(|_| Problem::Invalid)?;
    super::catalog::check_page(limit, cursor.as_deref())?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let (scope, cmp, direction) = if recent {
        ("s3", "<", "DESC")
    } else {
        ("s2", ">", "ASC")
    };
    let prefix = cursor_scope(scope, principal.user_id, ());
    let after = time_cursor(&prefix, cursor.as_deref())?;
    let select = format!(
        "WITH summary AS ({ITEM_VIEW} AND NOT i.hidden), visible AS NOT MATERIALIZED
            (SELECT s.*, a.added_at FROM summary s JOIN user_shelf a USING(item_id)
             JOIN library_grants g ON g.library_id=s.library_id AND g.user_id=a.user_id AND g.can_read WHERE a.user_id=$1)"
    );
    let remaining = format!("$2::uuid IS NULL OR (f.added_at,f.item_id){cmp}($3::timestamptz,$2)");
    let statement = format!(
        "{select} SELECT f.* FROM visible f WHERE {remaining}
         ORDER BY f.added_at {direction},f.item_id {direction} LIMIT $4",
    );
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let bind = |sql| {
        sqlx::query(sql)
            .bind(principal.user_id)
            .bind(after.map(|(id, _)| id))
            .bind(after.map(|(_, time)| time))
    };
    let rows = bind(&statement)
        .bind((limit + 1) as i64)
        .try_map(|row| ShelfEntry::from_row(&row))
        .fetch_all(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let result = page(rows, limit, |entry| {
        encode_time_cursor(&prefix, entry.item.item_id, entry.added_at)
    });
    let (summaries, dates): (Vec<_>, Vec<_>) = result
        .items
        .into_iter()
        .map(|entry| (entry.item, entry.added_at))
        .unzip();
    let mut response = item_page(
        &mut tx,
        principal.user_id,
        cards,
        None,
        Page {
            items: summaries,
            next_cursor: result.next_cursor,
        },
    )
    .await?;
    for (item, added) in response.items.iter_mut().zip(dates) {
        *item = json!({"item": item.take(), "added_at": added});
    }
    let count = format!(
        "{select} SELECT count(*),count(*) FILTER (WHERE NOT ({remaining})) FROM visible f"
    );
    let response = response
        .numbered(
            include_total,
            limit,
            after.is_none(),
            bind(&count)
                .try_map(|row| <(i64, i64)>::from_row(&row))
                .fetch_one(&mut *tx),
        )
        .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(response))
}

async fn add_shelf(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    playback::book(&mut tx, principal.user_id, id, true).await?;
    let added_at: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "INSERT INTO user_shelf(user_id,item_id) VALUES($1,$2) ON CONFLICT(user_id,item_id)
         DO UPDATE SET added_at=user_shelf.added_at RETURNING added_at",
    )
    .bind(principal.user_id)
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let statement = format!(
        "SELECT * FROM ({}) summary WHERE summary.item_id=$1",
        catalog::PAGE_VIEW
    );
    let item: ItemSummary = sqlx::query_as(&statement)
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(json!({"item":item.value(),"added_at":added_at})))
}

async fn remove_shelf(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let id = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    sqlx::query("DELETE FROM user_shelf WHERE user_id=$1 AND item_id=$2")
        .bind(principal.user_id)
        .bind(id)
        .execute(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum Submit {
    Scan {
        library_id: String,
        root_id: Option<Uuid>,
        mode: ScanMode,
        #[serde(default = "default_scan_priority")]
        priority: i16,
    },
    Prebuild {
        item_id: Uuid,
        media_version_id: Uuid,
        profile: String,
    },
    Cleanup {
        scope: CleanupScope,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum CleanupScope {
    DerivedCache,
    OrphanAttempts,
}

fn default_scan_priority() -> i16 {
    50
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum ScanMode {
    Full,
    Incremental,
}

async fn submit_job(
    State(api): State<Api>,
    request: Request,
    max_queue: u32,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<RequestId>().map(|r| r.0);
    let (command, digest) = input::<Submit>(request).await?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let (library, command) = match command {
        Submit::Scan {
            ref library_id,
            priority,
            ..
        } => {
            if !(0..=100).contains(&priority) {
                return Err(Problem::InvalidFields);
            }
            (
                Some(uuid(library_id).map_err(|_| Problem::InvalidFields)?),
                command,
            )
        }
        Submit::Prebuild { item_id, .. } => (Some(item_library(&mut tx, item_id).await?), command),
        Submit::Cleanup { .. } if principal.is_operator => (None, command),
        Submit::Cleanup { .. } => return Err(Problem::Forbidden),
    };
    if let Some(library) = library {
        catalog::authorized_library(&mut tx, principal.user_id, library, true).await?;
    }
    let receipt = Receipt::new(&headers, &principal, "submitJob", String::new(), digest)?;
    if let Some(response) = receipt.lookup(&mut tx).await? {
        return Ok((StatusCode::ACCEPTED, Json(response)));
    }
    let settings = api.runtime.derived();
    let job = match command {
        Submit::Scan {
            mode,
            priority,
            root_id,
            ..
        } => {
            let mode = match mode {
                ScanMode::Full => "full",
                ScanMode::Incremental => "incremental",
            };
            jobs::enqueue(
                &mut tx,
                jobs::ScanSubmission {
                    actor: principal.user_id,
                    library: library.expect("scan library"),
                    mode,
                    retry_of: None,
                    priority,
                    max_queue,
                    target: jobs::ScanTarget::Library(root_id),
                },
            )
            .await?
        }
        Submit::Prebuild {
            item_id,
            media_version_id,
            profile,
        } => {
            let timeline = playback::timeline(&mut tx, item_id, media_version_id).await?;
            if !timeline.complete() {
                return Err(Problem::InvalidFields);
            }
            let output = match profile.as_str() {
                "aac-mp4" => derived::Output::Mp4,
                "aac-hls" => derived::window(
                    settings,
                    &timeline,
                    timeline.at(0).expect("complete timeline"),
                ),
                _ => return Err(Problem::InvalidFields),
            };
            let spec = derived::Spec::new(&mut tx, settings, item_id, &timeline, output).await?;
            derived::enqueue(&mut tx, settings, principal.user_id, spec, "prebuild", None).await?
        }
        Submit::Cleanup { scope } => {
            let scope = match scope {
                CleanupScope::DerivedCache => "derived_cache",
                CleanupScope::OrphanAttempts => "orphan_attempts",
            };
            derived::cleanup(&mut tx, settings, principal.user_id, scope, None).await?
        }
    }
    .value();
    pg::accounts::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "job_submitted",
        json!({"job_id":job["job_id"],"library_id":library,"root_id":job["root_id"],"type":job["type"],"request_id":request_id}),
    )
    .await?;
    receipt.save(&mut tx, &job).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct JobQuery {
    #[serde(default = "default_limit", skip_serializing)]
    limit: usize,
    #[serde(skip_serializing)]
    cursor: Option<String>,
    #[serde(default, skip_serializing)]
    include_total: bool,
    state: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hide_unchanged: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    library_id: Option<Uuid>,
}

async fn list_jobs(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<JobQuery>, QueryRejection>,
) -> Result<Json<NumberedPage<Value>>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    super::catalog::check_page(query.limit, query.cursor.as_deref())?;
    if query.state.as_deref().is_some_and(|s| {
        !matches!(
            s,
            "queued"
                | "running"
                | "retry_wait"
                | "deferred"
                | "succeeded"
                | "failed"
                | "cancel_requested"
                | "cancelled"
        )
    }) || !job_history::valid_kind(query.kind.as_deref())
    {
        return Err(Problem::Invalid);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let prefix = cursor_scope("j3", principal.user_id, &query);
    let after = time_cursor(&prefix, query.cursor.as_deref())?;
    let changes = if query.hide_unchanged.unwrap_or_default() {
        "AND NOT j.quiet"
    } else {
        ""
    };
    let matches = format!(
        "{} AND ($3::text IS NULL OR j.state=$3) AND ($4::text IS NULL OR j.kind=$4)
            AND ($5::uuid IS NULL OR j.library_id=$5) {changes}",
        job_history::VISIBLE
    );
    let remaining = "$6::uuid IS NULL OR (j.submitted_at,j.job_id)<($7::timestamptz,$6)";
    let statement = format!(
        "{} SELECT {} {} {matches} AND ({remaining})
         ORDER BY j.submitted_at DESC,j.job_id DESC LIMIT $8",
        jobs::HISTORY,
        Job::COLUMNS,
        Job::READ_FIELDS
    );
    let bind = |sql| {
        sqlx::query(sql)
            .bind(principal.user_id)
            .bind(principal.is_operator)
            .bind(query.state.as_deref())
            .bind(query.kind.as_deref())
            .bind(query.library_id)
            .bind(after.map(|(id, _)| id))
            .bind(after.map(|(_, time)| time))
    };
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let rows = bind(&statement)
        .bind((query.limit + 1) as i64)
        .try_map(|row| Job::from_row(&row))
        .fetch_all(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let result = page(rows, query.limit, |j| {
        encode_time_cursor(&prefix, j.job_id, j.submitted_at)
    });
    let response = Page {
        items: result.items.iter().map(Job::value).collect(),
        next_cursor: result.next_cursor,
    };
    let count = format!(
        "{} SELECT count(*),count(*) FILTER (WHERE NOT ({remaining})) {matches}",
        jobs::HISTORY
    );
    let response = response
        .numbered(
            query.include_total,
            query.limit,
            after.is_none(),
            bind(&count)
                .try_map(|row| <(i64, i64)>::from_row(&row))
                .fetch_one(&mut *tx),
        )
        .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(response))
}

pub(super) async fn job_access(
    conn: &mut PgConnection,
    principal: &Principal,
    id: Uuid,
) -> Result<Job, pg::Error> {
    let job: Job = sqlx::query_as(&format!(
        "{} SELECT {} {} FROM job_history j WHERE j.job_id=$1",
        jobs::HISTORY,
        Job::COLUMNS,
        Job::READ_FIELDS
    ))
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(pg::Error::Missing)?;
    if job.kind == "catalog_batch" {
        let allowed: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM scan_jobs j JOIN library_grants g USING(library_id)
              WHERE j.job_id=$1 AND g.user_id=$2 AND coalesce(g.can_edit,g.can_manage)
                AND j.generation_spec->>'actor'=$2::uuid::text)",
        )
        .bind(id)
        .bind(principal.user_id)
        .fetch_one(&mut *conn)
        .await?;
        if !allowed {
            return Err(pg::Error::Missing);
        }
    } else if let Some(library) = job.library_id {
        catalog::authorized_library(conn, principal.user_id, library, true).await?;
    } else if !principal.is_operator {
        return Err(pg::Error::Missing);
    }
    Ok(job)
}

async fn get_job(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Ok(Json(job_access(&mut conn, &principal, id).await?.value()))
}

async fn attempts(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<NumberedQuery>, QueryRejection>,
) -> Result<Json<NumberedPage<Attempt>>, Problem> {
    let id = path_id(path)?;
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    super::catalog::check_page(query.limit, query.cursor.as_deref())?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    job_access(&mut tx, &principal, id).await?;
    let scope = cursor_scope("ja1", principal.user_id, id);
    let after = query
        .cursor
        .as_deref()
        .map(|cursor| {
            cursor
                .strip_prefix(&scope)
                .and_then(|value| value.parse::<i64>().ok())
                .filter(|value| *value > 0)
                .ok_or(Problem::Invalid)
        })
        .transpose()?;
    let rows = sqlx::query_as(
        "SELECT generation,started_at,ended_at,outcome,error_code,reaped_at IS NOT NULL AS processes_reaped,
            heartbeat_at,lease_until,recovery_reason,reaped_at,reap_evidence
         FROM scan_attempts WHERE job_id=$1 AND ($2::bigint IS NULL OR generation<$2)
         ORDER BY generation DESC LIMIT $3",
    )
    .bind(id)
    .bind(after)
    .bind((query.limit + 1) as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let result = page(rows, query.limit, |attempt: &Attempt| {
        format!("{scope}{}", attempt.generation)
    });
    let counts = sqlx::query_as(
        "SELECT count(*),count(*) FILTER (WHERE generation >= $2) FROM scan_attempts WHERE job_id=$1",
    )
    .bind(id)
    .bind(after)
    .fetch_one(&mut *tx);
    let result = result
        .numbered(query.include_total, query.limit, after.is_none(), counts)
        .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(result))
}

async fn cancel(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    Extension(request): Extension<RequestId>,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    job_access(&mut tx, &principal, id).await?;
    let updated: Option<Job> = sqlx::query_as(
        "UPDATE scan_jobs SET state=CASE WHEN state='running' THEN 'cancel_requested' ELSE 'cancelled' END,
         ended_at=CASE WHEN state IN ('queued','retry_wait') THEN clock_timestamp() ELSE ended_at END
         WHERE job_id=$1 AND state IN ('queued','retry_wait','running') RETURNING *",
    ).bind(id).fetch_optional(&mut *tx).await.map_err(pg::Error::from)?;
    let job = if let Some(job) = updated {
        pg::accounts::audit(
            &mut tx,
            None,
            Some(principal.user_id),
            "job_cancelled",
            json!({"job_id":id,"state":job.state,"request_id":request.0}),
        )
        .await?;
        job
    } else {
        job_access(&mut tx, &principal, id).await?
    };
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(job.value()))
}

async fn retry(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    max_queue: u32,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let id = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let job = job_access(&mut tx, &principal, id).await?;
    let receipt = Receipt::new(
        &headers,
        &principal,
        "retryJob",
        id.to_string(),
        catalog::digest(&json!({"body":null,"query":{}})),
    )?;
    if let Some(response) = receipt.lookup(&mut tx).await? {
        return Ok((StatusCode::ACCEPTED, Json(response)));
    }
    if !matches!(job.state.as_str(), "cancelled" | "failed") {
        return Err(Problem::Conflict);
    }
    if job.kind == "catalog_batch" {
        return Err(Problem::Conflict);
    }
    let settings = api.runtime.derived();
    let result = match job.kind.as_str() {
        "scan" => {
            jobs::enqueue(
                &mut tx,
                jobs::ScanSubmission {
                    actor: principal.user_id,
                    library: job.library_id.expect("scan library"),
                    mode: &job.mode,
                    retry_of: Some(id),
                    priority: job.priority,
                    max_queue,
                    target: job
                        .target_item_id
                        .map(jobs::ScanTarget::Item)
                        .unwrap_or(jobs::ScanTarget::Library(job.target_root_id)),
                },
            )
            .await?
        }
        "cleanup" => {
            derived::cleanup(&mut tx, settings, principal.user_id, &job.mode, Some(id)).await?
        }
        _ => {
            let SqlJson(spec): SqlJson<derived::Spec> =
                sqlx::query_scalar("SELECT generation_spec FROM scan_jobs WHERE job_id=$1")
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(pg::Error::from)?;
            derived::enqueue(
                &mut tx,
                settings,
                principal.user_id,
                spec,
                &job.kind,
                Some(id),
            )
            .await?
        }
    }
    .value();
    pg::accounts::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "job_retried",
        json!({"job_id":result["job_id"],"retry_of_job_id":id}),
    )
    .await?;
    receipt.save(&mut tx, &result).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((StatusCode::ACCEPTED, Json(result)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_item_cursors_keep_the_original_filter_digest() {
        let query = ItemQuery::default();
        let original = r#"{"q":null,"library_id":null,"author_id":null,"narrator_id":null,"series_id":null,"availability":null}"#;
        assert_eq!(serde_json::to_string(&query).unwrap(), original);
        assert!(query.card_filters().is_empty());
    }

    #[test]
    fn additional_filters_bind_the_cursor_to_their_values() {
        let scope = |query| cursor_scope("i2", Uuid::nil(), query);
        let baseline = scope(ItemQuery::default());
        let mut seen = BTreeSet::new();
        for state in ["not_started", "completed", "in_progress"] {
            for recorded in [true, false] {
                let query: ItemQuery = serde_json::from_value(json!({
                    "listening": state, "has_audio": recorded, "cards": true
                }))
                .unwrap();
                let key = scope(query);
                assert_ne!(key, baseline);
                assert!(seen.insert(key));
            }
        }
        assert!(serde_json::from_value::<ItemQuery>(json!({"listening":"all"})).is_err());
    }
}
