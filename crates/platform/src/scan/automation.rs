//! Debounce filesystem hints outside the job queue. The database owns pending
//! changes and serialization across workers. The watcher owns only live FDs.
mod watcher;

use std::{collections::BTreeSet, path::Path, time::Duration};

use sqlx::{Connection, PgConnection};
use tokio::sync::watch;
use uuid::Uuid;

use super::{Settings, execution::Execution};
use crate::{
    http::Runtime,
    pg::{Error, Pg, jobs},
};

pub(super) struct Monitor {
    watcher: watcher::Changes,
    pending: BTreeSet<(Uuid, String)>,
}

pub(super) async fn start(runtime: &Runtime, settings: &Settings) -> Option<Monitor> {
    if settings.reconcile_seconds == 0 {
        return None;
    }
    let mut monitor = Monitor {
        watcher: watcher::Changes::new(),
        pending: BTreeSet::new(),
    };
    // Have the initial registrations in place before publishing the first
    // worker heartbeat. A database outage still uses normal probe backoff.
    if runtime.probe_worker_database().await.is_ok()
        && let Err(error) = monitor
            .watcher
            .collect(runtime.pg(), settings, &mut monitor.pending)
            .await
    {
        tracing::warn!(event = "scan_watch_start_failed", cause = error.category());
    }
    Some(monitor)
}

pub(super) async fn run(
    monitor: Option<Monitor>,
    runtime: &Runtime,
    settings: &Settings,
    mut stop: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let Some(Monitor {
        mut watcher,
        mut pending,
    }) = monitor
    else {
        return Ok(());
    };
    while !*stop.borrow() {
        if runtime.worker_ready() {
            let pg = runtime.pg();
            let result = async {
                watcher.collect(pg, settings, &mut pending).await?;
                if !pending.is_empty() {
                    persist(pg, &pending).await?;
                    pending.clear();
                }
                schedule(pg, settings).await
            }
            .await;
            if let Err(error) = result {
                tracing::warn!(event = "scan_schedule_failed", cause = error.category());
            }
        }
        tokio::select! {
            _ = stop.wait_for(|s| *s) => break,
            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
    }
    // Save late hints on a graceful restart without dispatching more work.
    if let Err(error) = async {
        watcher
            .collect(runtime.pg(), settings, &mut pending)
            .await?;
        if !pending.is_empty() {
            persist(runtime.pg(), &pending).await?;
        }
        Ok::<_, Error>(())
    }
    .await
    {
        tracing::warn!(event = "scan_watch_flush_failed", cause = error.category());
    }
    Ok(())
}

async fn persist(pg: &Pg, pending: &BTreeSet<(Uuid, String)>) -> Result<(), Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let (ids, paths): (Vec<_>, Vec<_>) = pending
        .iter()
        .map(|(id, path)| (*id, path.as_str()))
        .unzip();
    // Bound a flood of loose files. An overflow becomes one root hint,
    // never a silent loss. Keep the original first_seen for starvation control.
    sqlx::query(
        "WITH changed AS (
             SELECT r.root_id,x.path,row_number() OVER (PARTITION BY r.root_id ORDER BY x.path) AS n
             FROM unnest($1::uuid[],$2::text[]) x(id,path)
             JOIN library_roots r ON r.root_id=x.id WHERE r.detached_at IS NULL
         ), existing AS (
             SELECT root_id,count(*) AS size FROM scan_changes WHERE root_id=ANY($1) GROUP BY root_id
         ), bounded AS (
             SELECT DISTINCT root_id,CASE WHEN coalesce(size,0)+n>1024 AND NOT EXISTS (
                 SELECT FROM scan_changes old WHERE old.root_id=changed.root_id AND
                 old.path_hash=sha256(convert_to(changed.path,'UTF8'))) THEN '' ELSE path END AS path
             FROM changed LEFT JOIN existing USING(root_id)
         )
         INSERT INTO scan_changes(root_id,path,path_hash)
         SELECT root_id,path,sha256(convert_to(path,'UTF8')) FROM bounded ORDER BY root_id,path
         ON CONFLICT(root_id,path_hash) DO UPDATE SET changed_at=clock_timestamp()")
        .bind(&ids).bind(&paths).execute(&mut *conn).await?;
    Ok(())
}

async fn schedule(pg: &Pg, settings: &Settings) -> Result<(), Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let period = settings.reconcile_seconds as i32;
    let due: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT FROM scan_automation a CROSS JOIN library_roots r
            WHERE a.enabled AND r.detached_at IS NULL AND NOT (SELECT paused FROM operations_queue)
              AND NOT EXISTS(SELECT FROM scan_jobs j WHERE j.library_id=r.library_id AND j.kind='scan'
                  AND j.state IN ('queued','retry_wait','running','cancel_requested'))
              AND (coalesce(r.reconciled_at,r.configured_at)+coalesce(a.reconcile_seconds,$1)*interval '1 second'<=now()
                OR EXISTS(SELECT FROM scan_changes c WHERE c.root_id=r.root_id
                  AND greatest(c.not_before,c.changed_at+a.debounce_seconds*interval '1 second')<=now())))")
        .bind(period).fetch_one(&mut *conn).await?;
    if due {
        let mut tx = conn.begin().await?;
        jobs::queue_lock(&mut tx).await?;
        sqlx::query(include_str!("../../queries/schedule_scans.sql"))
            .bind(period)
            .bind(i64::from(settings.max_queue))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    Ok(())
}

