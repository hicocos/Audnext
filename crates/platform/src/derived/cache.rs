use std::io;

use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use crate::{
    pg::{Error, Pg},
    scan::{
        execution::{self, Execution},
        process,
    },
};

use super::{Settings, object_path};

const LOCK: i64 = 6_064_872_022;
// Give an authorized edge request time to open its immutable file. Once
// open, Nginx keeps the descriptor until sending finishes on Linux.
const EDGE_HANDOFF_SECONDS: i64 = 30;

pub(crate) async fn lock(conn: &mut PgConnection) -> Result<(), Error> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(LOCK)
        .execute(conn)
        .await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
pub(crate) struct Observation {
    pub(crate) file_id: Uuid,
    pub(crate) job_id: Uuid,
    pub(crate) generation: i64,
    pub(crate) snapshot_id: Option<Uuid>,
}

/// Keep healthy files readable by existing sessions. Stop reusing a completed
/// output only when it still has the generation and pointer checked by the reader.
pub(crate) async fn report_unavailable(pg: &Pg, observed: &Observation) -> Result<(), Error> {
    let mut conn = pg.acquire().await?;
    let mut tx = conn.begin().await?;
    lock(&mut tx).await?;
    let changed = sqlx::query(
        "UPDATE derived_outputs o SET detached=true
         FROM derived_files f,scan_jobs j
         WHERE o.job_id=f.job_id AND j.job_id=o.job_id AND f.file_id=$1 AND j.job_id=$2
           AND j.generation=$3 AND f.generation=$3 AND o.snapshot_id IS NOT DISTINCT FROM $4
           AND j.state='succeeded' AND o.retired_at IS NULL AND NOT o.detached
           AND CASE f.kind WHEN 'manifests' THEN o.snapshot_id=f.file_id
                WHEN 'artifacts' THEN f.file_id=ANY(j.result_artifact_ids)
                ELSE f.superseded_at IS NULL END",
    )
    .bind(observed.file_id)
    .bind(observed.job_id)
    .bind(observed.generation)
    .bind(observed.snapshot_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if changed.rows_affected() != 0 {
        tracing::warn!(event="derived_cache_file_unavailable", job_id=%observed.job_id,
            file_id=%observed.file_id, generation=observed.generation);
    }
    Ok(())
}

fn exceeds(value: i64, limit: i64) -> bool {
    limit > 0 && value > limit
}

#[derive(sqlx::FromRow)]
struct Usage {
    bytes: i64,
    entries: i64,
    staged_bytes: i64,
    staged_files: i64,
}

async fn usage(conn: &mut PgConnection) -> Result<Usage, Error> {
    // Publication uses hard links. Files already published by an in-flight
    // attempt occupy the same blocks and inodes as their staging links.
    Ok(sqlx::query_as(
        "SELECT published_bytes + staged_bytes - overlap.bytes AS bytes,
                published_files + staged_files - overlap.files AS entries,
                staged_bytes - overlap.bytes AS staged_bytes,
                staged_files - overlap.files AS staged_files
         FROM derived_usage CROSS JOIN (
            SELECT coalesce(sum(size_bytes),0)::bigint AS bytes, count(*) AS files
            FROM derived_staging JOIN derived_files USING(job_id,generation)
         ) AS overlap",
    )
    .fetch_one(conn)
    .await?)
}

fn fits(total: u64, available: u64, pending: u64) -> bool {
    // Leave headroom for database writes, small files and filesystem metadata
    // even when this service has no configured quota.
    let margin = (total / 100).min(1024 * 1024 * 1024);
    pending <= available.saturating_sub(margin)
}

pub(crate) fn storage_fits(space: &libc::statvfs, bytes: u64, files: u64) -> bool {
    fits(
        space.f_blocks.saturating_mul(space.f_frsize),
        space.f_bavail.saturating_mul(space.f_frsize),
        bytes,
    ) && (space.f_files == 0 || space.f_favail >= files)
}

async fn storage_available(settings: &Settings, bytes: i64, files: i64) -> Result<bool, Error> {
    let media = settings.media.clone();
    let space = tokio::task::spawn_blocking(move || {
        crate::pg::operations::filesystem_usage(&media.join("derived")).or_else(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                crate::pg::operations::filesystem_usage(&media)
            } else {
                Err(e)
            }
        })
    })
    .await
    .map_err(|_| Error::MediaStore)?
    .map_err(storage_error)?;
    Ok(storage_fits(&space, bytes as u64, files as u64))
}

