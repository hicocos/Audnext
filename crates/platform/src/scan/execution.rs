use std::{path::Path, time::Duration};

use serde_json::Value;
use sqlx::{Connection, PgConnection, types::Json};
use uuid::Uuid;

use crate::{
    http::Runtime,
    pg::{Error, Pg, jobs},
};

use super::{automation, process, store::Counts};

#[derive(Clone, Copy, sqlx::FromRow)]
pub struct Execution {
    pub job_id: Uuid,
    pub library_id: Uuid,
    pub generation: i64,
    pub worker_id: Uuid,
    pub slot: i16,
    pub storage_id: Uuid,
}

impl Execution {
    pub(crate) async fn check_volume(self, media: &Path) -> Result<(), Error> {
        if process::volume_matches(media, self.storage_id).await {
            Ok(())
        } else {
            Err(Error::MediaStore)
        }
    }
}

#[derive(sqlx::FromRow)]
pub struct Claim {
    pub kind: String,
    #[sqlx(flatten)]
    pub execution: Execution,
    pub wait_seconds: f64,
}

#[derive(sqlx::FromRow)]
struct AttemptState {
    state: String,
    generation: i64,
    worker_id: Option<Uuid>,
    slot: Option<i16>,
    max_attempts: i16,
    live: bool,
    storage_id: Option<Uuid>,
}

#[derive(Clone, Copy)]
pub struct Policy {
    pub lease: Duration,
    pub retry_base: Duration,
}

#[derive(Clone, Copy)]
pub enum Lane {
    Scan,
    Realtime(i16),
    Batch(i16),
}

impl Lane {
    fn bounds(self) -> (i16, i16) {
        match self {
            Self::Scan => (1, 32),
            Self::Realtime(count) => (33, 32 + count),
            Self::Batch(count) => (65, 64 + count),
        }
    }

    fn kinds(self) -> &'static [&'static str] {
        match self {
            Self::Scan => &["scan", "catalog_batch"],
            Self::Realtime(_) => &["on_demand"],
            Self::Batch(_) => &["prebuild", "cleanup"],
        }
    }
}

impl Policy {
    fn retry_ms(self, generation: i64) -> i64 {
        (self.retry_base.as_millis() as i64 * (1 << generation.saturating_sub(1).min(9)))
            .min(60_000)
    }
}

pub async fn bind_storage(pg: &Pg, id: Uuid) -> Result<(), Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let bound: Option<Uuid> = sqlx::query_scalar("SELECT storage_id FROM scan_limits")
        .fetch_one(&mut *conn)
        .await?;
    if let Some(bound) = bound {
        return if bound == id {
            Ok(())
        } else {
            Err(Error::MediaStore)
        };
    }
    // A concurrent first bind can win the UPDATE. Read its committed value.
    sqlx::query("UPDATE scan_limits SET storage_id=$1 WHERE storage_id IS NULL")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    let matches: bool = sqlx::query_scalar("SELECT storage_id=$1 FROM scan_limits")
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
    if matches {
        Ok(())
    } else {
        Err(Error::MediaStore)
    }
}

pub async fn claim(
    runtime: &Runtime,
    worker: Uuid,
    policy: Policy,
) -> Result<Option<Claim>, Error> {
    claim_lane(runtime, worker, policy, Lane::Scan).await
}

