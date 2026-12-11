use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

use crate::pg::{Error, Pg};

use super::{cover::path_hash, execution::Execution, objects};

#[derive(sqlx::FromRow)]
struct Object {
    kind: String,
    hash: Vec<u8>,
    size: i64,
}

impl Object {
    fn from_file(path: &Path, tracks: bool) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        let (hash, kind, size) = if tracks {
            let (hash, size) = name.split_once('-')?;
            let parsed = size.parse::<i64>().ok()?;
            if parsed.to_string() != size {
                return None;
            }
            (hash, "track", parsed)
        } else {
            let (hash, ext) = name.split_once('.')?;
            if !matches!(ext, "jpg" | "png") {
                return None;
            }
            let size = i64::try_from(path.symlink_metadata().ok()?.len()).ok()?;
            (hash, ext, size)
        };
        if hash.len() != 64
            || size <= 0
            || !hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        let hash = (0..64)
            .step_by(2)
            .map(|i| u8::from_str_radix(&hash[i..i + 2], 16).expect("checked hex"))
            .collect();
        Some(Self {
            kind: kind.into(),
            hash,
            size,
        })
    }

    fn path(&self, dir: &Path) -> PathBuf {
        if self.kind == "track" {
            dir.join(objects::name(&self.hash, self.size))
        } else {
            dir.join(format!("{}.{}", path_hash(&self.hash), self.kind))
        }
    }
}

fn database_io(error: Error) -> io::Error {
    io::Error::other(error.category())
}

pub(super) struct Pin {
    pub referenced: bool,
    pub faulted: bool,
    pub installed: Option<bool>,
    pub recheck_required: bool,
}

pub(super) async fn pin(
    pg: &Pg,
    job: Execution,
    kind: &str,
    hash: &[u8],
    size: i64,
) -> io::Result<Pin> {
    // All callers already hold the same store lock as the reaper. An object
    // referenced by any version is permanently retained by this stage.
    let mut conn = pg.acquire_for_scan().await.map_err(database_io)?;
    let (allowed, referenced, faulted, installed, recheck_required): (bool, bool, bool, Option<bool>, bool) = sqlx::query_as(
        "WITH existing(referenced) AS MATERIALIZED (
            SELECT CASE WHEN $1='track' THEN EXISTS (
                SELECT FROM media_tracks WHERE sha256=$2 AND size_bytes=$3
            ) ELSE EXISTS (
                SELECT FROM media_covers WHERE sha256=$2 AND extension=$1 AND size_bytes=$3
            ) END
         ), owner AS MATERIALIZED (
            SELECT job_id,generation FROM scan_jobs WHERE job_id=$4 AND generation=$5
                AND worker_id=$6 AND state='running' AND lease_until>clock_timestamp()
         ), claim AS (
            INSERT INTO scan_object_claims(kind,sha256,size_bytes,job_id,generation)
            SELECT $1,$2,$3,job_id,generation FROM owner
            WHERE NOT (SELECT referenced FROM existing)
            ON CONFLICT DO NOTHING
         ) SELECT EXISTS (SELECT FROM owner),(SELECT referenced FROM existing),
                  $1='track' AND EXISTS (SELECT FROM version_snapshot_faults WHERE sha256=$2 AND size_bytes=$3),
                  CASE WHEN $1='track' THEN
                    (SELECT snapshot_installed FROM media_contents WHERE sha256=$2 AND size_bytes=$3)
                  ELSE true END,
                  $1='track' AND EXISTS (SELECT FROM media_contents
                    WHERE sha256=$2 AND size_bytes=$3 AND snapshot_recheck_required)",
    )
    .bind(kind)
    .bind(hash)
    .bind(size)
    .bind(job.job_id)
    .bind(job.generation)
    .bind(job.worker_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(Error::from)
    .map_err(database_io)?;
    if allowed {
        Ok(Pin {
            referenced,
            faulted,
            installed,
            recheck_required,
        })
    } else {
        Err(io::ErrorKind::Interrupted.into())
    }
}

/// Called under the store's exclusive lock so installation and unlink cannot race.
pub async fn reap_locked(pg: &Pg, dir: &Path, tracks: bool) -> io::Result<()> {
    let checked = dir.join(".claims-v1");
    if !checked.exists() {
        // Upgrade from v8/v9: those workers have been drained before migration.
        // Include valid pre-journal object names, including unreferenced v9 copies.
        loop {
            let removed = reconcile_legacy(pg, dir, tracks).await?;
            // Directory offsets can shift while unlinking. Require a full
            // pass without deletions before leaving a durable completion mark.
            if removed == 0 {
                break;
            }
        }
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(checked)?
            .sync_all()?;
        File::open(dir)?.sync_all()?;
    }

    // Only attempt cleanup when an owner has settled. Group shared keys and
    // check every owner again before unlinking, including other active scans.
    let mut after: Option<Object> = None;
    loop {
        let mut conn = pg.acquire_for_scan().await.map_err(database_io)?;
        let batch: Vec<Object> = sqlx::query_as(
            "SELECT DISTINCT c.kind,c.sha256 AS hash,c.size_bytes AS size
             FROM (
                SELECT c.kind,c.sha256,c.size_bytes FROM scan_object_claims c
                  JOIN scan_attempts a USING(job_id,generation) WHERE a.ended_at IS NOT NULL
                UNION ALL
                SELECT 'track',sha256,size_bytes FROM abs_import_pending_tracks WHERE NOT active
             ) c
             WHERE c.kind=ANY($1) AND ($2::text IS NULL OR (c.kind,c.sha256,c.size_bytes)>($2,$3,$4))
             ORDER BY c.kind,c.sha256,c.size_bytes LIMIT 256",
        )
        .bind(if tracks {
            &["track"][..]
        } else {
            &["jpg", "png"][..]
        })
        .bind(after.as_ref().map(|o| o.kind.as_str()))
        .bind(after.as_ref().map(|o| o.hash.as_slice()))
        .bind(after.as_ref().map(|o| o.size))
        .fetch_all(&mut *conn)
        .await
        .map_err(Error::from)
        .map_err(database_io)?;
        drop(conn);
        if batch.is_empty() {
            return Ok(());
        }
        reap_batch(pg, dir, &batch).await?;
        after = batch.into_iter().last();
    }
}

