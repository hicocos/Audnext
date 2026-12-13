use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Postgres, Transaction, types::Json};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use super::Error;

pub const MAX_SAFE: i64 = 9_007_199_254_740_991;

/// Keep authorization, cursor validation and hydration on one snapshot.
/// Bound parameters can radically change the best plan (e.g. one author
/// vs. the entire library). Send both settings in the same round trip.
pub(crate) async fn read_snapshot(
    conn: &mut PgConnection,
) -> Result<Transaction<'_, Postgres>, Error> {
    Ok(conn
        .begin_with(
            "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
             SET LOCAL plan_cache_mode = force_custom_plan",
        )
        .await?)
}

/// Shared literal search for native and ABS queries (item alias i, term $3).
/// A newline cannot bridge two fields for single-line terms. If the literal
/// contains a newline, check each field individually to preserve boundaries.
pub(crate) fn literal_predicate(term: Option<&str>) -> &'static str {
    match term {
        None => "true",
        Some(text) if text.contains('\n') => {
            "EXISTS (SELECT FROM unnest(i.search_fields) field WHERE strpos(field,$3)>0)"
        }
        Some(_) => r"strpos(array_to_string(i.search_fields,E'\n'),$3)>0",
    }
}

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

/// Additional book data from a scan. Keep it separate from the editable
/// Fields contract and never expose arbitrary source tags or file paths.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Bibliography {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_year: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub isbn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explicit: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abridged: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<String>,
}

impl Bibliography {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Metadata {
    pub fields: Fields,
    pub sources: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Bibliography::is_empty")]
    pub bibliography: Bibliography,
    /// ABS accepts sequences such as "0.5" or "1a". Preserve the original
    /// even when the native integer volume cannot represent it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sequences: BTreeMap<String, String>,
}

impl Metadata {
    pub fn overlay_scan(&mut self, input: Metadata, source: &str) {
        if input.fields.series.is_some() {
            self.sequences = input.sequences;
        }
        self.overlay(input.fields, source);
        macro_rules! detail {
            ($name:ident) => {
                if input.bibliography.$name.is_some() {
                    self.bibliography.$name = input.bibliography.$name;
                    self.sources.insert(stringify!($name).into(), source.into());
                }
            };
        }
        detail!(subtitle);
        detail!(published_year);
        detail!(published_date);
        detail!(publisher);
        detail!(language);
        detail!(isbn);
        detail!(asin);
        detail!(explicit);
        detail!(abridged);
        if !input.bibliography.genres.is_empty() {
            self.bibliography.genres = input.bibliography.genres;
            self.sources.insert("genres".into(), source.into());
        }
        self.sources.extend(input.sources);
    }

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
    pub volumes: Vec<Option<i32>>,
}

fn volume(sequence: &str) -> Option<i32> {
    let n: i32 = sequence.parse().ok()?;
    (1..=1_000_000).contains(&n).then_some(n)
}

impl Metadata {
    /// The title must stay first for discovery ranking. A tags-only batch
    /// updates this document without resolving or touching entity rows.
    pub(crate) fn search_fields(&self) -> Result<Vec<String>, Error> {
        let title = self.fields.title.as_deref().ok_or(Error::Schema)?;
        let mut search = vec![normalized(title)];
        for (_, names) in self.fields.lists() {
            search.extend(names.iter().map(|name| normalized(name)));
        }
        for names in [&self.fields.tags, &self.fields.aliases]
            .into_iter()
            .flatten()
        {
            search.extend(names.iter().map(|name| normalized(name)));
        }
        // Split subtitles and genres remain searchable even when not in tags.
        for field in self
            .bibliography
            .subtitle
            .iter()
            .chain(&self.bibliography.genres)
        {
            let field = normalized(field);
            if !search.contains(&field) {
                search.push(field);
            }
        }
        Ok(search)
    }
}

pub async fn project(
    conn: &mut PgConnection,
    mut metadata: Metadata,
    overrides: Fields,
) -> Result<Projection, Error> {
    metadata.overlay(overrides, "manual");
    let search = metadata.search_fields()?;
    let mut kinds = Vec::new();
    let mut names = Vec::new();
    let mut volumes = Vec::new();
    for (kind, entries) in metadata.fields.lists() {
        for name in entries {
            kinds.push(kind);
            names.push(name.as_str());
            volumes.push(if kind == "series" {
                metadata.sequences.get(name).and_then(|v| volume(v))
            } else {
                None
            });
        }
    }
    let entities = if names.is_empty() {
        Vec::new()
    } else {
        // Only insert absent names. Order competing inserts consistently and
        // use RETURNING for a concurrent first writer invisible to our snapshot.
        // Restore input order so the parallel volume array stays aligned.
        sqlx::query_scalar(
            "WITH wanted AS MATERIALIZED (
                 SELECT w.kind,w.name,w.ord,n.entity_id
                 FROM unnest($1::text[],$2::text[]) WITH ORDINALITY AS w(kind,name,ord)
                 LEFT JOIN named_entities n USING(kind,name)
             ), created AS (
                 INSERT INTO named_entities(kind,name)
                 SELECT DISTINCT kind,name FROM wanted WHERE entity_id IS NULL ORDER BY kind,name
                 ON CONFLICT(kind,name) DO UPDATE SET name=excluded.name
                 RETURNING kind,name,entity_id
             )
             SELECT coalesce(w.entity_id,c.entity_id)
             FROM wanted w LEFT JOIN created c USING(kind,name) ORDER BY w.ord",
        )
        .bind(kinds)
        .bind(names)
        .fetch_all(conn)
        .await?
    };
    Ok(Projection {
        title: metadata.fields.title.ok_or(Error::Schema)?,
        key: search[0].clone(),
        search,
        entities,
        volumes,
    })
}

