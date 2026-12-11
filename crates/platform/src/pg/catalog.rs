use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, types::Json};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use super::Error;

pub const MAX_SAFE: i64 = 9_007_199_254_740_991;

pub fn normalized(text: &str) -> String {
    let nfc: String = text.nfc().collect();
    icu_casemap::CaseMapper::new()
        .fold_string(&nfc)
        .nfc()
        .collect()
}

pub fn digest(value: &impl Serialize) -> Vec<u8> {
    Sha256::digest(serde_json::to_vec(value).expect("serializable catalog record")).to_vec()
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fields {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub description: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authors: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub narrators: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aliases: Option<Vec<String>>,
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub fn valid_text(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.chars().count() <= limit && !value.contains('\0')
}

impl Fields {
    pub fn valid(&self) -> bool {
        self.title
            .as_deref()
            .is_none_or(|s| valid_text(s, 512) && !s.trim().is_empty())
            && self
                .description
                .as_ref()
                .and_then(Option::as_ref)
                .is_none_or(|s| s.chars().count() <= 8192 && !s.contains('\0'))
            && self
                .lists()
                .into_iter()
                .chain([("tags", self.tags.as_deref().unwrap_or_default())])
                .chain([("aliases", self.aliases.as_deref().unwrap_or_default())])
                .all(|(key, values)| {
                    values.len() <= 64
                        && values.iter().collect::<BTreeSet<_>>().len() == values.len()
                        && values
                            .iter()
                            .all(|s| valid_text(s, if key == "tags" { 128 } else { 256 }))
                })
    }

    fn lists(&self) -> [(&'static str, &[String]); 3] {
        [
            ("authors", self.authors.as_deref().unwrap_or_default()),
            ("narrators", self.narrators.as_deref().unwrap_or_default()),
            ("series", self.series.as_deref().unwrap_or_default()),
        ]
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Metadata {
    pub fields: Fields,
    pub sources: BTreeMap<String, String>,
}

impl Metadata {
    pub fn overlay(&mut self, input: Fields, source: &str) {
        macro_rules! field {
            ($name:ident) => {
                if input.$name.is_some() {
                    self.fields.$name = input.$name;
                    self.sources
                        .insert(stringify!($name).to_owned(), source.to_owned());
                }
            };
        }
        field!(title);
        field!(description);
        field!(authors);
        field!(narrators);
        field!(series);
        field!(tags);
        field!(aliases);
    }
}

pub struct Projection {
    pub title: String,
    pub key: String,
    pub search: Vec<String>,
    pub entities: Vec<Uuid>,
}

pub async fn project(
    conn: &mut PgConnection,
    metadata: Metadata,
    overrides: Fields,
) -> Result<Projection, Error> {
    let mut display = metadata;
    display.overlay(overrides, "manual");
    let title = display.fields.title.clone().ok_or(Error::Schema)?;
    let key = normalized(&title);
    let mut search = vec![key.clone()];
    let mut entities = Vec::new();
    for (kind, names) in display.fields.lists() {
        for name in names {
            search.push(normalized(name));
            let existing = sqlx::query_scalar(
                "SELECT entity_id FROM named_entities WHERE kind=$1 AND name=$2",
            )
            .bind(kind)
            .bind(name)
            .fetch_optional(&mut *conn)
            .await?;
            let id = match existing {
                Some(id) => id,
                None => {
                    sqlx::query_scalar(
                        "INSERT INTO named_entities(kind,name) VALUES($1,$2)
                     ON CONFLICT(kind,name) DO UPDATE SET name=excluded.name RETURNING entity_id",
                    )
                    .bind(kind)
                    .bind(name)
                    .fetch_one(&mut *conn)
                    .await?
                }
            };
            entities.push(id);
        }
    }
    search.extend(
        display
            .fields
            .tags
            .into_iter()
            .flatten()
            .map(|tag| normalized(&tag)),
    );
    search.extend(
        display
            .fields
            .aliases
            .into_iter()
            .flatten()
            .map(|name| normalized(&name)),
    );
    Ok(Projection {
        title,
        key,
        search,
        entities,
    })
}

pub async fn set_entities(
    conn: &mut PgConnection,
    item: Uuid,
    entities: &[Uuid],
) -> Result<(), Error> {
    sqlx::query("DELETE FROM item_entities WHERE item_id=$1 AND NOT(entity_id=ANY($2))")
        .bind(item)
        .bind(entities)
        .execute(&mut *conn)
        .await?;
    sqlx::query("INSERT INTO item_entities(item_id,entity_id) SELECT $1, unnest($2::uuid[]) ON CONFLICT DO NOTHING")
        .bind(item)
        .bind(entities)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn authorized_library(
    conn: &mut PgConnection,
    user: Uuid,
    library: Uuid,
    manage: bool,
) -> Result<(), Error> {
    let rights: Option<(bool, bool)> = sqlx::query_as(
        "SELECT can_read, can_manage FROM library_grants WHERE user_id=$1 AND library_id=$2",
    )
    .bind(user)
    .bind(library)
    .fetch_optional(conn)
    .await?;
    match rights {
        Some((_, true)) if manage => Ok(()),
        Some((true, _)) if !manage => Ok(()),
        Some((true, false)) => Err(Error::Forbidden),
        _ => Err(Error::Missing),
    }
}

pub const ITEM_VIEW: &str = "
    SELECT i.item_id, i.library_id, i.revision, i.title, i.title_key,
           CASE WHEN health.reason='available' THEN 'available'
                WHEN health.reason IN ('processing','snapshot_unverified') THEN 'processing'
                ELSE 'unavailable' END AS availability,
           health.reason AS status_reason, i.version_id AS media_version_id, v.duration_ms, i.cover_id
    FROM catalog_items i
    LEFT JOIN scan_locations l ON l.item_id=i.item_id
    LEFT JOIN library_roots r USING(root_id)
    LEFT JOIN media_versions v ON v.version_id=i.version_id
    LEFT JOIN media_version_snapshot_states snapshot ON snapshot.version_id=i.version_id
    CROSS JOIN LATERAL (
        SELECT CASE WHEN snapshot.state='faulted' THEN 'playback_unavailable'
                    WHEN i.snapshot_only AND snapshot.state='installed' THEN 'available'
                    WHEN NOT i.snapshot_only AND r.availability<>'online' THEN 'root_offline'
                    WHEN l.state='missing' THEN 'missing'
                    WHEN l.state='invalid' THEN 'invalid'
                    WHEN l.state='pending' OR snapshot.state='uninstalled' THEN 'processing'
                    WHEN snapshot.state='unknown' THEN 'snapshot_unverified'
                    WHEN l.state='available' AND snapshot.state='installed' THEN 'available'
                    ELSE 'unavailable' END AS reason
    ) health WHERE i.snapshot_only OR l.item_id IS NOT NULL";

#[derive(Deserialize, sqlx::FromRow)]
pub struct ItemSummary {
    pub item_id: Uuid,
    pub library_id: Uuid,
    pub revision: i64,
    pub title: String,
    pub title_key: String,
    pub availability: String,
    pub media_version_id: Option<Uuid>,
    pub duration_ms: Option<i64>,
    pub cover_id: Option<Uuid>,
}

impl ItemSummary {
    pub fn value(&self) -> Value {
        let cover = self
            .cover_id
            .zip(self.media_version_id)
            .map(|(id, version)| {
                json!({
                    "resource_id": id, "media_version_id": version,
                    "url": format!("/api/v1/media/{version}/covers/{id}")
                })
            });
        json!({
            "item_id": self.item_id, "library_id": self.library_id, "revision": self.revision,
            "title": self.title, "availability": self.availability,
            "media_version_id": self.media_version_id, "duration_ms": self.duration_ms, "cover": cover,
        })
    }
}

pub async fn get_item(
    conn: &mut PgConnection,
    user: Uuid,
    id: Uuid,
    manage: bool,
) -> Result<Value, Error> {
    // All parts come from one MVCC snapshot, including the version selected for this response.
    let statement = format!(
        "WITH visible AS ({ITEM_VIEW})
         SELECT jsonb_build_object(
            'item_id', s.item_id, 'library_id', s.library_id, 'revision', s.revision,
            'title', s.title, 'availability', s.availability,
            'status_reason', CASE WHEN i.hidden THEN 'hidden' ELSE s.status_reason END,
            'work_id', i.work_id,
            'permissions', jsonb_build_object('play',g.can_read AND coalesce(g.can_play,true) AND NOT i.hidden,
                'download',g.can_read AND d.user_id IS NOT NULL AND NOT i.hidden,
                'edit',coalesce(g.can_edit,g.can_manage),'publish',coalesce(g.can_publish,g.can_manage)),
            'media_version_id', s.media_version_id, 'duration_ms', s.duration_ms,
            'cover', CASE WHEN s.cover_id IS NOT NULL THEN jsonb_build_object(
                'resource_id', s.cover_id, 'media_version_id', s.media_version_id,
                'url', format('/api/v1/media/%s/covers/%s',s.media_version_id,s.cover_id)) END,
            'tags', COALESCE(i.overrides->'tags',i.metadata->'fields'->'tags','[]'),
            'aliases', COALESCE(i.overrides->'aliases',i.metadata->'fields'->'aliases','[]'),
            'favorite', EXISTS(SELECT 1 FROM user_shelf WHERE user_id=$1 AND item_id=$2),
            'description', COALESCE(i.overrides->'description',i.metadata->'fields'->'description'),
            'metadata_sources', i.metadata->'sources' ||
                COALESCE((SELECT jsonb_object_agg(k,'manual'::text) FROM jsonb_object_keys(i.overrides) k),'{{}}'),
            'authors', COALESCE(e.authors,'[]'),
            'narrators', COALESCE(e.narrators,'[]'),
            'series', COALESCE(e.series,'[]'),
            'timeline', CASE WHEN s.media_version_id IS NOT NULL THEN jsonb_build_object(
                'media_version_id',s.media_version_id,'duration_ms',s.duration_ms,
                'tracks', (SELECT jsonb_agg(jsonb_build_object('track_id',track_id,'ordinal',ordinal,
                    'offset_ms',offset_ms,'duration_ms',duration_ms,'label',label) ORDER BY ordinal)
                    FROM media_tracks WHERE version_id=s.media_version_id),
                'chapters', COALESCE((SELECT jsonb_agg(to_jsonb(c)-'version_id' ORDER BY start_ms,chapter_id)
                    FROM media_chapters c WHERE version_id=s.media_version_id),'[]')) END)
         FROM visible s JOIN catalog_items i USING(item_id)
         JOIN library_grants g ON g.library_id=s.library_id AND g.user_id=$1
         LEFT JOIN library_downloaders d ON d.library_id=g.library_id AND d.user_id=g.user_id
         LEFT JOIN LATERAL (
            SELECT jsonb_agg(record ORDER BY name, entity_id) FILTER (WHERE kind='authors') AS authors,
                   jsonb_agg(record ORDER BY name, entity_id) FILTER (WHERE kind='narrators') AS narrators,
                   jsonb_agg(record ORDER BY name, entity_id) FILTER (WHERE kind='series') AS series
            FROM (SELECT e.*, jsonb_build_object('id',entity_id,'name',name)
                       || CASE WHEN e.kind='series' THEN jsonb_build_object('volume',a.volume) ELSE '{{}}' END AS record
                  FROM item_entities a JOIN named_entities e USING(entity_id) WHERE item_id=$2) names
         ) e ON true
         WHERE s.item_id=$2 AND CASE WHEN $3 THEN COALESCE(g.can_edit,g.can_manage) ELSE g.can_read AND NOT i.hidden END"
    );
    sqlx::query_scalar(&statement)
        .bind(user)
        .bind(id)
        .bind(manage)
        .fetch_optional(conn)
        .await?
        .ok_or(Error::Missing)
}

pub type MetadataRow = (Uuid, i64, Json<Metadata>, Json<Fields>);

pub async fn lock_item(conn: &mut PgConnection, id: Uuid) -> Result<MetadataRow, Error> {
    sqlx::query_as("SELECT library_id,revision,metadata,overrides FROM catalog_items WHERE item_id=$1 FOR UPDATE")
        .bind(id).fetch_optional(conn).await?.ok_or(Error::Missing)
}
