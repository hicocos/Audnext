use std::{collections::BTreeMap, path::PathBuf};

use futures_util::TryStreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, types::Json};
use uuid::Uuid;

use crate::pg::{
    Error, Pg,
    catalog::{self, Fields, Metadata},
};

use super::{
    cover::Cover,
    execution::{Execution, guard},
    files::{self, FileKey, Root, Stamp},
    inventory::Checkpoint,
    media::{Chapter, Probe},
};

#[derive(Default, Serialize)]
pub struct BookCounts {
    pub available: i64,
    pub pending: i64,
    pub invalid: i64,
}

#[derive(Default, Serialize)]
pub struct Counts {
    pub books: BookCounts,
    pub enumerated: i64,
    pub processed: i64,
    pub cache_hits: i64,
    pub probe_calls: i64,
    pub catalog_writes: i64,
    #[serde(skip)]
    pub storage_issue: Option<&'static str>,
    #[serde(skip)]
    pub postponed: Vec<String>,
}

pub struct Prepared {
    pub files: Vec<String>,
    pub source_stamps: Vec<Stamp>,
    pub sidecars: Vec<(PathBuf, Option<Stamp>)>,
    pub cover_source: Option<(PathBuf, Stamp)>,
    pub tracks: Vec<Track>,
    pub duration: Option<i64>,
    pub chapters: Vec<Chapter>,
    pub move_identity: Option<Vec<u8>>,
    pub metadata: Metadata,
    pub cover: Option<Cover>,
    pub state: &'static str,
    pub diagnostic: Option<&'static str>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Track {
    pub sha: Vec<u8>,
    pub size: i64,
    #[serde(skip)]
    #[sqlx(skip)]
    pub(super) snapshot: super::objects::Verification,
    pub stream: i32,
    pub offset_ms: i64,
    pub duration_ms: i64,
    pub label: Option<String>,
}

impl Prepared {
    pub(super) fn signature(&self) -> Vec<u8> {
        timeline_signature(&self.tracks, &self.chapters)
    }

    fn file_keys(&self) -> impl Iterator<Item = Option<FileKey>> + '_ {
        self.source_stamps.iter().map(Stamp::file_key)
    }

    fn source_file_keys(&self) -> Option<Vec<FileKey>> {
        let mut keys = self.file_keys().collect::<Option<Vec<_>>>()?;
        if keys.is_empty() || keys.len() != self.files.len() {
            return None;
        }
        keys.sort_unstable();
        Some(keys)
    }

    pub fn ordered_move_identity(&self) -> Option<Vec<u8>> {
        if self.source_stamps.is_empty() || self.source_stamps.len() != self.files.len() {
            return None;
        }
        let keys = self
            .source_stamps
            .iter()
            .map(Stamp::move_key)
            .collect::<Option<Vec<_>>>()?;
        Some(move_identity(&keys, &self.tracks, &self.chapters))
    }
}

pub(super) fn timeline_signature(tracks: &[Track], chapters: &[Chapter]) -> Vec<u8> {
    catalog::digest(&("timeline-v1", tracks, chapters))
}

fn move_identity(keys: &[FileKey], tracks: &[Track], chapters: &[Chapter]) -> Vec<u8> {
    catalog::digest(&("linux-birth-v1", keys, tracks, chapters))
}

pub async fn root_list(pg: &Pg, watch_slots: usize) -> Result<Vec<Root>, Error> {
    let mut conn = pg.acquire().await?;
    Ok(sqlx::query_as(
        "SELECT * FROM library_roots WHERE detached_at IS NULL ORDER BY root_id LIMIT $1",
    )
    .bind(watch_slots as i64)
    .fetch_all(&mut *conn)
    .await?)
}

#[derive(sqlx::FromRow)]
pub(super) struct RecognitionPolicy {
    pub metadata_precedence: Vec<String>,
    pub parse_subtitle: bool,
}

pub(super) async fn recognition(pg: &Pg, library: Uuid) -> Result<RecognitionPolicy, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    Ok(sqlx::query_as(
        "SELECT l.metadata_precedence,s.scanner_parse_subtitle AS parse_subtitle
         FROM libraries l CROSS JOIN site_rules s WHERE l.library_id=$1",
    )
    .bind(library)
    .fetch_one(&mut *conn)
    .await?)
}