pub async fn set_entities(
    conn: &mut PgConnection,
    item: Uuid,
    entities: &[Uuid],
    volumes: &[Option<i32>],
) -> Result<(), Error> {
    // Removed and retained IDs are disjoint, including an empty replacement.
    sqlx::query(
        "WITH removed AS (
            DELETE FROM item_entities WHERE item_id=$1 AND NOT(entity_id=ANY($2))
         )
         INSERT INTO item_entities(item_id,entity_id,volume)
         SELECT $1,* FROM unnest($2::uuid[],$3::int[])
         ON CONFLICT(item_id,entity_id) DO UPDATE SET volume=excluded.volume
         WHERE NOT item_entities.volume_manual AND item_entities.volume IS DISTINCT FROM excluded.volume",
    )
    .bind(item)
    .bind(entities)
    .bind(volumes)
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

// Both query shapes use the same location, root and availability rules.
// Join the exception set once for catalog-wide scans. Look up only selected
// versions for bounded pages, individual books and small detail batches.
macro_rules! item_health {
    (catalog) => {
        concat!(
            " LEFT JOIN media_version_snapshot_states snapshot ON snapshot.version_id=i.version_id ",
            include_str!("../../queries/item_health.sql")
        )
    };
    (page) => {
        concat!(
            include_str!("../../queries/page_snapshot.sql"),
            include_str!("../../queries/item_health.sql")
        )
    };
}

macro_rules! item_view {
    ($scope:ident) => {
        concat!(
            "SELECT i.item_id, i.library_id, i.revision, i.title, i.title_key,
                    status.availability, health.reason AS status_reason,
                    i.version_id AS media_version_id, v.duration_ms, i.cover_id
             FROM catalog_items i
             LEFT JOIN media_versions v ON v.version_id=i.version_id ",
            item_health!($scope),
            " WHERE (i.snapshot_only OR l.item_id IS NOT NULL)",
        )
    };
}

pub(crate) const ITEM_HEALTH: &str = item_health!(catalog);
pub(crate) const PAGE_HEALTH: &str = item_health!(page);
// For callers supplying a snapshot.state column from a shared status set.
pub(crate) const ITEM_STATUS: &str = include_str!("../../queries/item_health.sql");
pub(crate) const RECENT_PAGE: &str = include_str!("../../queries/recent_page.sql");
pub const ITEM_VIEW: &str = item_view!(catalog);
pub(crate) const PAGE_VIEW: &str = item_view!(page);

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
    // Aggregate the two ordered projections directly as JSON. Building JSONB
    // for every track and re-encoding it in each parent can exhaust the
    // statement budget for multi-thousand-track titles.
    let statement = format!(
        "WITH visible AS ({PAGE_VIEW})
         SELECT json_build_object(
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
            'bibliography', COALESCE(i.metadata->'bibliography','{{}}'),
            'tags', COALESCE(i.overrides->'tags',i.metadata->'fields'->'tags','[]'),
            'aliases', COALESCE(i.overrides->'aliases',i.metadata->'fields'->'aliases','[]'),
            'favorite', EXISTS(SELECT 1 FROM user_shelf WHERE user_id=$1 AND item_id=$2),
            'description', COALESCE(i.overrides->'description',i.metadata->'fields'->'description'),
            'metadata_sources', i.metadata->'sources' ||
                COALESCE((SELECT jsonb_object_agg(k,'manual'::text) FROM jsonb_object_keys(i.overrides) k),'{{}}'),
            'authors', COALESCE(e.authors,'[]'),
            'narrators', COALESCE(e.narrators,'[]'),
            'series', COALESCE(e.series,'[]'),
            'timeline', CASE WHEN EXISTS (SELECT FROM media_tracks WHERE version_id=s.media_version_id)
                THEN json_build_object(
                'media_version_id',s.media_version_id,'duration_ms',s.duration_ms,
                'tracks', (SELECT json_agg(t) FROM (
                    SELECT track_id,ordinal,offset_ms,duration_ms,label FROM media_tracks
                    WHERE version_id=s.media_version_id ORDER BY ordinal) t),
                'chapters', COALESCE((SELECT json_agg(c) FROM (
                    SELECT chapter_id,title,start_ms,end_ms FROM media_chapters
                    WHERE version_id=s.media_version_id ORDER BY start_ms,chapter_id) c),'[]')) END)
         FROM visible s JOIN catalog_items i USING(item_id)
         JOIN library_grants g ON g.library_id=s.library_id AND g.user_id=$1
         LEFT JOIN library_downloaders d ON d.library_id=g.library_id AND d.user_id=g.user_id
         LEFT JOIN LATERAL (
            SELECT jsonb_agg(record ORDER BY name, entity_id) FILTER (WHERE kind='authors') AS authors,
                   jsonb_agg(record ORDER BY name, entity_id) FILTER (WHERE kind='narrators') AS narrators,
                   jsonb_agg(record ORDER BY name, entity_id) FILTER (WHERE kind='series') AS series
            FROM (SELECT e.*, jsonb_build_object('id',entity_id,'name',name)
                       || CASE WHEN e.kind='series' THEN jsonb_build_object('volume',a.volume,
                           'sequence',CASE WHEN a.volume_manual THEN a.volume::text
                               ELSE coalesce(i.metadata->'sequences'->>e.name,a.volume::text) END) ELSE '{{}}' END AS record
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