// Fresh events can arrive while a job is queued or probing a large book.
// Never take a periodic catch-up scan as permission to publish a hot subtree.
#[derive(Default)]
pub(super) struct ActivePaths(BTreeSet<String>);

impl ActivePaths {
    pub fn covers_directory(&self, directory: &str) -> bool {
        Path::new(directory)
            .ancestors()
            .filter_map(Path::to_str)
            .any(|ancestor| self.0.contains(ancestor))
    }

    pub fn postpone(&mut self, directory: &str) {
        self.0.insert(watcher::book_path(Path::new(directory)));
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn contains(&self, group: &str) -> bool {
        self.0.iter().any(|path| {
            path.is_empty()
                || Path::new(group).starts_with(path)
                || Path::new(path).starts_with(group)
        })
    }
}

pub(super) async fn active(pg: &Pg, input: super::ScanInput<'_>) -> Result<ActivePaths, Error> {
    if !input.automatic {
        return Ok(ActivePaths::default());
    }
    let mut conn = pg.acquire_for_scan().await?;
    let paths=sqlx::query_scalar(
        "SELECT c.path FROM scan_changes c CROSS JOIN scan_automation a
         WHERE c.root_id=$1 AND greatest(c.not_before,c.changed_at+a.debounce_seconds*interval '1 second')>now()")
        .bind(input.root.root_id).fetch_all(&mut *conn).await?;
    Ok(ActivePaths(paths.into_iter().collect()))
}

pub(super) const CHANGED: &str = "SCAN_SOURCE_CHANGED";
pub(super) const RECONCILE: &str = "SCAN_RECONCILE_REQUIRED";

// Called inside attempt settlement. Never leave a gap between releasing a
// job and making its follow-up durable. New notifications extend quiet time.
pub(super) async fn defer(
    conn: &mut PgConnection,
    job: Execution,
    full: bool,
    postponed: &[String],
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO scan_changes(root_id,path,path_hash,deferrals,not_before)
         SELECT r.root_id,p.path,sha256(convert_to(p.path,'UTF8')),
             least(j.deferrals+1,3),clock_timestamp()+interval '1 second'*
                CASE WHEN $2 THEN 0 WHEN j.deferrals=0 THEN a.debounce_seconds
                     WHEN j.deferrals=1 THEN least(2*a.debounce_seconds,300)
                     ELSE 300 END
         FROM scan_jobs j JOIN library_roots r ON r.library_id=j.library_id
             AND (j.target_root_id IS NULL OR j.target_root_id=r.root_id)
         CROSS JOIN scan_automation a CROSS JOIN LATERAL
             unnest(CASE WHEN $2 OR j.local_paths IS NULL THEN ARRAY[''] WHEN cardinality($3::text[])>0 THEN $3 ELSE j.local_paths END) p(path)
         WHERE j.job_id=$1 AND r.detached_at IS NULL ORDER BY r.root_id,p.path
         ON CONFLICT(root_id,path_hash) DO UPDATE SET
             deferrals=greatest(scan_changes.deferrals,excluded.deferrals),
             not_before=greatest(scan_changes.not_before,excluded.not_before)")
        .bind(job.job_id).bind(full).bind(postponed).execute(&mut *conn).await?;
    Ok(())
}

// Only a successful root inventory can retire old automatic coverage warnings.
// Keep the job and attempt records accessible, including the recovery link.
pub(super) async fn resolved(conn: &mut PgConnection, job: Execution) -> Result<(), Error> {
    sqlx::query(
        "WITH completed AS (
            SELECT r.root_id,j.started_at FROM scan_runs r JOIN scan_jobs j USING(job_id)
            WHERE j.job_id=$1 AND j.generation=r.execution_generation AND r.state='complete'
              AND j.coverage->>r.root_id::text='complete'
         ), consumed AS (
            DELETE FROM scan_changes c USING completed r
            WHERE r.root_id=c.root_id AND c.changed_at<=r.started_at
              AND NOT (SELECT automatic FROM scan_jobs WHERE job_id=$1)
         )
         UPDATE scan_jobs j SET reconciled_by=$1
         WHERE j.library_id=$2 AND j.state='failed' AND j.automatic
           AND j.error_code='COVERAGE_INTERRUPTED' AND j.reconciled_by IS NULL
           AND EXISTS(SELECT FROM scan_runs r JOIN completed c USING(root_id)
                      WHERE r.job_id=j.job_id AND r.execution_generation=j.generation
                        AND r.state='interrupted' AND c.started_at>j.ended_at)
           AND NOT EXISTS(SELECT FROM scan_runs r WHERE r.job_id=j.job_id AND r.execution_generation=j.generation
             AND (r.state='offline' OR r.file_diagnostics<>'{}'::jsonb OR (r.state<>'complete' AND NOT EXISTS (
                 SELECT FROM scan_runs newer JOIN scan_jobs done USING(job_id)
                 WHERE newer.root_id=r.root_id AND newer.generation>r.generation
                   AND done.state='succeeded' AND done.generation=newer.execution_generation
                   AND done.started_at>j.ended_at AND done.coverage->>r.root_id::text='complete'
                   AND newer.state='complete'))))
           AND NOT EXISTS (SELECT FROM scan_run_files f WHERE f.job_id=j.job_id)")
        .bind(job.job_id).bind(job.library_id).execute(conn).await?;
    Ok(())
}