pub async fn roots_for_job(
    pg: &Pg,
    job: Execution,
    target: Option<Uuid>,
) -> Result<Vec<Root>, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    guard(&mut tx, job).await?;
    let roots: Vec<Root> = sqlx::query_as(
        "WITH selected AS (
            UPDATE library_roots r SET generation=generation+1
             WHERE r.library_id=$1 AND r.detached_at IS NULL
               AND EXISTS(SELECT FROM scan_jobs j WHERE j.job_id=$3
                    AND (j.target_root_id IS NULL OR j.target_root_id=r.root_id))
               AND ($2::uuid IS NULL OR EXISTS(SELECT FROM scan_locations l
                    WHERE l.item_id=$2 AND l.root_id=r.root_id AND l.path_claimed))
             RETURNING r.*
         ), started AS (
            INSERT INTO scan_runs(job_id,root_id,generation,state,execution_generation)
            SELECT $3,root_id,generation,'enumerating',$4 FROM selected
         ) SELECT * FROM selected ORDER BY root_id",
    )
    .bind(job.library_id)
    .bind(target)
    .bind(job.job_id)
    .bind(job.generation)
    .fetch_all(&mut *tx)
    .await?;
    guard(&mut tx, job).await?;
    tx.commit().await?;
    Ok(roots)
}

pub(super) async fn guard_root(conn: &mut PgConnection, root: &Root) -> Result<(), Error> {
    let generation: i64 =
        sqlx::query_scalar("SELECT generation FROM library_roots WHERE root_id=$1 FOR UPDATE")
            .bind(root.root_id)
            .fetch_one(conn)
            .await?;
    if generation == root.generation {
        Ok(())
    } else {
        Err(Error::Conflict)
    }
}

pub async fn heartbeat(
    pg: &Pg,
    worker: Uuid,
    interval: Option<u32>,
    ttl_seconds: i64,
) -> Result<(), Error> {
    let mut conn = pg.acquire().await?;
    if let Some(seconds) = interval {
        sqlx::query(
            "INSERT INTO scan_workers(worker_id,claiming_until,reconcile_seconds)
                     VALUES($1,now()+$2*interval '1 second',$3)
                     ON CONFLICT(worker_id) DO UPDATE SET claiming_until=excluded.claiming_until,
                         reconcile_seconds=excluded.reconcile_seconds",
        )
        .bind(worker)
        .bind(ttl_seconds)
        .bind(seconds as i32)
        .execute(&mut *conn)
        .await?;
    } else {
        sqlx::query("DELETE FROM scan_workers WHERE worker_id=$1")
            .bind(worker)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

pub async fn progress(
    pg: &Pg,
    job: Execution,
    counts: &Counts,
    set_total: bool,
) -> Result<(), Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    guard(&mut tx, job).await?;
    sqlx::query(
        "UPDATE scan_jobs SET enumerated=$2,processed=$3,cache_hits=$4,probe_calls=$5,catalog_writes=$6,
         total=CASE WHEN $7 THEN $2 ELSE total END WHERE job_id=$1",
    ).bind(job.job_id).bind(counts.enumerated).bind(counts.processed).bind(counts.cache_hits)
        .bind(counts.probe_calls).bind(counts.catalog_writes).bind(set_total).execute(&mut *tx).await?;
    sqlx::query("UPDATE scan_attempts SET counts=$3 WHERE job_id=$1 AND generation=$2")
        .bind(job.job_id)
        .bind(job.generation)
        .bind(Json(counts))
        .execute(&mut *tx)
        .await?;
    guard(&mut tx, job).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn cached(
    pg: &Pg,
    root: Uuid,
    fingerprint: &str,
) -> Result<Option<(Vec<u8>, i64, Json<Probe>)>, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    // The recognition version is part of the key. Older probes omitted
    // disc/track evidence, attached pictures and the original artist order.
    Ok(sqlx::query_as(
        "SELECT sha256,size_bytes,probe FROM scan_file_cache WHERE root_id=$1 AND fingerprint=$2",
    )
    .bind(root)
    .bind(fingerprint)
    .fetch_optional(&mut *conn)
    .await?)
}

pub(super) struct CacheEntry<'a> {
    pub key: &'a str,
    pub hash: &'a [u8],
    pub size: i64,
    pub probe: &'a Probe,
}

