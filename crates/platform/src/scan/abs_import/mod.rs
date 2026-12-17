//! Operator-only migration from the locked ABS audiobook export.
mod input;
mod listening;
mod reading;

use std::{
    fs::{self, File, OpenOptions},
    io::{BufWriter, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, types::Json};
use uuid::Uuid;

use crate::pg::{self, catalog, playback};

pub(super) use self::input::Seconds;
use self::input::{Book, Bundle, Mapping, hex, read};
use self::reading::{ChapterProjection, Media, TrackSource};
use super::{Settings, process, store};

const FENCE: i64 = 290861884;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, sqlx::FromRow)]
struct State {
    item_id: Uuid,
    source_library: Uuid,
    source_media: Uuid,
    first_version: Uuid,
    last_version: Uuid,
    last_folder: Uuid,
    last_source_path: String,
    #[serde(default)]
    last_track_paths: Option<Json<Vec<std::path::PathBuf>>>,
    #[serde(default)]
    metadata_revision: i64,
    last_scan_ms: i64,
    last_fingerprint: Vec<u8>,
    live_version: Option<Uuid>,
    library_id: Uuid,
    snapshot_only: bool,
    version_count: i64,
}

impl State {
    fn compatible(&self, book: &Book, library: Uuid) -> bool {
        self.source_library == book.library_id
            && self.source_media == book.media.id
            && self.library_id == library
            && self.snapshot_only
            && self.live_version == Some(self.last_version)
    }

    fn same_media(&self, version: Option<&VerifiedVersion>) -> bool {
        version.is_some_and(|v| {
            v.timeline.media_version_id == self.last_version
                && v.fingerprint == self.last_fingerprint
        })
    }

    fn same_location(&self, book: &Book, media: &Media) -> bool {
        self.last_folder == book.folder_id
            && self.last_source_path == book.rel_path
            && self
                .last_track_paths
                .as_ref()
                .is_some_and(|paths| paths.0 == media.paths)
    }

    fn source_version_proven(&self, version: Option<&VerifiedVersion>) -> bool {
        // The entire recorded lineage must be explained by this input. The
        // chapter projection may differ without changing the track layout.
        self.same_media(version)
            && version.is_some_and(|v| v.includes_first && v.source_versions == self.version_count)
    }
}

#[derive(Deserialize, Serialize)]
struct PlanItem<Listening = Value> {
    source_item: Uuid,
    target_library: Uuid,
    outcome: String,
    reason: String,
    prior: Option<State>,
    media_fingerprint: Option<String>,
    tracks: Vec<TrackSource>,
    listening: Vec<Listening>,
    similar_title_items: Vec<Uuid>,
}

// Apply always checks listening records and account permissions afresh. Keep
// the approved identifiers and versions, without rebuilding every JSON report.
type Approved = PlanItem<serde::de::IgnoredAny>;

#[derive(Deserialize)]
struct Plan {
    format: u8,
    source_instance: Uuid,
    input_sha256: String,
    mapping_sha256: String,
    storage_id: Uuid,
    items: Vec<Approved>,
}

// A failure midway through building a large plan must not leave a truncated
// plan at the requested destination or overwrite an existing approval.
struct PendingPlan(PathBuf);