pub(super) async fn reserve(
    pg: &Pg,
    settings: &Settings,
    job: Execution,
    bytes: i64,
    files: i32,
) -> Result<(), Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    lock(&mut tx).await?;
    execution::guard(&mut tx, job).await?;
    let usage = usage(&mut tx).await?;
    let (used, entries) = (usage.bytes, usage.entries);
    if bytes <= 0
        || files <= 0
        || exceeds(bytes, settings.stage_bytes)
        || exceeds(bytes, settings.cache_bytes)
        || exceeds(i64::from(files), settings.cache_files)
    {
        return Err(Error::Scan("DERIVED_LIMIT"));
    }
    if exceeds(used.saturating_add(bytes), settings.cache_bytes)
        || exceeds(
            entries.saturating_add(i64::from(files)),
            settings.cache_files,
        )
        || !storage_available(
            settings,
            usage.staged_bytes.saturating_add(bytes),
            usage.staged_files.saturating_add(i64::from(files)),
        )
        .await?
    {
        retire(&mut tx, settings.retention, true).await?;
        tx.commit().await?;
        tracing::warn!(event="derived_cache_rejected", job_id=%job.job_id, used, entries, bytes, files);
        return Err(Error::Scan("DERIVED_SPACE"));
    }
    sqlx::query("INSERT INTO derived_staging(job_id,generation,reserved_bytes,reserved_files) VALUES($1,$2,$3,$4)")
        .bind(job.job_id).bind(job.generation).bind(bytes).bind(files).execute(&mut *tx).await?;
    tx.commit().await?;
    let mut tx = conn.begin().await?;
    lock(&mut tx).await?;
    execution::guard(&mut tx, job).await?;
    // The reservation is already durable. A worker that resumes after
    // settlement cannot create a new unowned attempt directory.
    tokio::fs::create_dir_all(settings.staging())
        .await
        .map_err(storage_error)?;
    tokio::fs::create_dir_all(settings.objects())
        .await
        .map_err(storage_error)?;
    tokio::fs::DirBuilder::new()
        .mode(0o700)
        .create(settings.attempt(job.job_id, job.generation))
        .await
        .map_err(storage_error)?;
    tx.commit().await?;
    Ok(())
}

fn storage_error(error: io::Error) -> Error {
    Error::Scan(if error.kind() == io::ErrorKind::StorageFull {
        "DERIVED_SPACE"
    } else {
        "DERIVED_IO"
    })
}

pub(super) async fn confirm_publication(
    conn: &mut PgConnection,
    job: Execution,
    sizes: &[i64],
) -> Result<(), Error> {
    // A rolling HLS window may have published earlier segments. Enforce
    // the total reservation across every publication of this generation.
    let (bytes, files): (i64, i64) = sqlx::query_as(
        "SELECT s.reserved_bytes - coalesce(sum(f.size_bytes),0)::bigint,
                s.reserved_files - count(f.file_id)
         FROM derived_staging s LEFT JOIN derived_files f USING(job_id,generation)
         WHERE s.job_id=$1 AND s.generation=$2
         GROUP BY s.reserved_bytes,s.reserved_files",
    )
    .bind(job.job_id)
    .bind(job.generation)
    .fetch_one(conn)
    .await?;
    if sizes.iter().copied().fold(0i64, i64::saturating_add) > bytes || sizes.len() as i64 > files {
        return Err(Error::Scan("DERIVED_LIMIT"));
    }
    Ok(())
}