// All probes in one bounded window share a single fenced commit. Readers
// never see a partially registered hash, stream or probe.
pub(super) async fn cache(
    pg: &Pg,
    input: super::ScanInput<'_>,
    entries: &[CacheEntry<'_>],
) -> Result<(), Error> {
    use sqlx::{Postgres, QueryBuilder};
    debug_assert!((1..=super::warm::WINDOW).contains(&entries.len()));
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    guard(&mut tx, input.job).await?;
    guard_root(&mut tx, input.root).await?;
    let mut contents =
        QueryBuilder::<Postgres>::new("INSERT INTO media_contents(sha256,size_bytes) ");
    contents.push_values(entries, |mut b, row| {
        b.push_bind(row.hash).push_bind(row.size);
    });
    contents
        .push(" ON CONFLICT DO NOTHING")
        .build()
        .execute(&mut *tx)
        .await?;
    // Identical files can occur more than once in a scan window. PostgreSQL
    // cannot update the same conflict target twice in a single statement.
    let mut seen = std::collections::HashSet::new();
    let streams: Vec<_> = entries
        .iter()
        .filter_map(|row| {
            let Probe::Valid(audio) = row.probe else {
                return None;
            };
            let format = audio.format.as_ref()?;
            seen.insert((row.hash, row.size, audio.stream))
                .then_some((row, audio.stream, format))
        })
        .collect();
    if !streams.is_empty() {
        let mut formats = QueryBuilder::<Postgres>::new(
            "INSERT INTO media_formats(sha256,size_bytes,stream_index,container,codec,content_type) ",
        );
        formats.push_values(streams, |mut b, (row, stream, format)| {
            b.push_bind(row.hash)
                .push_bind(row.size)
                .push_bind(stream)
                .push_bind(&format.container)
                .push_bind(&format.codec)
                .push_bind(&format.content_type);
        });
        formats
            .push(REFRESH_FORMAT)
            .build()
            .execute(&mut *tx)
            .await?;
    }
    let mut cache = QueryBuilder::<Postgres>::new(
        "INSERT INTO scan_file_cache(root_id,fingerprint,sha256,size_bytes,probe) ",
    );
    cache.push_values(entries, |mut b, row| {
        b.push_bind(input.root.root_id)
            .push_bind(row.key)
            .push_bind(row.hash)
            .push_bind(row.size)
            .push_bind(Json(row.probe));
    });
    cache
        .push(" ON CONFLICT DO NOTHING")
        .build()
        .execute(&mut *tx)
        .await?;
    guard(&mut tx, input.job).await?;
    tx.commit().await?;
    Ok(())
}

// Old probes did not retain stream counts or start times. Promote a previously
// rejected M4A only after probing that exact stream again under the new rules.
const REFRESH_FORMAT: &str = " ON CONFLICT (sha256,size_bytes,stream_index)
    DO UPDATE SET content_type=excluded.content_type
    WHERE media_formats.content_type IS NULL AND excluded.content_type='audio/mp4'
      AND (media_formats.container,media_formats.codec)=('mp4','aac')
      AND (excluded.container,excluded.codec)=('mp4','aac')";

pub(super) async fn register_media(
    conn: &mut PgConnection,
    hash: &[u8],
    size: i64,
    probe: &Probe,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO media_contents(sha256,size_bytes) VALUES($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(hash)
    .bind(size)
    .execute(&mut *conn)
    .await?;
    if let Probe::Valid(audio) = probe
        && let Some(format) = &audio.format
    {
        sqlx::query(&format!(
            "INSERT INTO media_formats(sha256,size_bytes,stream_index,container,codec,content_type)
             VALUES($1,$2,$3,$4,$5,$6){REFRESH_FORMAT}"
        ))
        .bind(hash)
        .bind(size)
        .bind(audio.stream)
        .bind(&format.container)
        .bind(&format.codec)
        .bind(&format.content_type)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

#[derive(sqlx::FromRow, Serialize, Deserialize)]
pub struct Location {
    pub(super) location_id: Uuid,
    item_id: Uuid,
    pub relative_path: String,
    pub path_claimed: bool,
    pub files: Json<Vec<String>>,
    source_file_keys: Option<Json<Vec<FileKey>>>,
    version_id: Option<Uuid>,
    move_identity: Option<Vec<u8>>,
    state: String,
    diagnostic: Option<String>,
}

#[derive(sqlx::FromRow)]
pub struct ClaimedSource {
    files: Json<Vec<String>>,
    move_identity: Option<Vec<u8>>,
    source_file_keys: Option<Json<Vec<FileKey>>>,
}

impl ClaimedSource {
    pub fn matches(&self, prepared: &Prepared) -> bool {
        if self.move_identity.is_some() && self.move_identity == prepared.move_identity {
            return true;
        }
        // A metadata-only chapter replacement changes the timeline digest.
        // Neither the filenames nor their physical membership has moved.
        let same_files = self
            .source_file_keys
            .as_ref()
            .is_some_and(|old| prepared.source_file_keys().as_ref() == Some(&old.0));
        same_files
            && (self.move_identity == prepared.move_identity
                || (prepared.state == "available" && self.files.0 == prepared.files))
    }
}

pub async fn claimed_source(
    pg: &Pg,
    root: Uuid,
    path: &str,
) -> Result<Option<ClaimedSource>, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    Ok(sqlx::query_as(
        "SELECT files,move_identity,source_file_keys FROM scan_locations
         WHERE root_id=$1 AND relative_path=$2 AND path_claimed",
    )
    .bind(root)
    .bind(path)
    .fetch_optional(&mut *conn)
    .await?)
}

pub async fn continues_claim(
    pg: &Pg,
    root: Uuid,
    path: &str,
    prepared: &Prepared,
) -> Result<bool, Error> {
    let keys: Vec<_> = prepared.file_keys().collect();
    let mut conn = pg.acquire_for_scan().await?;
    #[derive(sqlx::FromRow)]
    struct Claim {
        source_file_keys: Option<Json<Vec<FileKey>>>,
        version_id: Option<Uuid>,
        move_identity: Option<Vec<u8>>,
        files: Json<Vec<String>>,
    }
    let claim: Option<Claim> = sqlx::query_as(
        "SELECT source_file_keys,version_id,move_identity,files FROM scan_locations
         WHERE root_id=$1 AND relative_path=$2 AND path_claimed",
    )
    .bind(root)
    .bind(path)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(claim) = claim else {
        return Ok(false);
    };
    if let Some(previous) = claim.source_file_keys {
        // Compare sorted keys with multiplicity: an observed name can account
        // for only one prior member, even if several members were hard links.
        let mut current: Vec<_> = keys.into_iter().flatten().collect();
        current.sort_unstable();
        let mut current = current.into_iter();
        return Ok(previous
            .iter()
            .all(|old| current.find(|key| key >= old) == Some(*old)));
    }

    let (Some(version), Some(identity)) = (claim.version_id, claim.move_identity) else {
        return Ok(false);
    };
    if keys.len() < claim.files.len() {
        return Ok(false);
    }
    // Locations from older schemas have only the ordered move digest. Use
    // names or unique verified bytes to recover the previous key order, then
    // check the legacy digest. This requires the original physical files.
    let tracks: Vec<Track> = sqlx::query_as(
        "SELECT sha256 AS sha,size_bytes AS size,stream_index AS stream,offset_ms,duration_ms,label
         FROM media_tracks WHERE version_id=$1 ORDER BY ordinal",
    )
    .bind(version)
    .fetch_all(&mut *conn)
    .await?;
    let chapters: Vec<Chapter> = sqlx::query_as(
        "SELECT title,start_ms,end_ms FROM media_chapters
         WHERE version_id=$1 ORDER BY start_ms,end_ms,title COLLATE \"C\"",
    )
    .bind(version)
    .fetch_all(&mut *conn)
    .await?;
    let matches = |old_keys: Option<Vec<FileKey>>| {
        old_keys.is_some_and(|keys| move_identity(&keys, &tracks, &chapters) == identity)
    };
    let by_name: BTreeMap<_, _> = prepared.files.iter().zip(keys.iter().copied()).collect();
    if matches(
        claim
            .files
            .iter()
            .map(|name| by_name.get(name).copied().flatten())
            .collect(),
    ) {
        return Ok(true);
    }
    if prepared.tracks.len() != keys.len() {
        return Ok(false);
    }
    let mut by_bytes = BTreeMap::new();
    for (track, key) in prepared.tracks.iter().zip(keys) {
        by_bytes
            .entry((track.sha.as_slice(), track.size))
            .and_modify(|candidate| *candidate = None)
            .or_insert(key);
    }
    Ok(matches(
        tracks
            .iter()
            .map(|track| {
                by_bytes
                    .get(&(track.sha.as_slice(), track.size))
                    .copied()
                    .flatten()
            })
            .collect(),
    ))
}

pub async fn moves(pg: &Pg, root: Uuid, identity: &[u8]) -> Result<Vec<Location>, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    Ok(
        sqlx::query_as(
            "SELECT * FROM scan_locations WHERE root_id=$1 AND move_identity=$2 LIMIT 2",
        )
        .bind(root)
        .bind(identity)
        .fetch_all(&mut *conn)
        .await?,
    )
}

pub async fn record_recheck(
    pg: &Pg,
    job: Execution,
    root: &Root,
    path: &str,
    diagnostic: &str,
) -> Result<i64, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    guard(&mut tx, job).await?;
    guard_root(&mut tx, root).await?;
    let updated = sqlx::query(
        "UPDATE scan_locations SET diagnostic=$3
         WHERE root_id=$1 AND relative_path=$2 AND path_claimed AND state<>'missing'
             AND diagnostic IS DISTINCT FROM $3",
    )
    .bind(root.root_id)
    .bind(path)
    .bind(diagnostic)
    .execute(&mut *tx)
    .await?;
    guard(&mut tx, job).await?;
    tx.commit().await?;
    Ok(updated.rows_affected() as i64)
}

pub enum Publication {
    Written(i64),
    Deferred,
    Changed,
}

pub async fn publish(
    pg: &Pg,
    job: Execution,
    root: &Root,
    path: &str,
    mut data: Prepared,
    copy_tracks: bool,
    sources_current: impl FnOnce(&Prepared) -> bool,
) -> Result<Publication, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    guard(&mut tx, job).await?;
    guard_root(&mut tx, root).await?;
    let location: Option<Location> = sqlx::query_as(
        "SELECT * FROM scan_locations WHERE root_id=$1 AND relative_path=$2 AND path_claimed",
    )
    .bind(root.root_id)
    .bind(path)
    .fetch_optional(&mut *tx)
    .await?;
    if location.is_none() && data.state == "pending" && root.trust_local_moves {
        // Keep the unresolved file in scan diagnostics until its identity can be checked.
        tx.rollback().await?;
        return Ok(Publication::Deferred);
    }
    let existing = location.as_ref();
    let source_file_keys = if data.state == "pending" {
        existing.and_then(|location| location.source_file_keys.clone())
    } else if root.trust_local_moves {
        data.source_file_keys().map(Json)
    } else {
        None
    };
    let (item, old_metadata, overrides) = if let Some(location) = existing {
        let (_, _, metadata, overrides) = catalog::lock_item(&mut tx, location.item_id).await?;
        // Only a plain fallback belongs to the logical item after a
        // verified move. A parsed title must follow the selected policy,
        // including switching subtitle parsing back off.
        let group = std::path::Path::new(path);
        let (fallback, source) = if data.files.len() == 1 && data.files[0] == path {
            (group.file_stem(), "filename")
        } else {
            (group.file_name(), "directory")
        };
        if root.trust_local_moves
            && data
                .metadata
                .sources
                .get("title")
                .is_some_and(|s| s == source)
            && data.metadata.fields.title.as_deref() == fallback.and_then(|s| s.to_str())
            && metadata.sources.get("title").is_some_and(|s| s == source)
            && metadata.sources.get("subtitle").is_none_or(|s| s != source)
        {
            data.metadata
                .fields
                .title
                .clone_from(&metadata.fields.title);
        }
        if data.state == "pending" {
            data.metadata = metadata.0.clone();
            data.move_identity.clone_from(&location.move_identity);
            data.files.clone_from(&location.files.0);
        }
        (location.item_id, Some(metadata.0), overrides.0)
    } else {
        let title = data.metadata.fields.title.as_deref().ok_or(Error::Schema)?;
        let id = sqlx::query_scalar(
            "INSERT INTO catalog_items(library_id,title,title_key,search_fields,metadata,availability)
             VALUES($1,$2,$3,ARRAY[$3],$4,'unavailable') RETURNING item_id",
        ).bind(root.library_id).bind(title).bind(catalog::normalized(title))
            .bind(Json(&data.metadata)).fetch_one(&mut *tx).await?;
        (id, None, Fields::default())
    };
    let previous: (Option<Uuid>, Option<Uuid>, String) = sqlx::query_as(
        "SELECT version_id,cover_id,availability FROM catalog_items WHERE item_id=$1",
    )
    .bind(item)
    .fetch_one(&mut *tx)
    .await?;
    let version = match data.duration {
        Some(duration) => Some(ensure_version(&mut tx, item, &data, duration).await?),
        None if data.state == "pending" => previous.0,
        None => None,
    };
    let cover = match (version, data.cover.as_ref()) {
        (Some(version), Some(cover)) => Some(ensure_cover(&mut tx, version, cover).await?),
        (_, _) if data.state == "pending" => previous.1,
        _ => None,
    };
    let availability = match data.state {
        "available" => "available",
        "pending" => "processing",
        _ => "unavailable",
    };
    let changed = old_metadata.as_ref() != Some(&data.metadata)
        || previous != (version, cover, availability.to_owned());
    if changed {
        let metadata_changed = old_metadata.as_ref() != Some(&data.metadata);
        if metadata_changed {
            let projection = catalog::project(&mut tx, data.metadata.clone(), overrides).await?;
            catalog::set_entities(&mut tx, item, &projection.entities, &projection.volumes).await?;
            sqlx::query("UPDATE catalog_items SET title=$2,title_key=$3,search_fields=$4,metadata=$5 WHERE item_id=$1")
                .bind(item).bind(projection.title).bind(projection.key).bind(projection.search).bind(Json(&data.metadata))
                .execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE catalog_items SET version_id=$2,cover_id=$3,availability=$4,revision=revision+$5 WHERE item_id=$1")
            .bind(item).bind(version).bind(cover).bind(availability).bind(i64::from(existing.is_some()))
            .execute(&mut *tx).await?;
    }

    let history_changed = existing.is_none_or(|old| {
        let changed_move_identity = old.move_identity != data.move_identity
            && (old.move_identity.is_some() || old.source_file_keys.is_some());
        !old.path_claimed
            || old.relative_path != path
            || old.version_id != version
            || changed_move_identity
            || old.files.0 != data.files
            || old.state != data.state
    });
    let location_changed =
        history_changed || existing.is_some_and(|old| old.diagnostic.as_deref() != data.diagnostic);
    // Recording the first identity evidence on an existing row is bookkeeping.
    // It does not publish a location history, create a version or advance a revision.
    if location_changed || existing.is_some_and(|old| old.source_file_keys != source_file_keys) {
        let location_id: Uuid = match existing {
            Some(old) => sqlx::query_scalar(
                "UPDATE scan_locations SET relative_path=$2,version_id=$3,move_identity=$4,files=$5,state=$6,diagnostic=$7,path_claimed=true,source_file_keys=$8
                 WHERE location_id=$1 RETURNING location_id",
            ).bind(old.location_id).bind(path).bind(version).bind(&data.move_identity).bind(Json(&data.files))
                .bind(data.state).bind(data.diagnostic).bind(source_file_keys).fetch_one(&mut *tx).await?,
            None => sqlx::query_scalar(
                "INSERT INTO scan_locations(library_id,root_id,item_id,relative_path,version_id,move_identity,files,state,diagnostic,source_file_keys)
                 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING location_id",
            ).bind(root.library_id).bind(root.root_id).bind(item).bind(path).bind(version).bind(&data.move_identity)
                .bind(Json(&data.files)).bind(data.state).bind(data.diagnostic).bind(source_file_keys).fetch_one(&mut *tx).await?,
        };
        if history_changed {
            sqlx::query("INSERT INTO scan_location_history(location_id,generation,relative_path,version_id,files,state)
                         VALUES($1,$2,$3,$4,$5,$6)")
                .bind(location_id).bind(root.generation).bind(path).bind(version).bind(Json(&data.files))
                .bind(data.state).execute(&mut *tx).await?;
        }
    }
    if data.state == "available" {
        let version = version.ok_or(Error::Schema)?;
        if copy_tracks {
            super::track_health::finish_verification(&mut tx, &data.tracks).await?;
            if !data
                .tracks
                .iter()
                .any(|t| matches!(t.snapshot, super::objects::Verification::WriteFailed))
            {
                sqlx::query("DELETE FROM media_source_versions WHERE version_id=$1")
                    .bind(version)
                    .execute(&mut *tx)
                    .await?;
            }
        } else {
            super::source::bind(&mut tx, version, root, &data).await?;
        }
    }
    // A lock wait or version insert can outlast the filesystem view checked by the worker.
    // Keep the new rows private until the final bounded stat checks succeed.
    if !sources_current(&data) {
        tx.rollback().await?;
        return Ok(Publication::Changed);
    }
    guard(&mut tx, job).await?;
    tx.commit().await?;
    Ok(Publication::Written(i64::from(changed || location_changed)))
}

pub(super) async fn ensure_version(
    conn: &mut PgConnection,
    item: Uuid,
    data: &Prepared,
    duration: i64,
) -> Result<Uuid, Error> {
    let sig = data.signature();
    let old = sqlx::query_scalar(
        "SELECT version_id FROM media_versions WHERE item_id=$1 AND signature=$2",
    )
    .bind(item)
    .bind(&sig)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = old {
        return Ok(id);
    }
    let id = sqlx::query_scalar("INSERT INTO media_versions(item_id,signature,duration_ms) VALUES($1,$2,$3) RETURNING version_id")
        .bind(item).bind(sig).bind(duration).fetch_one(&mut *conn).await?;

    let mut offset = Vec::new();
    let mut lengths = Vec::new();
    let mut labels = Vec::new();
    let mut streams = Vec::new();
    let mut hashes = Vec::new();
    let mut sizes = Vec::new();
    for track in &data.tracks {
        offset.push(track.offset_ms);
        lengths.push(track.duration_ms);
        labels.push(track.label.as_deref());
        streams.push(track.stream);
        hashes.push(track.sha.as_slice());
        sizes.push(track.size);
    }
    sqlx::query(
        "INSERT INTO media_tracks(version_id,ordinal,offset_ms,duration_ms,label,stream_index,sha256,size_bytes)
         SELECT $1,u.ordinal,u.offset_ms,u.duration_ms,u.label,u.stream_index,u.sha256,u.size_bytes
         FROM unnest($2::bigint[],$3::bigint[],$4::text[],$5::int[],$6::bytea[],$7::bigint[])
         WITH ORDINALITY AS u(offset_ms,duration_ms,label,stream_index,sha256,size_bytes,ordinal)",
    ).bind(id).bind(offset).bind(lengths).bind(labels).bind(streams).bind(hashes).bind(sizes)
        .execute(&mut *conn).await?;
    sqlx::query(
        "INSERT INTO media_chapters(version_id,title,start_ms,end_ms)
         SELECT $1,c.title,c.start_ms,c.end_ms FROM jsonb_to_recordset($2)
          AS c(title text,start_ms bigint,end_ms bigint)",
    )
    .bind(id)
    .bind(Json(&data.chapters))
    .execute(conn)
    .await?;
    Ok(id)
}

async fn ensure_cover(
    conn: &mut PgConnection,
    version: Uuid,
    cover: &Cover,
) -> Result<Uuid, Error> {
    let old = sqlx::query_scalar(
        "SELECT cover_id FROM media_covers WHERE version_id=$1 AND sha256=$2 AND size_bytes=$3",
    )
    .bind(version)
    .bind(&cover.hash)
    .bind(cover.size)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = old {
        return Ok(id);
    }
    Ok(sqlx::query_scalar(
        "INSERT INTO media_covers(version_id,sha256,size_bytes,extension) VALUES($1,$2,$3,$4) RETURNING cover_id",
    ).bind(version).bind(&cover.hash).bind(cover.size).bind(cover.extension).fetch_one(conn).await?)
}

#[derive(Serialize)]
pub struct FileDiagnostic {
    pub state: &'static str,
    pub code: &'static str,
}

pub type FileDiagnostics = BTreeMap<String, FileDiagnostic>;

#[derive(sqlx::FromRow)]
pub(super) struct Scope {
    pub target_item_id: Option<Uuid>,
    pub automatic: bool,
    pub local_paths: Option<Vec<String>>,
}

pub(super) async fn scope(pg: &Pg, job: Execution) -> Result<Scope, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    Ok(
        sqlx::query_as(
            "SELECT target_item_id,automatic,local_paths FROM scan_jobs WHERE job_id=$1",
        )
        .bind(job.job_id)
        .fetch_one(&mut *conn)
        .await?,
    )
}

pub async fn target_path(pg: &Pg, root: Uuid, target: Uuid) -> Result<Option<String>, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    Ok(sqlx::query_scalar(
        // An older per-disc record may still have readable files, but its
        // parent now owns them. A targeted retry must never resurrect it.
        "SELECT old.relative_path FROM scan_locations old
         WHERE old.root_id=$1 AND old.item_id=$2 AND old.path_claimed AND NOT EXISTS (
             SELECT FROM scan_locations parent WHERE parent.root_id=old.root_id AND parent.path_claimed
               AND parent.state<>'missing' AND starts_with(old.relative_path,parent.relative_path||'/'))",
    )
    .bind(root)
    .bind(target)
    .fetch_optional(&mut *conn)
    .await?)
}