impl Drop for PendingPlan {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub async fn cli(args: &[String]) -> Result<()> {
    let (mode, bundle, map, path, tail) = match args {
        [mode, bundle, map, path, tail @ ..] => (mode, bundle, map, path, tail),
        _ => bail!(
            "usage: audiobook-api abs-import preview BUNDLE MAPPING NEW_PLAN | apply BUNDLE MAPPING PLAN BATCH_UUID [RETRY_OF_UUID]"
        ),
    };
    let (mut bundle, input_sha) = read::<Bundle>(bundle)?;
    let (map, mapping_sha) = read::<Mapping>(map)?;
    bundle.validate_and_index(&map)?;
    ensure!(
        map.roots.values().all(|root| root.is_absolute()),
        "media roots must be absolute"
    );
    let settings = Settings::from_env()?;
    let mut conn = pg::migration_connection().await?;
    sqlx::raw_sql(
        "SET lock_timeout='3s';
         SET statement_timeout='15s';
         SET idle_in_transaction_session_timeout='20s';
         SET transaction_timeout='45s';",
    )
    .execute(&mut conn)
    .await
    .map_err(database)?;
    pg::validate_ledger(&mut conn).await.map_err(platform)?;
    match (mode.as_str(), tail) {
        ("preview", []) => {
            let storage_id = storage(&mut conn, &settings).await?;
            let destination = Path::new(path);
            ensure!(!destination.try_exists()?, "preview file already exists");
            let temporary = destination.with_file_name(format!(".abs-plan-{}.tmp", Uuid::new_v4()));
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)
                .context("create new preview file")?;
            let pending = PendingPlan(temporary);
            let mut output = BufWriter::new(file);
            let header = json!({"format":2, "source_instance":bundle.source_instance,
                "input_sha256":input_sha, "mapping_sha256":mapping_sha, "storage_id":storage_id});
            writeln!(output, "{{")?;
            for (field, value) in header.as_object().expect("plan fields") {
                writeln!(output, "  \"{field}\": {value},")?;
            }
            write!(output, "  \"items\": [")?;
            for (index, book) in bundle.items.iter().enumerate() {
                let media = reading::inspect(book, &map, &settings).await;
                let mut tx = conn
                    .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
                    .await
                    .map_err(database)?;
                let row = preview(&mut tx, &bundle, &map, book, media).await?;
                tx.commit().await.map_err(database)?;
                if index != 0 {
                    write!(output, ",")?;
                }
                writeln!(output)?;
                serde_json::to_writer_pretty(&mut output, &row)?;
            }
            writeln!(output, "\n  ]\n}}")?;
            output.flush()?;
            output.get_ref().sync_all()?;
            // Atomic no-replace publication on the destination filesystem.
            fs::hard_link(&pending.0, destination).context("publish preview file")?;
            drop(pending);
            let parent = destination
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            File::open(parent)?.sync_all()?;
            println!(
                "{}",
                json!({"event":"abs_import_preview","items":bundle.items.len(),"storage_id":storage_id})
            );
            Ok(())
        }
        ("apply", [batch, retry @ ..]) if retry.len() <= 1 => {
            let batch = Uuid::parse_str(batch).context("invalid batch UUID")?;
            let retry = retry
                .first()
                .map(|value| Uuid::parse_str(value))
                .transpose()?;
            let (plan, digest) = read::<Plan>(path)?;
            ensure!(
                plan.format == 2,
                "preview format changed; create a new preview"
            );
            ensure!(
                plan.source_instance == bundle.source_instance
                    && plan.input_sha256 == input_sha
                    && plan.mapping_sha256 == mapping_sha,
                "approved preview does not match bundle or mapping"
            );
            ensure!(
                plan.items.len() == bundle.items.len()
                    && plan
                        .items
                        .iter()
                        .zip(&bundle.items)
                        .all(|(row, book)| row.source_item == book.id
                            && row.target_library == map.libraries[&book.library_id]),
                "preview item set or library differs"
            );
            let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
                .bind(FENCE)
                .fetch_one(&mut conn)
                .await
                .map_err(database)?;
            ensure!(locked, "an import, backup or restore is already active");
            ensure!(
                storage(&mut conn, &settings).await? == plan.storage_id,
                "preview targets a different media store"
            );
            let prepared_storage = tokio::task::spawn_blocking({
                let path = settings.media_dir.clone();
                move || process::prepare(&path)
            })
            .await?
            .context("initialize bounded import probe slot")?;
            ensure!(
                prepared_storage == plan.storage_id,
                "media storage binding changed"
            );
            apply(
                &mut conn, &bundle, &map, &plan, &digest, batch, retry, &settings,
            )
            .await
        }
        _ => bail!(
            "expected preview BUNDLE MAPPING NEW_PLAN or apply BUNDLE MAPPING PLAN BATCH_UUID [RETRY_OF_UUID]"
        ),
    }
}

async fn storage(conn: &mut PgConnection, settings: &Settings) -> Result<Uuid> {
    let bound: Option<Uuid> = sqlx::query_scalar("SELECT storage_id FROM scan_limits")
        .fetch_one(conn)
        .await
        .map_err(database)?;
    let path = settings.media_dir.join("tracks/.probe-slots/id");
    let contents = crate::local_file::read_async(path, 128)
        .await
        .context("media store has not been initialized by the worker")?;
    let observed: Uuid = std::str::from_utf8(&contents)?
        .trim()
        .parse()
        .context("invalid media storage binding")?;
    ensure!(
        Some(observed) == bound,
        "media store does not belong to the target database"
    );
    Ok(observed)
}

