use std::collections::{HashMap, HashSet};

use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use crate::pg::{Error, Pg};

use super::{
    execution::{Execution, guard},
    media_dir, objects,
    store::Track,
};

async fn lock(conn: &mut PgConnection, hash: &[u8], size: i64) -> Result<(), Error> {
    // The two-key advisory namespace is independent of scan job locks.
    // Use 128 shards so large albums cannot exhaust the PG lock table.
    sqlx::query("SELECT pg_advisory_xact_lock(1747083108, hashtext($1) & 127)")
        .bind(objects::name(hash, size))
        .execute(conn)
        .await?;
    Ok(())
}

async fn fence_unverified(conn: &mut PgConnection, hash: &[u8], size: i64) -> Result<(), Error> {
    sqlx::query(
        "UPDATE media_contents SET snapshot_recheck_required=true
         WHERE sha256=$1 AND size_bytes=$2 AND snapshot_installed IS NULL AND NOT snapshot_recheck_required",
    )
    .bind(hash)
    .bind(size)
    .execute(conn)
    .await?;
    Ok(())
}

pub(crate) async fn report_unavailable(
    pg: &Pg,
    version: Uuid,
    hash: &[u8],
    size: i64,
    request: Option<Uuid>,
    code: &'static str,
) {
    if let Err(error) = record(pg, version, hash, size, request, code).await {
        tracing::warn!(event="track_snapshot_fault_write_failed", cause=error.category(), version_id=%version);
    }
}