pub async fn finish_target(
    pg: &Pg,
    job: Execution,
    root: &Root,
    state: &str,
    diagnostics: &FileDiagnostics,
) -> Result<(), Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    guard(&mut tx, job).await?;
    guard_root(&mut tx, root).await?;
    sqlx::query(
        "UPDATE scan_runs SET state=$4,file_diagnostics=$5
        WHERE job_id=$1 AND execution_generation=$2 AND root_id=$3",
    )
    .bind(job.job_id)
    .bind(job.generation)
    .bind(root.root_id)
    .bind(state)
    .bind(Json(diagnostics))
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE scan_jobs SET coverage=coverage||jsonb_build_object($2::text,'targeted') WHERE job_id=$1")
        .bind(job.job_id).bind(root.root_id.to_string()).execute(&mut *tx).await?;
    guard(&mut tx, job).await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RootCoverage {
    Complete,
    Changed,
    Interrupted,
    Offline,
}

impl RootCoverage {
    fn state(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Interrupted | Self::Changed => "interrupted",
            Self::Offline => "offline",
        }
    }

    pub(super) fn error(self) -> Option<&'static str> {
        match self {
            Self::Complete => None,
            Self::Interrupted => Some("COVERAGE_INTERRUPTED"),
            Self::Changed => Some(super::automation::CHANGED),
            Self::Offline => Some("ROOT_OFFLINE"),
        }
    }
}