async fn state(
    conn: &mut PgConnection,
    instance: Uuid,
    item: Uuid,
) -> Result<Option<State>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.item_id,a.source_library,a.source_media,a.first_version,a.last_version,a.last_folder,
            a.last_source_path,a.last_track_paths,a.metadata_revision,a.last_scan_ms,a.last_fingerprint,i.version_id AS live_version,i.library_id,i.snapshot_only,
            (SELECT count(*) FROM abs_import_versions v WHERE (v.source_instance,v.source_item)=(a.source_instance,a.source_item)) AS version_count
         FROM abs_import_items a JOIN catalog_items i USING(item_id)
         WHERE a.source_instance=$1 AND a.source_item=$2")
        .bind(instance).bind(item).fetch_optional(conn).await
}

async fn library_conflict(
    conn: &mut PgConnection,
    instance: Uuid,
    source: Uuid,
    target: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT EXISTS(SELECT FROM libraries WHERE library_id=$3) OR EXISTS(
           SELECT FROM abs_import_libraries WHERE source_instance=$1 AND source_library=$2 AND target_library<>$3)")
        .bind(instance).bind(source).bind(target).fetch_one(conn).await
}

fn scan_ms(bundle: &Bundle, book: &Book) -> Option<i64> {
    bundle
        .libraries
        .iter()
        .find(|library| library.id == book.library_id)
        .and_then(|library| library.last_scan)
        .filter(|ms| *ms > 0)
}

fn source_scan_conflict(prior: Option<&State>, scan: i64, same_source: bool) -> bool {
    prior.is_some_and(|s| scan < s.last_scan_ms || (scan == s.last_scan_ms && !same_source))
}

const TIMELINE_CONFLICT: &str = "SAME_SOURCE_VERSION_DIFFERENT_TARGET_TIMELINE";

fn reuse_reason(recorded: Option<&VerifiedVersion>) -> &'static str {
    match recorded {
        Some(version) if version.prior_rounding_version.is_some() => {
            "VERIFIED_V28_V29_PUBLISHED_TIMELINES"
        }
        Some(version) if version.legacy_source => "VERIFIED_V28_SOURCE_TIMELINE",
        Some(version) if version.legacy_chapters => "VERIFIED_V28_CHAPTER_TIMELINE",
        _ => "SAME_SOURCE_ID_AND_MEDIA",
    }
}

struct VerifiedVersion {
    timeline: playback::Timeline,
    fingerprint: Vec<u8>,
    source_versions: i64,
    includes_first: bool,
    prior_rounding_version: Option<Uuid>,
    legacy_source: bool,
    legacy_chapters: bool,
}

async fn recorded_version(
    conn: &mut PgConnection,
    instance: Uuid,
    prior: &State,
    book: &Book,
    media: &Media,
    probed: Option<&[store::Track]>,
) -> std::result::Result<Option<VerifiedVersion>, ObjectError> {
    let legacy = media
        .legacy
        .as_ref()
        .filter(|v| v.fingerprint != media.source.fingerprint);
    let rows: Vec<RecordedVersion> = sqlx::query_as(
        "SELECT a.source_version,a.version_id,v.item_id,v.signature,a.tracks
         FROM abs_import_versions a JOIN media_versions v USING(version_id)
         WHERE (a.source_instance,a.source_item)=($1,$2) AND a.source_version IN ($3,$4)
         ORDER BY (a.source_version=$3) DESC",
    )
    .bind(instance)
    .bind(book.id)
    .bind(&media.source.fingerprint)
    .bind(legacy.map(|version| &version.fingerprint))
    .fetch_all(&mut *conn)
    .await?;
    let Some(chosen) = rows
        .iter()
        .find(|row| {
            row.source_version == prior.last_fingerprint && row.version_id == prior.last_version
        })
        .or_else(|| rows.first())
    else {
        return Ok(None);
    };
    let legacy_source = rows
        .iter()
        .any(|row| row.source_version != media.source.fingerprint);
    for row in &rows {
        let expected = if row.source_version == media.source.fingerprint {
            &media.source
        } else {
            legacy.expect("queried v28 fingerprint")
        };
        if row.item_id != prior.item_id || row.tracks.0 != expected.tracks {
            return Err(ObjectError::Conflict(TIMELINE_CONFLICT));
        }
    }
    let other = rows.iter().find(|row| row.version_id != chosen.version_id);
    let timeline = playback::position_layout(conn, prior.item_id, chosen.version_id).await?;
    let generation = |row: &RecordedVersion| {
        if row.source_version == media.source.fingerprint {
            ChapterProjection::Decimal
        } else {
            ChapterProjection::Legacy
        }
    };
    let projection = if other.is_some() {
        generation(chosen)
    } else if legacy.is_none() || legacy_source {
        ChapterProjection::Either
    } else {
        ChapterProjection::Decimal
    };
    let verified = media
        .verify_projection(conn, book, &timeline, &chosen.signature, projection, probed)
        .await?
        .ok_or(ObjectError::Conflict(TIMELINE_CONFLICT))?;
    let prior_rounding_version = if let Some(other) = other {
        let previous = playback::position_layout(conn, prior.item_id, other.version_id).await?;
        let alternate = media
            .verify_projection(
                conn,
                book,
                &previous,
                &other.signature,
                generation(other),
                probed,
            )
            .await?
            .ok_or(ObjectError::Conflict(TIMELINE_CONFLICT))?;
        if verified.track_signature != alternate.track_signature {
            return Err(ObjectError::Conflict(TIMELINE_CONFLICT));
        }
        Some(other.version_id)
    } else {
        None
    };
    Ok(Some(VerifiedVersion {
        timeline,
        fingerprint: chosen.source_version.clone(),
        source_versions: rows.len() as i64,
        includes_first: rows.iter().any(|row| row.version_id == prior.first_version),
        prior_rounding_version,
        legacy_source,
        legacy_chapters: verified.legacy_chapters,
    }))
}