async fn reconcile_legacy(pg: &Pg, dir: &Path, tracks: bool) -> io::Result<usize> {
    let mut batch = Vec::with_capacity(256);
    let mut removed = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && let Some(object) = Object::from_file(&entry.path(), tracks)
        {
            batch.push(object);
        }
        if batch.len() == 256 {
            removed += reap_batch(pg, dir, &batch).await?;
            batch.clear();
        }
    }
    Ok(removed + reap_batch(pg, dir, &batch).await?)
}

async fn reap_batch(pg: &Pg, dir: &Path, objects: &[Object]) -> io::Result<usize> {
    if objects.is_empty() {
        return Ok(0);
    }
    let mut conn = pg.acquire_for_scan().await.map_err(database_io)?;
    let kind: Vec<_> = objects.iter().map(|o| o.kind.as_str()).collect();
    let hash: Vec<_> = objects.iter().map(|o| o.hash.as_slice()).collect();
    let size: Vec<_> = objects.iter().map(|o| o.size).collect();
    let decisions: Vec<(bool, bool)> = sqlx::query_as(
        "SELECT CASE WHEN o.kind='track' THEN EXISTS (
            SELECT FROM media_tracks t WHERE t.sha256=o.hash AND t.size_bytes=o.size
         ) ELSE EXISTS (
            SELECT FROM media_covers c WHERE c.sha256=o.hash AND c.extension=o.kind AND c.size_bytes=o.size
         ) END, EXISTS (
            SELECT FROM scan_object_claims c JOIN scan_attempts a USING (job_id,generation)
            WHERE c.kind=o.kind AND c.sha256=o.hash AND c.size_bytes=o.size AND a.ended_at IS NULL
         ) OR EXISTS (
            SELECT FROM abs_import_pending_tracks p
            WHERE o.kind='track' AND p.sha256=o.hash AND p.size_bytes=o.size AND p.active
         ) FROM unnest($1::text[],$2::bytea[],$3::bigint[]) WITH ORDINALITY AS o(kind,hash,size,ord)
         ORDER BY ord",
    )
    .bind(&kind)
    .bind(&hash)
    .bind(&size)
    .fetch_all(&mut *conn)
    .await
    .map_err(Error::from)
    .map_err(database_io)?;
    drop(conn);
    let mut remove = Vec::new();
    let mut finalized = Vec::new();
    for (object, (referenced, active)) in objects.iter().zip(decisions) {
        if !referenced && !active {
            remove.push(object.path(dir));
        }
        if referenced || !active {
            finalized.push(object);
        }
    }
    // Complete the durable unlink before forgetting the claim. An interrupted
    // accounting update is rebuilt under this same lock on the next access.
    let removed = objects::remove_unreferenced(dir, &remove).await?;
    if removed > 0 {
        tracing::info!(event = "scan_objects_reaped", removed);
    }
    if !finalized.is_empty() {
        let mut conn = pg.acquire_for_scan().await.map_err(database_io)?;
        // The database statement can outlive a worker's store lock after a crash.
        // Limit deletion to settled attempts so a new owner keeps its claim.
        sqlx::query(
            "DELETE FROM abs_import_pending_tracks p
             USING unnest($1::bytea[],$2::bigint[]) AS o(hash,size)
             WHERE p.sha256=o.hash AND p.size_bytes=o.size AND NOT p.active",
        )
        .bind(
            finalized
                .iter()
                .filter(|o| o.kind == "track")
                .map(|o| o.hash.as_slice())
                .collect::<Vec<_>>(),
        )
        .bind(
            finalized
                .iter()
                .filter(|o| o.kind == "track")
                .map(|o| o.size)
                .collect::<Vec<_>>(),
        )
        .execute(&mut *conn)
        .await
        .map_err(Error::from)
        .map_err(database_io)?;
        sqlx::query(
            "DELETE FROM scan_object_claims c
             USING unnest($1::text[],$2::bytea[],$3::bigint[]) AS o(kind,hash,size), scan_attempts a
             WHERE c.kind=o.kind AND c.sha256=o.hash AND c.size_bytes=o.size
               AND (a.job_id,a.generation)=(c.job_id,c.generation) AND a.ended_at IS NOT NULL",
        )
        .bind(
            finalized
                .iter()
                .map(|o| o.kind.as_str())
                .collect::<Vec<_>>(),
        )
        .bind(
            finalized
                .iter()
                .map(|o| o.hash.as_slice())
                .collect::<Vec<_>>(),
        )
        .bind(finalized.iter().map(|o| o.size).collect::<Vec<_>>())
        .execute(&mut *conn)
        .await
        .map_err(Error::from)
        .map_err(database_io)?;
    }
    Ok(removed)
}