async fn record(
    pg: &Pg,
    version: Uuid,
    hash: &[u8],
    size: i64,
    request: Option<Uuid>,
    code: &'static str,
) -> Result<(), Error> {
    let mut conn = pg.acquire().await?;
    let mut tx = conn.begin().await?;
    lock(&mut tx, hash, size).await?;
    // The original observation may predate a concurrent successful repair.
    if !objects::available(&objects::path(&media_dir(), hash, size), size).await {
        sqlx::query(
            "INSERT INTO version_snapshot_faults(version_id,sha256,size_bytes,request_id,error_code,evidence)
             SELECT $1,$2,$3,$4,$5,'verified_installation' WHERE EXISTS (
               SELECT FROM media_tracks t JOIN media_contents c USING(sha256,size_bytes)
               WHERE t.version_id=$1 AND t.sha256=$2 AND t.size_bytes=$3
                 AND c.snapshot_installed IS TRUE)
             ON CONFLICT DO NOTHING",
        )
        .bind(version)
        .bind(hash)
        .bind(size)
        .bind(request)
        .bind(code)
        .execute(&mut *tx)
        .await?;
        fence_unverified(&mut tx, hash, size).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub(super) enum Observation {
    InvalidSnapshot,
    VerifiedInstallation,
    UnverifiedHistory,
}

pub(super) async fn record_worker_observation(
    pg: &Pg,
    job: Execution,
    hash: &[u8],
    size: i64,
    observation: Observation,
) -> Result<(), Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    guard(&mut tx, job).await?;
    lock(&mut tx, hash, size).await?;
    let evidence = match observation {
        Observation::InvalidSnapshot => Some("invalid_snapshot"),
        Observation::VerifiedInstallation => Some("verified_installation"),
        Observation::UnverifiedHistory => None,
    };
    if let Some(evidence) = evidence {
        sqlx::query(
            "INSERT INTO version_snapshot_faults(version_id,sha256,size_bytes,error_code,evidence)
             SELECT t.version_id,$1,$2,'MEDIA_GONE',$4 FROM media_tracks t JOIN scan_jobs j ON j.job_id=$3
             WHERE t.sha256=$1 AND t.size_bytes=$2
               AND NOT EXISTS (SELECT FROM version_snapshot_faults f WHERE f.sha256=$1 AND f.size_bytes=$2)
             ORDER BY (t.version_id=j.target_version_id) DESC NULLS LAST,t.version_id LIMIT 1
             ON CONFLICT DO NOTHING",
        )
        .bind(hash)
        .bind(size)
        .bind(job.job_id)
        .bind(evidence)
        .execute(&mut *tx)
        .await?;
    } else {
        fence_unverified(&mut tx, hash, size).await?;
    }
    guard(&mut tx, job).await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn finish_verification(
    conn: &mut PgConnection,
    tracks: &[Track],
) -> Result<(), Error> {
    if tracks.is_empty() {
        return Ok(());
    }
    // Include unreported objects: a failure insert can be in flight while
    // the scanner installs the replacement. Lock in key order for albums
    // that share objects, then read the committed faults in a new statement.
    let names: Vec<_> = tracks
        .iter()
        .map(|track| objects::name(&track.sha, track.size))
        .collect();
    sqlx::query(
        "SELECT pg_advisory_xact_lock(1747083108, lock_id)
         FROM (SELECT DISTINCT hashtext(name) & 127 AS lock_id FROM unnest($1::text[]) name) keys
         ORDER BY lock_id",
    )
    .bind(names)
    .execute(&mut *conn)
    .await?;
    let hashes: Vec<_> = tracks.iter().map(|track| track.sha.as_slice()).collect();
    let sizes: Vec<_> = tracks.iter().map(|track| track.size).collect();
    let faults: Vec<(Vec<u8>, i64)> = sqlx::query_as(
        "SELECT DISTINCT f.sha256,f.size_bytes FROM version_snapshot_faults f
         JOIN unnest($1::bytea[],$2::bigint[]) AS t(sha256,size_bytes) USING(sha256,size_bytes)",
    )
    .bind(hashes)
    .bind(sizes)
    .fetch_all(&mut *conn)
    .await?;
    let mut verified = HashMap::new();
    let mut write_failed = HashSet::new();
    for track in tracks {
        let key = (track.sha.as_slice(), track.size);
        match &track.snapshot {
            objects::Verification::Verified(stamp) => {
                verified.insert(key, stamp);
            }
            objects::Verification::WriteFailed => {
                write_failed.insert(key);
            }
            objects::Verification::Unchecked => {}
        }
    }

    let mut check = Vec::new();
    for (hash, size) in &faults {
        let key = (hash.as_slice(), *size);
        let Some(stamp) = verified.get(&key) else {
            // Preserve a confirmed fault and the worker's original storage
            // error. An otherwise successful observation needs a new attempt.
            if write_failed.contains(&key) {
                continue;
            }
            return Err(Error::Scan("TRACK_STORE_CHANGED"));
        };
        sqlx::query("DELETE FROM version_snapshot_faults WHERE sha256=$1 AND size_bytes=$2")
            .bind(hash)
            .bind(size)
            .execute(&mut *conn)
            .await?;
        sqlx::query(
            "UPDATE media_contents SET snapshot_cache_key=gen_random_uuid()
             WHERE sha256=$1 AND size_bytes=$2",
        )
        .bind(hash)
        .bind(size)
        .execute(&mut *conn)
        .await?;
        check.push((hash.as_slice(), *size, *stamp));
    }

    let installed = if verified.is_empty() {
        Vec::new()
    } else {
        let (hashes, sizes): (Vec<_>, Vec<_>) = verified.keys().copied().unzip();
        sqlx::query_as::<_, (Vec<u8>, i64)>(
            "UPDATE media_contents c SET snapshot_installed=true, snapshot_recheck_required=false,
                snapshot_cache_key=CASE WHEN c.snapshot_recheck_required THEN gen_random_uuid() ELSE c.snapshot_cache_key END
             FROM unnest($1::bytea[],$2::bigint[]) AS t(sha256,size_bytes)
             WHERE c.sha256=t.sha256 AND c.size_bytes=t.size_bytes AND c.snapshot_installed IS DISTINCT FROM true
             RETURNING c.sha256,c.size_bytes",
        )
        .bind(hashes)
        .bind(sizes)
        .fetch_all(&mut *conn)
        .await?
    };
    check.extend(installed.iter().map(|(hash, size)| {
        let key = (hash.as_slice(), *size);
        (key.0, key.1, verified[&key])
    }));

    // Both first installations and repairs remain private until the files
    // still match the observations after any database lock wait.
    let dir = media_dir();
    if check
        .into_iter()
        .any(|(hash, size, stamp)| !objects::matches_stamp(&objects::path(&dir, hash, size), stamp))
    {
        return Err(Error::Scan("TRACK_STORE_CHANGED"));
    }
    Ok(())
}