async fn preview(
    conn: &mut PgConnection,
    bundle: &Bundle,
    map: &Mapping,
    book: &Book,
    media: std::result::Result<Media, reading::Issue>,
) -> Result<PlanItem> {
    let library = map.libraries[&book.library_id];
    let prior = state(conn, bundle.source_instance, book.id)
        .await
        .map_err(database)?;
    let similar_title_items = sqlx::query_scalar(
        "SELECT item_id FROM catalog_items WHERE library_id=$1 AND title_key=$2 AND item_id IS DISTINCT FROM $3
         ORDER BY item_id LIMIT 20")
        .bind(library).bind(catalog::normalized(&book.media.metadata.title)).bind(prior.as_ref().map(|s|s.item_id))
        .fetch_all(&mut *conn).await.map_err(database)?;
    let mut result = PlanItem {
        source_item: book.id,
        target_library: library,
        outcome: "failed".into(),
        reason: String::new(),
        prior,
        media_fingerprint: None,
        tracks: Vec::new(),
        listening: Vec::new(),
        similar_title_items,
    };
    if library_conflict(conn, bundle.source_instance, book.library_id, library)
        .await
        .map_err(database)?
        || result
            .prior
            .as_ref()
            .is_some_and(|s| !s.compatible(book, library))
    {
        result.outcome = "conflict".into();
        result.reason = "SOURCE_OR_TARGET_IDENTITY_CHANGED".into();
        return Ok(result);
    }
    let media = match media {
        Ok(media) => media,
        Err(reason) => {
            result.reason = reason.into();
            return Ok(result);
        }
    };
    let recorded = if let Some(prior) = &result.prior {
        match recorded_version(conn, bundle.source_instance, prior, book, &media, None).await {
            Ok(recorded) => recorded,
            Err(ObjectError::Conflict(reason)) => {
                result.outcome = "conflict".into();
                result.reason = reason.into();
                return Ok(result);
            }
            Err(ObjectError::Database(reason)) => bail!("{reason}"),
            Err(ObjectError::Failed(reason)) => bail!("{reason}"),
        }
    } else {
        None
    };
    let same_media = result
        .prior
        .as_ref()
        .is_some_and(|s| s.same_media(recorded.as_ref()));
    let same_source = same_media
        && result
            .prior
            .as_ref()
            .is_some_and(|s| s.same_location(book, &media));
    if scan_ms(bundle, book)
        .is_none_or(|scan| source_scan_conflict(result.prior.as_ref(), scan, same_source))
    {
        result.outcome = "conflict".into();
        result.reason = "SOURCE_SCAN_STALE_OR_REQUIRED".into();
        return Ok(result);
    }
    let current = recorded
        .as_ref()
        .filter(|_| same_media)
        .map(|v| &v.timeline);
    let first = match (&result.prior, current) {
        (Some(prior), Some(timeline)) if prior.first_version != timeline.media_version_id => Some(
            playback::position_layout(conn, prior.item_id, prior.first_version)
                .await
                .map_err(platform)?,
        ),
        _ => None,
    };
    let source_version_proven = result
        .prior
        .as_ref()
        .is_none_or(|s| s.source_version_proven(recorded.as_ref()));
    result.listening = listening::inspect(
        conn,
        bundle,
        map,
        book,
        &media,
        listening::Target {
            library,
            item: result.prior.as_ref().map(|s| s.item_id),
            new_item: result.prior.is_none(),
            first: first.as_ref().or(current),
            current,
            source_version_proven,
            prior_rounding_version: recorded.as_ref().and_then(|v| v.prior_rounding_version),
        },
        false,
    )
    .await
    .map_err(database)?;
    let (action, reason) = match &result.prior {
        None => ("added", "NEW_SOURCE_ID"),
        Some(_) if !same_media => ("updated", "NEW_SOURCE_MEDIA_REVISION"),
        Some(_) if !same_source => ("updated", "SOURCE_LOCATION_CHANGED"),
        Some(prior)
            if metadata_changed(conn, prior.item_id, book)
                .await
                .map_err(database)? =>
        {
            ("updated", "SOURCE_METADATA_CHANGED")
        }
        Some(_) => ("reused", reuse_reason(recorded.as_ref())),
    };
    result.outcome = action.into();
    result.reason = reason.into();
    result.media_fingerprint = Some(hex(&media.source.fingerprint));
    result.tracks = media.source.tracks;
    Ok(result)
}

async fn metadata_changed(
    conn: &mut PgConnection,
    item: Uuid,
    book: &Book,
) -> Result<bool, sqlx::Error> {
    let prev: Json<catalog::Metadata> =
        sqlx::query_scalar("SELECT metadata FROM catalog_items WHERE item_id=$1")
            .bind(item)
            .fetch_one(conn)
            .await?;
    Ok(prev.fields != book.media.metadata.fields(&book.media.tags))
}

#[allow(clippy::too_many_arguments)]
async fn apply(
    conn: &mut PgConnection,
    bundle: &Bundle,
    map: &Mapping,
    plan: &Plan,
    digest: &str,
    batch: Uuid,
    retry: Option<Uuid>,
    settings: &Settings,
) -> Result<()> {
    let mut tx = conn.begin().await.map_err(database)?;
    if let Some(retry) = retry {
        let eligible: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM abs_import_batches
            WHERE batch_id=$1 AND source_instance=$2 AND state IN ('running','interrupted','partial'))")
            .bind(retry).bind(bundle.source_instance).fetch_one(&mut *tx).await.map_err(database)?;
        ensure!(
            eligible,
            "retry must identify a prior incomplete batch for this source"
        );
    }
    sqlx::query("UPDATE abs_import_batches SET state='interrupted',ended_at=clock_timestamp() WHERE state='running'")
        .execute(&mut *tx).await.map_err(database)?;
    sqlx::query("UPDATE abs_import_pending_tracks SET active=false WHERE active")
        .execute(&mut *tx)
        .await
        .map_err(database)?;
    sqlx::query(
        "INSERT INTO abs_import_batches(batch_id,source_instance,plan_sha256,retry_of,state)
                 VALUES($1,$2,decode($3,'hex'),$4,'running')",
    )
    .bind(batch)
    .bind(bundle.source_instance)
    .bind(digest)
    .bind(retry)
    .execute(&mut *tx)
    .await
    .map_err(database)?;
    tx.commit().await.map_err(database)?;
    let mut counts = std::collections::BTreeMap::new();
    let mut incomplete = false;
    for (book, approved) in bundle.items.iter().zip(&plan.items) {
        let event = match import_book(conn, bundle, map, batch, book, approved, settings).await {
            Ok(event) => event,
            Err(error) => {
                let (outcome, reason) = match error {
                    ObjectError::Failed(reason) => ("failed", reason.to_owned()),
                    ObjectError::Conflict(reason) => ("conflict", reason.to_owned()),
                    ObjectError::Database(reason) => ("failed", reason),
                };
                receipt(conn, batch, book.id, outcome, &reason)
                    .await
                    .map_err(database)?;
                json!({"event":"abs_import_object","batch_id":batch,"source_item":book.id,
                       "outcome":outcome,"reason":reason,"dependent_records":"deferred"})
            }
        };
        let outcome = event["outcome"].as_str().expect("object outcome");
        *counts.entry(outcome.to_owned()).or_insert(0_u32) += 1;
        incomplete |= matches!(outcome, "failed" | "conflict")
            || event["listening"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| matches!(row["outcome"].as_str(), Some("failed" | "conflict")))
            });
        println!("{event}");
        std::io::stdout().flush()?;
    }
    let state = if incomplete { "partial" } else { "complete" };
    let mut tx = conn.begin().await.map_err(database)?;
    sqlx::query(
        "UPDATE abs_import_batches SET state=$2,ended_at=clock_timestamp() WHERE batch_id=$1",
    )
    .bind(batch)
    .bind(state)
    .execute(&mut *tx)
    .await
    .map_err(database)?;
    sqlx::query("UPDATE abs_import_pending_tracks SET active=false WHERE active")
        .execute(&mut *tx)
        .await
        .map_err(database)?;
    tx.commit().await.map_err(database)?;
    println!(
        "{}",
        json!({"event":"abs_import_batch","batch_id":batch,"state":state,"counts":counts,"retry_of":retry})
    );
    ensure!(
        !incomplete,
        "import batch completed with unresolved objects"
    );
    Ok(())
}

