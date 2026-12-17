use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::Error;

pub const MAX_QUEUE_DEFAULT: u32 = 64;
pub(crate) const HISTORY: &str = include_str!("../../queries/job_history.sql");
const LOCK: i64 = 6_064_872_021;
const DERIVED_LOCK: i64 = 6_064_872_023;

#[derive(sqlx::FromRow)]
pub struct Job {
    pub job_id: Uuid,
    pub library_id: Option<Uuid>,
    pub state: String,
    pub mode: String,
    pub priority: i16,
    max_attempts: i16,
    pub kind: String,
    version_id: Option<Uuid>,
    pub target_item_id: Option<Uuid>,
    pub target_root_id: Option<Uuid>,
    automatic: bool,
    quiet: bool,
    reconciled_by: Option<Uuid>,
    #[sqlx(default)]
    local_count: Option<i32>,
    started_at: Option<DateTime<Utc>>,
    ended_at: Option<DateTime<Utc>>,
    enumerated: i64,
    cache_hits: i64,
    probe_calls: i64,
    catalog_writes: i64,
    result_artifact_ids: Vec<Uuid>,
    processed: i64,
    total: Option<i64>,
    pub generation: i64,
    available_at: DateTime<Utc>,
    pub submitted_at: DateTime<Utc>,
    lease_until: Option<DateTime<Utc>>,
    error_code: Option<String>,
    retry_of_job_id: Option<Uuid>,
    #[sqlx(default)]
    retry_job_id: Option<Uuid>,
    #[sqlx(default)]
    retry_state: Option<String>,
    #[sqlx(default)]
    walked_entries: Option<i64>,
    #[sqlx(default)]
    books: Option<Value>,
}

impl Job {
    // Listing, reusing and returning jobs must not transfer the generation
    // specification, scan diagnostics or coverage JSON for every row.
    pub(crate) const COLUMNS: &'static str = "
        j.job_id,j.library_id,j.state,j.mode,j.priority,j.max_attempts,j.kind,j.version_id,
        j.target_item_id,j.target_root_id,j.automatic,j.quiet,j.started_at,j.ended_at,
        j.enumerated,j.cache_hits,j.probe_calls,j.catalog_writes,j.result_artifact_ids,
        j.processed,j.total,j.generation,j.available_at,j.submitted_at,j.lease_until,
        j.error_code,j.retry_of_job_id,j.reconciled_by,cardinality(j.local_paths) AS local_count";

    // Fetch progress and retry status in the same snapshot as the job counters.
    // Mutations can still use RETURNING *.
    pub(crate) const READ_FIELDS: &'static str = ",
        j.retry_job_id,j.retry_state,
        CASE WHEN j.kind='scan' AND j.generation>0 THEN
           (SELECT coalesce(sum(r.walked_entries),0)::bigint FROM scan_runs r
            WHERE r.job_id=j.job_id AND r.execution_generation=j.generation)
        END AS walked_entries,
        CASE WHEN j.kind='scan' AND j.generation>0 THEN
           (SELECT a.counts->'books' FROM scan_attempts a
            WHERE a.job_id=j.job_id AND a.generation=j.generation)
        END AS books";

    pub fn value(&self) -> Value {
        let mut result = json!({
            "job_id": self.job_id, "type": self.kind, "state": self.state,
            "priority": self.priority, "max_attempts": self.max_attempts,
            "progress": {"processed": self.processed, "total": self.total,
                "unit": if self.kind == "catalog_batch" { "items" } else if self.version_id.is_some() { "milliseconds" } else { "files" }},
            "target_id": self.target_item_id, "library_id":self.library_id, "submitted_at":self.submitted_at,
            "started_at":self.started_at, "ended_at":self.ended_at,
            "scan_counts": {"enumerated":self.enumerated,"cache_hits":self.cache_hits,"probe_calls":self.probe_calls,"catalog_writes":self.catalog_writes}, "media_version_id": self.version_id, "retry_of_job_id": self.retry_of_job_id,
            "attempt_count": self.generation, "generation": self.generation,
            "available_at": self.available_at, "lease_until": self.lease_until,
            "newest_error_code": self.error_code, "result_artifact_ids": self.result_artifact_ids
        });
        if let Some(walked) = self.walked_entries {
            result["scan_counts"]["walked_entries"] = json!(walked);
        }
        if let Some(books) = &self.books {
            result["scan_counts"]["books"] = books.clone();
        }
        if let Some(id) = self.retry_job_id {
            result["retry"] = json!({"job_id": id, "state": self.retry_state});
        }
        if self.automatic {
            result["automatic"] = json!(true);
            result["unchanged"] = json!(self.quiet);
        }
        if let Some(id) = self.reconciled_by {
            result["reconciled_by"] = json!(id);
        }
        if let Some(n) = self.local_count {
            result["local_count"] = json!(n);
        }
        if let Some(id) = self.target_root_id {
            result["root_id"] = json!(id);
        }
        result
    }
}

