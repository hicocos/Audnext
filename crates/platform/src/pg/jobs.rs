use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::Error;

pub const MAX_QUEUE_DEFAULT: u32 = 64;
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
}

impl Job {
    pub fn value(&self) -> Value {
        json!({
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
        })
    }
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

pub async fn enqueue(
    conn: &mut PgConnection,
    library: Uuid,
    mode: &str,
    retry_of: Option<Uuid>,
    priority: i16,
    max_queue: u32,
    target: Option<Uuid>,
) -> Result<Job, Error> {
    queue_lock(conn).await?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM scan_jobs WHERE kind='scan' AND state='queued'")
            .fetch_one(&mut *conn)
            .await?;
    let limit: i32 = sqlx::query_scalar("SELECT scan_queue FROM site_rules")
        .fetch_one(&mut *conn)
        .await?;
    if count >= i64::from(max_queue).min(i64::from(limit)) {
        return Err(Error::Capacity);
    }
    Ok(sqlx::query_as(
        "INSERT INTO scan_jobs(library_id,mode,retry_of_job_id,priority,target_item_id,target_version_id)
         VALUES($1,$2,$3,$4,$5,CASE WHEN $3::uuid IS NULL THEN
           (SELECT version_id FROM catalog_items WHERE item_id=$5 AND library_id=$1)
           ELSE (SELECT target_version_id FROM scan_jobs WHERE job_id=$3) END) RETURNING *",
    )
    .bind(library)
    .bind(mode)
    .bind(retry_of)
    .bind(priority)
    .bind(target)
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