pub(super) async fn retire(
    conn: &mut PgConnection,
    retention: i64,
    pressure: bool,
) -> Result<(), Error> {
    let marked = sqlx::query(
        "WITH candidates AS (
           SELECT o.job_id FROM derived_outputs o JOIN scan_jobs j USING(job_id)
           WHERE o.retired_at IS NULL AND j.state IN ('succeeded','failed','cancelled')
             AND ($2 OR o.used_at < clock_timestamp()-$1*interval '1 second')
             AND NOT EXISTS (
               SELECT FROM playback_sessions s JOIN catalog_items i USING(item_id)
               JOIN library_grants g ON g.user_id=s.user_id AND g.library_id=i.library_id AND g.can_read
               JOIN devices d ON d.device_id=s.device_id AND d.revoked_at IS NULL
               WHERE s.target_job_id=o.job_id AND NOT s.closed AND s.active_until>clock_timestamp()
                 AND s.sync_deadline_at>clock_timestamp())
           ORDER BY o.used_at,o.job_id LIMIT 32
         ) UPDATE derived_outputs o SET retired_at=clock_timestamp()
           FROM candidates c WHERE c.job_id=o.job_id",
    ).bind(retention).bind(pressure).execute(conn).await?;
    if marked.rows_affected() > 0 {
        tracing::info!(
            event = "derived_cache_retired",
            outputs = marked.rows_affected()
        );
    }
    Ok(())
}

pub(crate) async fn metrics(pg: &Pg) -> Result<(), Error> {
    let mut conn = pg.acquire().await?;
    let (published_bytes, published_files, staged_bytes, staged_files): (i64, i64, i64, i64) =
        sqlx::query_as(
            "SELECT published_bytes,published_files,staged_bytes,staged_files FROM derived_usage",
        )
        .fetch_one(&mut *conn)
        .await?;
    let jobs: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT kind,state,count(*) FROM scan_jobs
         WHERE kind IN ('on_demand','prebuild','cleanup') AND state IN ('queued','retry_wait','running','cancel_requested')
         GROUP BY kind,state",
    )
    .fetch_all(&mut *conn)
    .await?;
    pg.metrics().derived_queue(
        jobs,
        [
            ("published_bytes", published_bytes),
            ("published_files", published_files),
            ("reserved_bytes", staged_bytes),
            ("reserved_files", staged_files),
        ],
    );
    Ok(())
}

// A missing path is normally a successful removal. On the wrong mount that
// would lose the ledger entry for an object still occupying the original disk.
async fn check_storage(conn: &mut PgConnection, settings: &Settings) -> Result<(), Error> {
    let expected: Option<Uuid> = sqlx::query_scalar("SELECT storage_id FROM scan_limits")
        .fetch_one(conn)
        .await?;
    let id = expected.ok_or(Error::MediaStore)?;
    if !process::volume_matches(&settings.media, id).await {
        return Err(Error::MediaStore);
    }
    Ok(())
}