pub async fn claim_lane(
    runtime: &Runtime,
    worker: Uuid,
    policy: Policy,
    lane: Lane,
) -> Result<Option<Claim>, Error> {
    let (first, last) = lane.bounds();
    let mut conn = runtime.pg().acquire_for_scan().await?;
    // Idle lanes poll frequently. Avoid planning, locking and committing a
    // write transaction for an empty queue. This is only a hint: the locked
    // claim below still rechecks eligibility, capacity and shutdown.
    let pending: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM scan_jobs
         WHERE state IN ('queued','retry_wait') AND kind=ANY($1)
           AND available_at<=statement_timestamp() AND generation<max_attempts
           AND (kind='on_demand' OR NOT (SELECT paused FROM operations_queue)))",
    )
    .bind(lane.kinds())
    .fetch_one(&mut *conn)
    .await?;
    if !pending || runtime.is_draining() {
        return Ok(None);
    }
    let mut tx = conn.begin().await?;
    jobs::lane_lock(&mut tx, !matches!(lane, Lane::Scan)).await?;

    if runtime.is_draining() {
        tx.rollback().await?;
        return Ok(None);
    }

    let execution: Option<Claim> = sqlx::query_as(
        "WITH free AS (
            SELECT min(n)::smallint AS slot FROM scan_limits l
            CROSS JOIN LATERAL generate_series($3::int,CASE WHEN $3=1 THEN l.active_slots ELSE $4::int END) n
            WHERE l.storage_id IS NOT NULL AND NOT EXISTS (SELECT FROM scan_jobs j WHERE j.slot=n)
         ), candidate AS (
            SELECT q.job_id,free.slot FROM scan_jobs q CROSS JOIN free
            WHERE q.state IN ('queued','retry_wait') AND q.available_at<=clock_timestamp()
              AND q.kind=ANY($5) AND q.generation<q.max_attempts AND free.slot IS NOT NULL
              AND (q.kind='on_demand' OR NOT (SELECT paused FROM operations_queue))
              AND (q.kind<>'scan' OR NOT EXISTS (SELECT FROM scan_jobs a
                   WHERE a.kind='scan' AND a.library_id=q.library_id AND a.slot IS NOT NULL))
            ORDER BY (CASE WHEN q.kind='on_demand' THEN EXISTS (
                SELECT FROM playback_sessions s JOIN library_grants g
                    ON g.library_id=q.library_id AND g.user_id=s.user_id AND g.can_read
                JOIN devices d ON d.device_id=s.device_id AND d.revoked_at IS NULL
                WHERE s.target_job_id=q.job_id AND NOT s.closed
                  AND s.active_until>statement_timestamp() AND s.sync_deadline_at>statement_timestamp()
            ) ELSE false END) DESC,
              q.priority DESC,q.available_at,q.job_id LIMIT 1 FOR UPDATE OF q SKIP LOCKED
         ), moved AS (
            UPDATE scan_jobs j SET state='running',started_at=clock_timestamp(),ended_at=NULL,
              generation=generation+1,worker_id=$1,slot=c.slot,
              lease_until=clock_timestamp()+$2*interval '1 millisecond',heartbeat_at=clock_timestamp(),
              total=NULL,processed=0,enumerated=0,cache_hits=0,probe_calls=0,catalog_writes=0,coverage='{}'
            FROM candidate c WHERE j.job_id=c.job_id RETURNING j.*
         ), recorded AS (
            INSERT INTO scan_attempts(job_id,generation,worker_id,slot,ready_at,started_at,heartbeat_at,lease_until)
              SELECT job_id,generation,worker_id,slot,available_at,started_at,heartbeat_at,lease_until FROM moved
         )
         SELECT job_id,kind,coalesce(library_id,'00000000-0000-0000-0000-000000000000'::uuid) AS library_id,generation,worker_id,slot,
                (SELECT storage_id FROM scan_limits) AS storage_id,
                extract(epoch FROM started_at-available_at)::float8 AS wait_seconds FROM moved",
    )
    .bind(worker)
    .bind(policy.lease.as_millis() as i64)
    .bind(first as i32)
    .bind(last as i32)
    .bind(lane.kinds())
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(claim) = &execution {
        claim.execution.check_volume(&super::media_dir()).await?;
    }
    // Authorize COMMIT only after the waits above. Once dispatched, finish
    // observing the commit and hand off a committed attempt on drain.
    if runtime.is_draining() {
        tx.rollback().await?;
        return Ok(None);
    }
    tx.commit().await?;
    Ok(execution)
}

async fn lock(conn: &mut PgConnection, execution: Execution) -> Result<AttemptState, Error> {
    let row: AttemptState = sqlx::query_as(
        "WITH locked AS MATERIALIZED (
            SELECT state,generation,worker_id,slot,max_attempts,lease_until
            FROM scan_jobs WHERE job_id=$1 FOR UPDATE
         ) SELECT state,generation,worker_id,slot,max_attempts,(SELECT storage_id FROM scan_limits) AS storage_id,
             coalesce(lease_until>clock_timestamp(),false) AS live FROM locked",
    )
    .bind(execution.job_id)
    .fetch_one(&mut *conn)
    .await?;
    if row.storage_id != Some(execution.storage_id) {
        return Err(Error::MediaStore);
    }
    if row.generation != execution.generation
        || row.worker_id != Some(execution.worker_id)
        || row.slot != Some(execution.slot)
    {
        return Err(Error::Conflict);
    }
    Ok(row)
}