#[derive(Debug)]
enum ObjectError {
    Failed(&'static str),
    Conflict(&'static str),
    Database(String),
}

impl From<sqlx::Error> for ObjectError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(db_code(&error))
    }
}

impl From<pg::Error> for ObjectError {
    fn from(error: pg::Error) -> Self {
        match error {
            pg::Error::Database(error) => error.into(),
            other => Self::Database(other.category().into()),
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn import_book(
    conn: &mut PgConnection,
    bundle: &Bundle,
    map: &Mapping,
    batch: Uuid,
    book: &Book,
    approved: &Approved,
    settings: &Settings,
) -> std::result::Result<Value, ObjectError> {
    let library = approved.target_library;
    if approved.outcome == "conflict" {
        let reason = match approved.reason.as_str() {
            "SOURCE_SCAN_STALE_OR_REQUIRED" => "SOURCE_SCAN_STALE_OR_REQUIRED",
            "SOURCE_OR_TARGET_IDENTITY_CHANGED" => "SOURCE_OR_TARGET_IDENTITY_CHANGED",
            TIMELINE_CONFLICT => TIMELINE_CONFLICT,
            _ => "PREVIEW_CONFLICT",
        };
        return Err(ObjectError::Conflict(reason));
    }
    let media = reading::inspect(book, map, settings)
        .await
        .map_err(ObjectError::Failed)?;
    if approved.media_fingerprint.as_deref() != Some(&hex(&media.source.fingerprint)) {
        return Err(ObjectError::Conflict("SOURCE_DIFFERS_FROM_PREVIEW"));
    }
    let prepared = media
        .prepare(conn, book, settings)
        .await
        .map_err(ObjectError::Failed)?;
    let mut tx = conn.begin().await?;
    listening::lock_accounts(&mut tx, map).await?;
    let prior = state(&mut tx, bundle.source_instance, book.id).await?;
    if let Some(prior) = &prior {
        catalog::lock_item(&mut tx, prior.item_id).await?;
    }
    let prior = state(&mut tx, bundle.source_instance, book.id).await?;
    if library_conflict(&mut tx, bundle.source_instance, book.library_id, library).await?
        || prior.as_ref().is_some_and(|s| !s.compatible(book, library))
    {
        return Err(ObjectError::Conflict("SOURCE_OR_TARGET_IDENTITY_CHANGED"));
    }
    let recorded = if let Some(prior) = &prior {
        recorded_version(
            &mut tx,
            bundle.source_instance,
            prior,
            book,
            &media,
            Some(&prepared.data.tracks),
        )
        .await?
    } else {
        None
    };
    let same_media = prior
        .as_ref()
        .is_some_and(|s| s.same_media(recorded.as_ref()));
    let same_source = same_media
        && prior
            .as_ref()
            .is_some_and(|s| s.same_location(book, &media));
    let scanned = scan_ms(bundle, book).ok_or(ObjectError::Conflict("SOURCE_SCAN_REQUIRED"))?;
    if source_scan_conflict(prior.as_ref(), scanned, same_source) {
        return Err(ObjectError::Conflict("SOURCE_SCAN_STALE_OR_REQUIRED"));
    }
    let source_metadata_changed = if let Some(s) = &prior {
        metadata_changed(&mut tx, s.item_id, book).await?
    } else {
        false
    };
    if prior != approved.prior && (!same_source || source_metadata_changed) {
        let reason =
            if prior
                .as_ref()
                .zip(approved.prior.as_ref())
                .is_some_and(|(current, observed)| {
                    current.metadata_revision != observed.metadata_revision
                        && source_metadata_changed
                })
            {
                "SOURCE_METADATA_CHANGED_SINCE_PREVIEW"
            } else {
                "TARGET_SOURCE_MAPPING_CHANGED_SINCE_PREVIEW"
            };
        return Err(ObjectError::Conflict(reason));
    }
    let item = match &prior {
        Some(s) => s.item_id,
        None => {
            let title = &book.media.metadata.title;
            sqlx::query_scalar(
                "INSERT INTO catalog_items(library_id,title,title_key,search_fields,metadata,availability,snapshot_only)
                 VALUES($1,$2,$3,ARRAY[$3],$4,'available',true) RETURNING item_id")
                .bind(library).bind(title).bind(catalog::normalized(title)).bind(Json(&prepared.data.metadata))
                .fetch_one(&mut *tx).await?
        }
    };
    prepared.register(&mut tx).await?;
    let duration = prepared.data.duration.expect("valid import duration");
    let version = match &recorded {
        Some(row) => row.timeline.media_version_id,
        None if prepared.canonical_chapters => {
            store::ensure_version(&mut tx, item, &prepared.data, duration).await?
        }
        None => return Err(ObjectError::Failed("TARGET_CHAPTER_POSITION_UNRESOLVED")),
    };
    let source_fingerprint = match &recorded {
        Some(old) => &old.fingerprint,
        None => &media.source.fingerprint,
    };
    if prior.is_none() || source_metadata_changed {
        let (_, _, _, overrides) = catalog::lock_item(&mut tx, item).await?;
        let projection =
            catalog::project(&mut tx, prepared.data.metadata.clone(), overrides.0).await?;
        catalog::set_entities(&mut tx, item, &projection.entities, &projection.volumes).await?;
        sqlx::query("UPDATE catalog_items SET title=$2,title_key=$3,search_fields=$4,metadata=$5 WHERE item_id=$1")
            .bind(item).bind(projection.title).bind(projection.key).bind(projection.search).bind(Json(&prepared.data.metadata))
            .execute(&mut *tx).await?;
    }
    if prior.as_ref().is_none_or(|s| s.last_version != version) || source_metadata_changed {
        sqlx::query(
            "UPDATE catalog_items SET cover_id=CASE WHEN version_id=$2 THEN cover_id END,
            version_id=$2,revision=revision+$3 WHERE item_id=$1",
        )
        .bind(item)
        .bind(version)
        .bind(i64::from(prior.is_some()))
        .execute(&mut *tx)
        .await?;
    }
    let (outcome, reason) = match &prior {
        None => ("added", "NEW_SOURCE_ID"),
        Some(_) if !same_media => ("updated", "NEW_SOURCE_MEDIA_REVISION"),
        Some(_) if !same_source => ("updated", "SOURCE_LOCATION_CHANGED"),
        Some(_) if source_metadata_changed => ("updated", "SOURCE_METADATA_CHANGED"),
        Some(_) => ("reused", reuse_reason(recorded.as_ref())),
    };
    if prior.is_none() {
        sqlx::query("INSERT INTO abs_import_libraries VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
            .bind(bundle.source_instance)
            .bind(book.library_id)
            .bind(library)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO abs_import_items
             (source_instance,source_item,source_library,source_media,item_id,first_version,last_version,
              last_folder,last_source_path,last_scan_ms,last_fingerprint,last_track_paths)
             VALUES($1,$2,$3,$4,$5,$6,$6,$7,$8,$9,$10,$11)")
            .bind(bundle.source_instance)
            .bind(book.id)
            .bind(book.library_id)
            .bind(book.media.id)
            .bind(item)
            .bind(version)
            .bind(book.folder_id)
            .bind(&book.rel_path)
            .bind(scanned)
            .bind(source_fingerprint)
            .bind(Json(&media.paths))
            .execute(&mut *tx)
            .await?;
    } else if outcome == "updated" || prior.as_ref().is_some_and(|s| s.last_scan_ms < scanned) {
        sqlx::query("UPDATE abs_import_items SET last_version=$3,last_folder=$4,last_source_path=$5,last_scan_ms=$6,last_fingerprint=$7,
                     last_track_paths=$8,metadata_revision=metadata_revision+$9
                     WHERE source_instance=$1 AND source_item=$2")
            .bind(bundle.source_instance).bind(book.id).bind(version).bind(book.folder_id)
            .bind(&book.rel_path).bind(scanned).bind(source_fingerprint).bind(Json(&media.paths))
            .bind(i64::from(source_metadata_changed)).execute(&mut *tx).await?;
    }
    if recorded.is_none() {
        sqlx::query("INSERT INTO abs_import_versions VALUES($1,$2,$3,$4,$5)")
            .bind(bundle.source_instance)
            .bind(book.id)
            .bind(source_fingerprint)
            .bind(version)
            .bind(Json(&media.source.tracks))
            .execute(&mut *tx)
            .await?;
    }
    if !same_source {
        sqlx::query("INSERT INTO abs_import_locations VALUES($1,$2,$3,$4,$5,$6,$7)")
            .bind(bundle.source_instance)
            .bind(book.id)
            .bind(batch)
            .bind(book.folder_id)
            .bind(&book.rel_path)
            .bind(Json(&media.paths))
            .bind(source_fingerprint)
            .execute(&mut *tx)
            .await?;
    }
    let current = match recorded.as_ref() {
        Some(row) => &row.timeline,
        None => &playback::position_layout(&mut tx, item, version).await?,
    };
    let first = match &prior {
        Some(prior) if prior.first_version != current.media_version_id => {
            &playback::position_layout(&mut tx, item, prior.first_version).await?
        }
        _ => current,
    };
    if !current.complete() {
        return Err(ObjectError::Failed("TARGET_TIMELINE_INCOMPLETE"));
    }
    let source_version_proven = prior
        .as_ref()
        .is_none_or(|s| s.source_version_proven(recorded.as_ref()));
    let listening = listening::inspect(
        &mut tx,
        bundle,
        map,
        book,
        &media,
        listening::Target {
            library,
            item: Some(item),
            new_item: prior.is_none(),
            first: Some(first),
            current: Some(current),
            source_version_proven,
            prior_rounding_version: recorded.as_ref().and_then(|v| v.prior_rounding_version),
        },
        true,
    )
    .await?;
    if !prepared.finish(&mut tx, settings).await? {
        return Err(ObjectError::Failed("TARGET_SNAPSHOT_CHANGED"));
    }
    if !media.current(book, &map.roots[&book.folder_id]) {
        return Err(ObjectError::Failed("MEDIA_CHANGED_BEFORE_COMMIT"));
    }
    receipt(&mut tx, batch, book.id, outcome, reason).await?;
    let issues: Vec<_> = listening
        .iter()
        .filter(|row| matches!(row["outcome"].as_str(), Some("conflict" | "failed")))
        .map(|row| &row["reason"])
        .collect();
    if !issues.is_empty() {
        sqlx::query("UPDATE abs_import_results SET listening_issues=$3 WHERE batch_id=$1 AND source_item=$2")
            .bind(batch).bind(book.id).bind(Json(issues)).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(
        json!({"event":"abs_import_object","batch_id":batch,"source_item":book.id,"target_item":item,
        "target_version":version,"source_fingerprint":hex(source_fingerprint),
        "observed_source_fingerprint":hex(&media.source.fingerprint),
        "outcome":outcome,"reason":reason,
        "retained_v28_chapters":recorded.as_ref().is_some_and(|v| v.legacy_chapters),
        "other_verified_target_version":recorded.as_ref().and_then(|v| v.prior_rounding_version),
        "verified_v28_source_timeline":recorded.as_ref().is_some_and(|v| v.legacy_source),
        "listening":listening}),
    )
}

#[derive(sqlx::FromRow)]
struct RecordedVersion {
    source_version: Vec<u8>,
    version_id: Uuid,
    item_id: Uuid,
    signature: Vec<u8>,
    tracks: Json<Vec<TrackSource>>,
}

async fn receipt(
    conn: &mut PgConnection,
    batch: Uuid,
    item: Uuid,
    outcome: &str,
    reason: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO abs_import_results(batch_id,source_item,outcome,reason) VALUES($1,$2,$3,$4)",
    )
    .bind(batch)
    .bind(item)
    .bind(outcome)
    .bind(reason)
    .execute(conn)
    .await?;
    Ok(())
}

fn db_code(error: &sqlx::Error) -> String {
    error
        .as_database_error()
        .and_then(|error| error.code())
        .map_or_else(|| "DATABASE_IO".into(), |code| format!("DATABASE_{code}"))
}

fn database(error: sqlx::Error) -> anyhow::Error {
    anyhow::anyhow!("{}", db_code(&error))
}

fn platform(error: pg::Error) -> anyhow::Error {
    match error {
        pg::Error::Database(error) => database(error),
        other => anyhow::anyhow!("{}", other.category()),
    }
}