pub(super) async fn maintain(pg: &Pg, settings: &Settings, evict: bool) -> Result<(), Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let attempts: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT s.job_id,s.generation FROM derived_staging s JOIN scan_attempts a USING(job_id,generation)
         WHERE a.ended_at IS NOT NULL AND a.reaped_at IS NOT NULL LIMIT 32",
    ).fetch_all(&mut *conn).await?;
    drop(conn);
    for (job, generation) in attempts {
        reap_attempt(pg, settings, job, generation).await?;
    }
    if !evict {
        return Ok(());
    }

    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    lock(&mut tx).await?;
    retire(&mut tx, settings.retention, false).await?;
    let old: Vec<Uuid> = sqlx::query_scalar(
        "WITH eligible AS (
           SELECT job_id FROM derived_outputs WHERE snapshot_id IS NOT NULL
             AND retired_at<clock_timestamp()-$1*interval '1 second' LIMIT 32
         ) UPDATE derived_outputs o SET snapshot_id=NULL FROM eligible e WHERE o.job_id=e.job_id
           RETURNING o.job_id",
    )
    .bind(EDGE_HANDOFF_SECONDS)
    .fetch_all(&mut *tx)
    .await?;
    let files: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT f.file_id,f.size_bytes FROM derived_files f JOIN derived_outputs o USING(job_id)
         WHERE f.file_id IS DISTINCT FROM o.snapshot_id
           AND (f.superseded_at<clock_timestamp()-$1*interval '1 second'
             OR o.retired_at<clock_timestamp()-$1*interval '1 second')
         LIMIT 128",
    )
    .bind(EDGE_HANDOFF_SECONDS)
    .fetch_all(&mut *tx)
    .await?;
    let mut identifiers = Vec::with_capacity(files.len());
    let mut reclaimed = 0;
    if !files.is_empty() {
        check_storage(&mut tx, settings).await?;
    }
    for (id, bytes) in files {
        remove(&object_path(&settings.media, id)).await?;
        identifiers.push(id);
        reclaimed += bytes;
    }
    if !identifiers.is_empty() {
        check_storage(&mut tx, settings).await?;
        sqlx::query("DELETE FROM derived_files WHERE file_id=ANY($1)")
            .bind(&identifiers)
            .execute(&mut *tx)
            .await?;
    }
    let Usage { bytes, entries, .. } = usage(&mut tx).await?;
    tx.commit().await?;
    if reclaimed > 0 || !old.is_empty() {
        tracing::info!(
            event = "derived_cache_reclaimed",
            bytes = reclaimed,
            files = identifiers.len()
        );
    }
    tracing::debug!(event = "derived_cache_usage", bytes, entries);
    Ok(())
}

pub(super) async fn reap_attempt(
    pg: &Pg,
    settings: &Settings,
    job: Uuid,
    generation: i64,
) -> Result<(), Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    lock(&mut tx).await?;
    let eligible: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM derived_staging s JOIN scan_attempts a USING(job_id,generation)
         WHERE s.job_id=$1 AND s.generation=$2 AND a.ended_at IS NOT NULL AND a.reaped_at IS NOT NULL)",
    ).bind(job).bind(generation).fetch_one(&mut *tx).await?;
    if !eligible {
        return Ok(());
    }
    check_storage(&mut tx, settings).await?;
    let dir = settings.attempt(job, generation);
    if let Some(mut entries) = match tokio::fs::read_dir(&dir).await {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return Err(Error::MediaStore),
    } {
        let known: Vec<Uuid> = sqlx::query_scalar(
            "SELECT file_id FROM derived_files WHERE job_id=$1 AND generation=$2",
        )
        .bind(job)
        .bind(generation)
        .fetch_all(&mut *tx)
        .await?;
        let known: std::collections::HashSet<_> = known.into_iter().collect();
        while let Some(entry) = entries.next_entry().await.map_err(|_| Error::MediaStore)? {
            if let Some(id) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<Uuid>().ok())
                && !known.contains(&id)
            {
                remove(&object_path(&settings.media, id)).await?;
            }
        }
        tokio::fs::remove_dir_all(&dir)
            .await
            .map_err(|_| Error::MediaStore)?;
    }
    check_storage(&mut tx, settings).await?;
    sqlx::query("DELETE FROM derived_staging WHERE job_id=$1 AND generation=$2")
        .bind(job)
        .bind(generation)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::info!(event="derived_staging_reaped", job_id=%job, generation);
    Ok(())
}

async fn remove(path: &std::path::Path) -> Result<(), Error> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Error::MediaStore),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotas_are_optional_but_volume_headroom_is_real() {
        assert!(!exceeds(100 * 1024 * 1024 * 1024, 0));
        assert!(!exceeds(512, 512));
        assert!(exceeds(513, 512));
        assert!(fits(100_000, 20_000, 19_000));
        assert!(!fits(100_000, 20_000, 19_001));
        assert!(!fits(100_000, 900, 1));
        assert!(!fits(100_000, 0, u64::MAX));
    }
}