pub enum ScanTarget {
    Library(Option<Uuid>),
    Item(Uuid),
}

pub async fn queue_lock(conn: &mut PgConnection) -> Result<(), Error> {
    lane_lock(conn, false).await
}

pub async fn lane_lock(conn: &mut PgConnection, derived: bool) -> Result<(), Error> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(if derived { DERIVED_LOCK } else { LOCK })
        .execute(conn)
        .await?;
    Ok(())
}

pub struct ScanSubmission<'a> {
    pub actor: Uuid,
    pub library: Uuid,
    pub mode: &'a str,
    pub retry_of: Option<Uuid>,
    pub priority: i16,
    pub max_queue: u32,
    pub target: ScanTarget,
}

pub async fn enqueue(
    conn: &mut PgConnection,
    submission: ScanSubmission<'_>,
) -> Result<Job, Error> {
    let ScanSubmission {
        actor,
        library,
        mode,
        retry_of,
        priority,
        max_queue,
        target,
    } = submission;
    queue_lock(conn).await?;
    let (target, root) = match target {
        ScanTarget::Item(item) => (Some(item), None),
        ScanTarget::Library(root) => (None, root),
    };
    let bound: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM library_roots WHERE library_id=$1 AND detached_at IS NULL
            AND ($2::uuid IS NULL OR root_id=$2))",
    )
    .bind(library)
    .bind(root)
    .fetch_one(&mut *conn)
    .await?;
    if !bound {
        return Err(Error::Scan("NO_SCAN_ROOT"));
    }
    let (total, own, limit): (i64, i64, i32) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE requested_by=$1),
            (SELECT scan_queue FROM account_limits($1))
         FROM scan_jobs WHERE kind='scan' AND state IN ('queued','retry_wait')",
    )
    .bind(actor)
    .fetch_one(&mut *conn)
    .await?;
    if own >= i64::from(limit) {
        return Err(Error::Quota("scan_queue", limit.into(), 2));
    }
    if total >= i64::from(max_queue) {
        return Err(Error::Capacity);
    }
    Ok(sqlx::query_as(
        "INSERT INTO scan_jobs(library_id,mode,retry_of_job_id,priority,target_item_id,target_version_id,target_root_id,requested_by)
         VALUES($1,$2,$3,$4,$5,CASE WHEN $3::uuid IS NULL THEN
           (SELECT version_id FROM catalog_items WHERE item_id=$5 AND library_id=$1)
           ELSE (SELECT target_version_id FROM scan_jobs WHERE job_id=$3) END,$6,$7) RETURNING *",
    )
    .bind(library)
    .bind(mode)
    .bind(retry_of)
    .bind(priority)
    .bind(target)
    .bind(root)
    .bind(actor)
    .fetch_one(conn)
    .await?)
}

pub async fn worker_claiming(conn: &mut PgConnection) -> Result<bool, Error> {
    Ok(
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM scan_workers WHERE claiming_until > now())",
        )
        .fetch_one(conn)
        .await?,
    )
}

#[derive(sqlx::FromRow, serde::Serialize)]
pub struct Attempt {
    pub generation: i64,
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    outcome: Option<String>,
    error_code: Option<String>,
    processes_reaped: bool,
    heartbeat_at: Option<DateTime<Utc>>,
    lease_until: Option<DateTime<Utc>>,
    recovery_reason: Option<String>,
    reaped_at: Option<DateTime<Utc>>,
    reap_evidence: Option<String>,
}