pub async fn guard(conn: &mut PgConnection, execution: Execution) -> Result<(), Error> {
    let row = lock(conn, execution).await?;
    if row.state == "running" && row.live {
        return Ok(());
    }
    Err(Error::Conflict)
}

pub async fn check(pg: &Pg, execution: Execution) -> Result<bool, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM scan_jobs WHERE job_id=$1 AND generation=$2 AND worker_id=$3
            AND state='running' AND lease_until>clock_timestamp()
            AND (SELECT storage_id FROM scan_limits)=$4)",
    )
    .bind(execution.job_id)
    .bind(execution.generation)
    .bind(execution.worker_id)
    .bind(execution.storage_id)
    .fetch_one(&mut *conn)
    .await?)
}

pub async fn renew(pg: &Pg, execution: Execution, policy: Policy) -> Result<(), Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    guard(&mut tx, execution).await?;
    let renewed = sqlx::query(
        "WITH renewed AS (
            UPDATE scan_jobs SET lease_until=clock_timestamp()+$3*interval '1 millisecond',
                heartbeat_at=clock_timestamp() WHERE job_id=$1 AND lease_until>clock_timestamp()
            RETURNING lease_until,heartbeat_at
         ) UPDATE scan_attempts a SET lease_until=r.lease_until,heartbeat_at=r.heartbeat_at
           FROM renewed r WHERE a.job_id=$1 AND a.generation=$2",
    )
    .bind(execution.job_id)
    .bind(execution.generation)
    .bind(policy.lease.as_millis() as i64)
    .execute(&mut *tx)
    .await?;
    if renewed.rows_affected() != 1 {
        return Err(Error::Conflict);
    }
    tx.commit().await?;
    Ok(())
}

pub async fn recover(pg: &Pg, media_dir: &Path, policy: Policy) -> Result<u64, Error> {
    recover_lane(pg, media_dir, policy, Lane::Scan).await
}

pub async fn recover_lane(
    pg: &Pg,
    media_dir: &Path,
    policy: Policy,
    lane: Lane,
) -> Result<u64, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let mut recovered = 0;
    // Visit every finite slot independently. OS locks are always nonblocking.
    let expired: Vec<Execution> = sqlx::query_as(
        "SELECT job_id,coalesce(library_id,'00000000-0000-0000-0000-000000000000'::uuid) AS library_id,
            generation,slot,worker_id,(SELECT storage_id FROM scan_limits) AS storage_id FROM scan_jobs
         WHERE kind=ANY($1) AND slot IS NOT NULL AND lease_until<=clock_timestamp() ORDER BY lease_until,job_id",
    )
    .bind(lane.kinds())
    .fetch_all(&mut *conn)
    .await?;
    for execution in expired {
        execution.check_volume(media_dir).await?;
        let Some(_slot) =
            process::try_job_slots(media_dir, execution.slot).map_err(|_| Error::MediaStore)?
        else {
            continue;
        };
        let mut tx = conn.begin().await?;
        jobs::lane_lock(&mut tx, execution.slot > 32).await?;
        let row = match lock(&mut tx, execution).await {
            Ok(row) => row,
            Err(Error::Conflict) => continue,
            Err(error) => return Err(error),
        };
        if !row.live {
            settle(&mut tx, execution, row, policy, Completion::Expired).await?;
            tx.commit().await?;
            tracing::info!(event="scan_lease_recovered", job_id=%execution.job_id, generation=execution.generation);
            recovered += 1;
        }
    }
    Ok(recovered)
}

pub async fn finish(
    pg: &Pg,
    media_dir: &Path,
    execution: Execution,
    policy: Policy,
    error: Option<&str>,
    counts: &Counts,
) -> Result<String, Error> {
    execution.check_volume(media_dir).await?;
    let Some(_slot) =
        process::try_job_slots(media_dir, execution.slot).map_err(|_| Error::MediaStore)?
    else {
        return Err(Error::Conflict);
    };
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    jobs::lane_lock(&mut tx, execution.slot > 32).await?;
    let outcome = finish_in(&mut tx, execution, policy, error, counts).await?;
    tx.commit().await?;
    Ok(outcome)
}