pub(super) async fn finish_root(
    pg: &Pg,
    job: Execution,
    root: &Root,
    proposed: RootCoverage,
    settle_missing: bool,
    automatic: bool,
) -> Result<(RootCoverage, i64), Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    guard(&mut tx, job).await?;
    guard_root(&mut tx, root).await?;
    // Keep the aggregate lock even if filesystem observations force the
    // tentative writes to be rolled back to the savepoint.
    sqlx::query("SELECT library_id FROM libraries WHERE library_id=$1 FOR UPDATE")
        .bind(root.library_id)
        .execute(&mut *tx)
        .await?;
    let mut tentative = tx.begin().await?;
    let missing = if proposed == RootCoverage::Complete && settle_missing {
        sqlx::query(
            "WITH missing AS (
                UPDATE scan_locations SET state='missing',diagnostic=NULL
                  WHERE root_id=$1 AND path_claimed AND state<>'missing' AND NOT EXISTS (
                    SELECT FROM scan_inventory_groups g WHERE g.job_id=$3 AND g.root_id=$1
                      AND g.path_hash=sha256(convert_to(scan_locations.relative_path,'UTF8'))
                      AND g.group_path=scan_locations.relative_path)
                  RETURNING location_id,relative_path,version_id,files,state
             ) INSERT INTO scan_location_history(location_id,generation,relative_path,version_id,files,state)
               SELECT location_id,$2,relative_path,version_id,files,state FROM missing",
        ).bind(root.root_id).bind(root.generation).bind(job.job_id).execute(&mut *tentative).await?.rows_affected() as i64
    } else {
        0
    };
    write_coverage(&mut tentative, job, root, proposed).await?;
    guard(&mut tentative, job).await?;
    // The updates above can wait behind a catalog writer. Confirm the
    // inventory and missing members while those tentative rows are private.
    let actual = confirm_coverage(
        &mut tentative,
        Checkpoint { pg, job, root },
        proposed,
        missing > 0,
        automatic,
    )
    .await?;
    let written = if actual == proposed {
        tentative.commit().await?;
        missing
    } else {
        tentative.rollback().await?;
        write_coverage(&mut tx, job, root, actual).await?;
        0
    };
    guard(&mut tx, job).await?;
    tx.commit().await?;
    Ok((actual, written))
}

async fn confirm_coverage(
    conn: &mut PgConnection,
    checkpoint: Checkpoint<'_>,
    proposed: RootCoverage,
    has_missing: bool,
    automatic: bool,
) -> Result<RootCoverage, Error> {
    let root = checkpoint.root;
    let Ok(pin) = root.open() else {
        return Ok(RootCoverage::Offline);
    };
    if proposed == RootCoverage::Changed {
        return Ok(proposed);
    }
    let mut current =
        proposed == RootCoverage::Complete && checkpoint.current_on(conn, &pin, None).await?;
    if !current && automatic && checkpoint.changed_on(conn, &pin).await? {
        return Ok(RootCoverage::Changed);
    }
    if current && has_missing {
        let mut paths = sqlx::query_scalar::<_, String>(
            // A former per-disc item can now belong to its parent book (or
            // vice versa). Accept a still-present path only if that exact
            // member is accounted for by a live, observed group in this root.
            "WITH assigned AS (
                 SELECT n.relative_path, members.path FROM scan_locations n
                 JOIN scan_inventory_groups g ON g.job_id=$3 AND g.root_id=n.root_id
                    AND g.path_hash=sha256(convert_to(n.relative_path,'UTF8')) AND g.group_path=n.relative_path
                 CROSS JOIN LATERAL jsonb_array_elements_text(n.files) members(path)
                 WHERE n.root_id=$1 AND n.path_claimed AND n.state='available'
             )
             SELECT files.path FROM scan_locations l JOIN scan_location_history h USING(location_id)
             CROSS JOIN LATERAL jsonb_array_elements_text(h.files) files(path)
             WHERE l.root_id=$1 AND l.path_claimed AND l.state='missing'
               AND h.generation=$2 AND h.state='missing'
               AND NOT EXISTS (SELECT FROM assigned a WHERE a.path=files.path
                    AND (starts_with(a.relative_path,l.relative_path||'/')
                      OR starts_with(l.relative_path,a.relative_path||'/')))",
        ).bind(root.root_id).bind(root.generation).bind(checkpoint.job.job_id).fetch(conn);
        while let Some(path) = paths.try_next().await? {
            if !files::missing(&pin, &path) && !files::excluded(&pin, std::path::Path::new(&path)) {
                current = false;
                break;
            }
        }
    }
    // A held directory descriptor remains readable after the configured
    // root goes away. Verify the configured path again before committing.
    Ok(if root.open().is_err() {
        RootCoverage::Offline
    } else if current {
        RootCoverage::Complete
    } else {
        RootCoverage::Interrupted
    })
}