// The caller of this variant holds the slot lock and the queue lock.
pub async fn finish_in(
    conn: &mut PgConnection,
    execution: Execution,
    policy: Policy,
    error: Option<&str>,
    counts: &Counts,
) -> Result<String, Error> {
    let row = lock(conn, execution).await?;
    if !row.live {
        return Err(Error::Conflict);
    }
    settle(
        conn,
        execution,
        row,
        policy,
        Completion::Finished { error, counts },
    )
    .await
}

enum Completion<'a> {
    Expired,
    Finished {
        error: Option<&'a str>,
        counts: &'a Counts,
    },
}

async fn settle(
    conn: &mut PgConnection,
    execution: Execution,
    row: AttemptState,
    policy: Policy,
    completion: Completion<'_>,
) -> Result<String, Error> {
    let cancelled = row.state == "cancel_requested";
    let (outcome, error, counts) = match completion {
        Completion::Expired if cancelled => ("cancelled", None, None),
        Completion::Expired => ("expired", Some("SCAN_LEASE_EXPIRED"), None),
        Completion::Finished { counts, .. } if cancelled => ("cancelled", None, Some(counts)),
        Completion::Finished { error, counts } => (
            if matches!(error, Some(automation::CHANGED | automation::RECONCILE)) {
                "deferred"
            } else if error.is_some() {
                "failed"
            } else {
                "succeeded"
            },
            error,
            Some(counts),
        ),
    };
    let mut reason = match completion {
        Completion::Expired => "lease_expired",
        Completion::Finished { .. } if cancelled => "cancel_requested",
        Completion::Finished { .. } => "worker_settled",
    };
    let retryable = matches!(
        error,
        Some(
            "SCAN_LEASE_EXPIRED"
                | "SCAN_LEASE_UNCONFIRMED"
                | "WORKER_DRAINED"
                | "SCAN_DATABASE_ERROR"
                | "SCAN_POOL_TIMEOUT"
                | "SCAN_LOCK_TIMEOUT"
                | "SCAN_STATEMENT_TIMEOUT"
                | "FFPROBE_UNAVAILABLE"
                | "PROBE_TIMEOUT"
                | "TRACK_SPACE_EXHAUSTED"
                | "TRACK_STORE_IO"
                | "TRACK_WRITE_ENOSPC"
                | "COVER_SPACE_EXHAUSTED"
                | "COVER_STORE_IO"
                | "COVER_WRITE_ENOSPC"
                | "ROOT_OFFLINE"
                | "DERIVED_SPACE"
                | "DERIVED_IO"
                | "DERIVED_DATABASE"
                | "FFMPEG_TIMEOUT"
        )
    );
    let published = execution.slot > 32 && sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM derived_outputs WHERE job_id=$1 AND snapshot_id IS NOT NULL)",
    ).bind(execution.job_id).fetch_one(&mut *conn).await?;
    let next = if retryable && !published && execution.generation < i64::from(row.max_attempts) {
        let room: bool = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM scan_jobs WHERE state='retry_wait' AND (kind IN ('scan','catalog_batch'))=$1) < delayed_retries
             FROM scan_limits",
        )
        .bind(execution.slot <= 32)
        .fetch_one(&mut *conn)
        .await?;
        if room {
            "retry_wait"
        } else {
            reason = "retry_capacity";
            "failed"
        }
    } else if retryable {
        reason = if published {
            "published_prefix"
        } else {
            "attempt_limit"
        };
        "failed"
    } else {
        outcome
    };
    let postponed = counts.map_or(&[][..], |c| c.postponed.as_slice());
    let counts = counts
        .map(serde_json::to_value)
        .transpose()
        .map_err(|_| Error::Schema)?;
    sqlx::query(
        "UPDATE scan_attempts a SET ended_at=clock_timestamp(),outcome=$3,error_code=$4,
            recovery_reason=$5,reaped_at=clock_timestamp(),reap_evidence='slot_released',
            counts=coalesce($6,coalesce(a.counts,'{}'::jsonb) || jsonb_build_object('enumerated',j.enumerated,'processed',j.processed,
                'cache_hits',j.cache_hits,'probe_calls',j.probe_calls,'catalog_writes',j.catalog_writes))
         FROM scan_jobs j WHERE a.job_id=$1 AND a.generation=$2 AND j.job_id=a.job_id",
    )
    .bind(execution.job_id)
    .bind(execution.generation)
    .bind(outcome)
    .bind(error)
    .bind(reason)
    .bind(counts.as_ref().map(Json))
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE scan_runs SET state='interrupted' WHERE job_id=$1 AND execution_generation=$2 AND state='enumerating'")
        .bind(execution.job_id).bind(execution.generation).execute(&mut *conn).await?;
    let state: String = sqlx::query_scalar(
        "UPDATE scan_jobs SET state=$2,error_code=$3,worker_id=NULL,slot=NULL,lease_until=NULL,heartbeat_at=NULL,
            available_at=CASE WHEN $2='retry_wait' THEN clock_timestamp()+$4*interval '1 millisecond' ELSE available_at END,
            ended_at=CASE WHEN $2<>'retry_wait' THEN clock_timestamp() END,
            enumerated=coalesce(($5::jsonb->>'enumerated')::bigint,enumerated),
            processed=coalesce(($5->>'processed')::bigint,processed),
            cache_hits=coalesce(($5->>'cache_hits')::bigint,cache_hits),
            probe_calls=coalesce(($5->>'probe_calls')::bigint,probe_calls),
            catalog_writes=coalesce(($5->>'catalog_writes')::bigint,catalog_writes),
            quiet=automatic AND $2='succeeded' AND $3 IS NULL AND generation=1
                  AND coalesce(($5->>'catalog_writes')::bigint,catalog_writes)=0 AND coverage<>'{}'::jsonb
                  AND coalesce(($5#>>'{books,invalid}')::bigint,0)=0
                  AND coalesce(($5#>>'{books,pending}')::bigint,0)=0
                  AND NOT EXISTS (SELECT FROM scan_run_files f WHERE f.job_id=$1)
                  AND NOT EXISTS (SELECT FROM scan_runs r WHERE r.job_id=$1
                      AND (r.state<>'complete' OR r.file_diagnostics<>'{}'::jsonb)),
            result=CASE WHEN $2='succeeded' THEN jsonb_build_object(
               'coverage',coverage,'processed',coalesce(($5->>'processed')::bigint,processed)) END
         WHERE job_id=$1 AND ($6 OR lease_until>clock_timestamp()) RETURNING state",
    )
    .bind(execution.job_id)
    .bind(next)
    .bind(error)
    .bind(policy.retry_ms(execution.generation))
    .bind(counts.as_ref().map(Json::<&Value>))
    .bind(matches!(completion, Completion::Expired))
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::Conflict)?;
    if state == "deferred" {
        automation::defer(
            conn,
            execution,
            error == Some(automation::RECONCILE),
            postponed,
        )
        .await?;
    } else if state == "succeeded" && execution.slot <= 32 {
        automation::resolved(conn, execution).await?;
    }
    tracing::info!(event="scan_attempt_settled", job_id=%execution.job_id, generation=execution.generation,
        outcome, state, error_code=error, reason);
    Ok(state)
}

pub async fn report_queue(pg: &Pg) -> Result<(), Error> {
    let mut conn = pg.acquire().await?;
    let (queued, retry, active, age, slots, delayed): (i64, i64, i64, f64, i16, i32) = sqlx::query_as(
        "SELECT count(*) FILTER(WHERE state='queued'),count(*) FILTER(WHERE state='retry_wait'),
                count(*) FILTER(WHERE slot IS NOT NULL),
                coalesce(extract(epoch FROM clock_timestamp()-min(submitted_at) FILTER
                    (WHERE state IN('queued','retry_wait'))),0)::float8,
                (SELECT active_slots FROM scan_limits),(SELECT delayed_retries FROM scan_limits)
         FROM scan_jobs WHERE kind='scan' AND state IN ('queued','retry_wait','running','cancel_requested')",
    ).fetch_one(&mut *conn).await?;
    let (changes,runs,entries):(i64,i64,i64)=sqlx::query_as(
        "SELECT (SELECT count(*) FROM scan_changes c JOIN library_roots r USING(root_id)
                  WHERE r.detached_at IS NULL),pending_runs,pending_entries::bigint FROM scan_cleanup_status")
        .fetch_one(&mut *conn).await?;
    for (unit, count) in [
        ("paths", changes),
        ("inventories", runs),
        ("entries", entries),
    ] {
        pg.metrics()
            .scan_backlog
            .with_label_values(&[unit])
            .set(count);
    }
    pg.metrics().scan_queue(
        queued,
        retry,
        active,
        age,
        i64::from(slots),
        i64::from(delayed),
    );
    Ok(())
}