async fn write_coverage(
    conn: &mut PgConnection,
    job: Execution,
    root: &Root,
    coverage: RootCoverage,
) -> Result<(), Error> {
    let state = coverage.state();
    sqlx::query(
        "UPDATE library_roots SET
            availability=CASE WHEN $2='offline' THEN 'offline' ELSE 'online' END,
            scan_coverage=CASE WHEN $3 THEN scan_coverage WHEN $2='complete' THEN 'complete' ELSE 'interrupted' END,
            reconciled_at=clock_timestamp()
         WHERE root_id=$1",
    )
    .bind(root.root_id)
    .bind(state)
    .bind(coverage==RootCoverage::Changed)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE libraries SET availability=(SELECT CASE
           WHEN bool_and(availability='online') THEN 'online'
           WHEN bool_and(availability='offline') THEN 'offline'
           WHEN bool_and(availability='unknown') THEN 'unknown'
           ELSE 'degraded' END FROM library_roots WHERE library_id=$1 AND detached_at IS NULL) WHERE library_id=$1",
    )
    .bind(root.library_id)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE scan_runs SET state=$3
         WHERE job_id=$1 AND root_id=$2 AND execution_generation=$4",
    )
    .bind(job.job_id)
    .bind(root.root_id)
    .bind(state)
    .bind(job.generation)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE scan_jobs SET coverage=coverage||$2 WHERE job_id=$1")
        .bind(job.job_id)
        .bind(Json(BTreeMap::<Uuid, Value>::from([(
            root.root_id,
            json!(state),
        )])))
        .execute(&mut *conn)
        .await?;
    Ok(())
}
