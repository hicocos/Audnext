pub(crate) mod cache;
pub(crate) mod integrity;
mod pipeline;
pub(crate) mod store;

use std::{
    env, fs,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::Result;
use sha2::{Digest, Sha256};
use sqlx::{Connection, types::Json};
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};
use uuid::Uuid;

use crate::{
    config::{millis, number},
    http::Runtime,
    pg::{Error, jobs},
    scan::{
        self,
        execution::{self, Execution, Lane, Policy},
        process,
        store::Counts,
    },
};

#[derive(Clone)]
pub(crate) struct Settings {
    ffmpeg: PathBuf,
    toolchain: Option<String>,
    media: PathBuf,
    realtime_slots: i16,
    batch_slots: i16,
    queue: i64,
    batch_queue: i64,
    window_ms: i64,
    segment_seconds: u32,
    timeout: Duration,
    stage_bytes: i64,
    cache_bytes: i64,
    cache_files: i64,
    retention: i64,
    policy: Policy,
}

fn executable(path: PathBuf) -> Option<PathBuf> {
    if path.components().count() > 1 {
        return fs::canonicalize(path).ok();
    }
    env::split_paths(&env::var_os("PATH")?)
        .filter_map(|dir| fs::canonicalize(dir.join(&path)).ok())
        .find(|candidate| candidate.is_file())
}

impl Settings {
    pub(crate) fn from_env() -> Result<Self> {
        let path = env::var_os("AB_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
        let ffmpeg = executable(PathBuf::from(&path)).unwrap_or_else(|| PathBuf::from(path));
        let toolchain = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&ffmpeg)
            .ok()
            .and_then(|mut file| {
                let metadata = file.metadata().ok()?;
                if !metadata.is_file() {
                    return None;
                }
                let mut hasher = Sha256::new();
                if std::io::copy(&mut file, &mut hasher).ok()? != metadata.len() {
                    return None;
                }
                hasher.update(env::var("AB_TRANSCODE_TOOLCHAIN_REVISION").unwrap_or_default());
                Some(scan::cover::path_hash(&hasher.finalize()))
            });
        Ok(Self {
            ffmpeg,
            toolchain,
            media: scan::media_dir(),
            realtime_slots: number("AB_TRANSCODE_REALTIME_SLOTS", 1, 1, 32)? as i16,
            batch_slots: number("AB_TRANSCODE_BATCH_SLOTS", 1, 1, 32)? as i16,
            queue: i64::from(number("AB_TRANSCODE_REALTIME_QUEUE", 32, 1, 1000)?),
            batch_queue: i64::from(number("AB_TRANSCODE_BATCH_QUEUE", 16, 1, 1000)?),
            window_ms: i64::from(number("AB_TRANSCODE_WINDOW_SECONDS", 30, 2, 600)?) * 1000,
            segment_seconds: number("AB_TRANSCODE_SEGMENT_SECONDS", 2, 1, 10)?,
            timeout: millis("AB_TRANSCODE_TIMEOUT_MS", 0, 0, u32::MAX)?,
            stage_bytes: i64::from(number("AB_TRANSCODE_ATTEMPT_MIB", 0, 0, u32::MAX)?)
                * 1024
                * 1024,
            cache_bytes: i64::from(number("AB_TRANSCODE_CACHE_MIB", 0, 0, u32::MAX)?) * 1024 * 1024,
            cache_files: i64::from(number("AB_TRANSCODE_CACHE_FILES", 0, 0, u32::MAX)?),
            retention: i64::from(number(
                "AB_TRANSCODE_RETENTION_SECONDS",
                604800,
                0,
                31536000,
            )?),
            policy: Policy {
                lease: millis("AB_TRANSCODE_LEASE_MS", 12000, 1000, 120000)?,
                retry_base: millis("AB_TRANSCODE_RETRY_MS", 500, 100, 30000)?,
            },
        })
    }

    fn tool_timeout(&self, duration_ms: i64) -> Duration {
        if self.timeout.is_zero() {
            // Full-length files need time proportional to their duration.
            // Lease loss, cancellation and the supervisor still stop a stalled tool.
            Duration::from_secs(120) + Duration::from_millis(duration_ms.max(0) as u64 / 4)
        } else {
            self.timeout.max(Duration::from_millis(100))
        }
    }

    fn objects(&self) -> PathBuf {
        self.media.join("derived/objects")
    }

    fn staging(&self) -> PathBuf {
        self.media.join("derived/staging")
    }

    fn attempt(&self, job: Uuid, generation: i64) -> PathBuf {
        self.staging().join(format!("{job}-{generation}"))
    }
}

pub(crate) fn object_path(media: &Path, id: Uuid) -> PathBuf {
    media.join("derived/objects").join(id.to_string())
}

pub(crate) async fn run(runtime: Runtime, stop: watch::Receiver<bool>) -> Result<()> {
    let settings = runtime.derived().clone();
    let worker = Uuid::new_v4();
    tokio::try_join!(
        lane(
            &runtime,
            &settings,
            worker,
            Lane::Realtime(settings.realtime_slots),
            stop.clone()
        ),
        lane(
            &runtime,
            &settings,
            worker,
            Lane::Batch(settings.batch_slots),
            stop.clone()
        ),
        maintenance(&runtime, &settings, stop),
    )?;
    Ok(())
}

async fn lane(
    runtime: &Runtime,
    settings: &Settings,
    worker: Uuid,
    lane: Lane,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let pg = runtime.pg();
    let mut next_recovery = Instant::now();
    loop {
        if *stop.borrow() {
            return Ok(());
        }
        // The scan worker binds the database to this volume and prepares
        // supervisor slots before either derived lane can claim anything.
        if runtime.worker_ready() {
            let result = async {
                if Instant::now() >= next_recovery {
                    execution::recover_lane(pg, &settings.media, settings.policy, lane).await?;
                    next_recovery = Instant::now() + Duration::from_millis(500);
                }
                if let Some(claim) =
                    execution::claim_lane(runtime, worker, settings.policy, lane).await?
                {
                    tracing::info!(event="derived_claimed", job_id=%claim.execution.job_id,
                        generation=claim.execution.generation, wait_seconds=claim.wait_seconds);
                    attempt(runtime, settings, claim.execution, stop.clone()).await?;
                }
                Ok::<_, Error>(())
            }
            .await;
            if let Err(error) = result {
                if matches!(error, Error::MediaStore) {
                    runtime.set_worker_ready(false);
                }
                tracing::warn!(event = "derived_lane_error", cause = error.category());
            }
        }
        tokio::select! {
            _ = stop.wait_for(|x| *x) => return Ok(()),
            _ = sleep(Duration::from_millis(150)) => {}
        }
    }
}

async fn maintenance(
    runtime: &Runtime,
    settings: &Settings,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    while !*stop.borrow() {
        if runtime.worker_ready()
            && let Err(error) = cache::maintain(runtime.pg(), settings, true).await
        {
            tracing::warn!(
                event = "derived_maintenance_failed",
                cause = error.category()
            );
        }
        tokio::select! {
            _ = stop.wait_for(|x| *x) => break,
            _ = sleep(Duration::from_secs(2)) => {},
        }
    }
    Ok(())
}

async fn attempt(
    runtime: &Runtime,
    settings: &Settings,
    job: Execution,
    stop: watch::Receiver<bool>,
) -> Result<(), Error> {
    let pg = runtime.pg();
    let mut conn = pg.acquire_for_scan().await?;
    let (mode, spec): (String, Option<Json<store::Spec>>) =
        sqlx::query_as("SELECT mode,generation_spec FROM scan_jobs WHERE job_id=$1")
            .bind(job.job_id)
            .fetch_one(&mut *conn)
            .await?;
    drop(conn);
    let (cancel, cancelled) = watch::channel(*stop.borrow());
    let (lease, deadline) =
        watch::channel(process::clock_ms() + settings.policy.lease.as_millis() as u64);
    let monitor = tokio::spawn(monitor(
        runtime.clone(),
        job,
        settings.policy,
        stop,
        cancel,
        lease,
    ));
    let context = pipeline::Attempt::new(runtime, settings, job, cancelled, deadline);
    let outcome = match spec {
        Some(Json(spec)) => context.generate(spec).await,
        // Orphan files already belong to settled attempts and can be reaped
        // independently. Cache retirement changes the live index at settlement.
        None if mode == "orphan_attempts" => cache::maintain(pg, settings, false)
            .await
            .map(|()| pipeline::Publication::default())
            .map_err(pipeline::Failure::from),
        None => Ok(pipeline::Publication::default()),
    };
    let result = async {
        // A replacement volume has different supervisor locks. Leave this
        // attempt for expiry and recovery on the original volume.
        job.check_volume(&settings.media).await?;
        let Some(_slot) = process::try_job_slots(&settings.media, job.slot).map_err(|_| Error::MediaStore)? else {
            return Err(Error::Conflict);
        };
        let mut conn = pg.acquire_for_scan().await?;
        let mut tx = conn.begin().await?;
        jobs::lane_lock(&mut tx, true).await?;
        cache::lock(&mut tx).await?;
        let progress = match outcome {
            Ok(ref publication) => {
                let mut publication_tx = tx.begin().await?;
                let changed = async {
                    context.publish(&mut publication_tx, publication).await?;
                    if mode == "derived_cache" {
                        cache::retire(&mut publication_tx, settings.retention, true)
                            .await.map_err(pipeline::Failure::from)?;
                    }
                    Ok(())
                }.await;
                match changed {
                    Ok(()) => {
                        publication_tx.commit().await?;
                        Ok(publication.coverage)
                    }
                    Err(error) => {
                        publication_tx.rollback().await?;
                        Err(error)
                    }
                }
            }
            Err(error) => Err(error),
        };
        let error = progress.as_ref().err().map(pipeline::Failure::code);
        let processed = match progress {
            Ok(ms) => ms,
            Err(_) => sqlx::query_scalar("SELECT processed FROM scan_jobs WHERE job_id=$1")
                .bind(job.job_id).fetch_one(&mut *tx).await?,
        };
        let counts = Counts { processed, ..Counts::default() };
        job.check_volume(&settings.media).await?;
        let state = execution::finish_in(&mut tx, job, settings.policy, error, &counts).await?;
        tx.commit().await?;
        tracing::info!(event="derived_settled", job_id=%job.job_id, generation=job.generation, state, error_code=error);
        Ok(())
    }.await;
    monitor.abort();
    let _ = monitor.await;
    if matches!(&result, Err(Error::Conflict)) {
        // Cancellation can commit between tool success and the final pointer transaction.
        let result = execution::finish(
            pg,
            &settings.media,
            job,
            settings.policy,
            Some("DERIVED_STOPPED"),
            &Counts::default(),
        )
        .await;
        if !matches!(result, Ok(_) | Err(Error::Conflict)) {
            return result.map(|_| ());
        }
    } else {
        result?;
    }
    cache::reap_attempt(pg, settings, job.job_id, job.generation).await
}

async fn monitor(
    runtime: Runtime,
    job: Execution,
    policy: Policy,
    mut stop: watch::Receiver<bool>,
    cancel: watch::Sender<bool>,
    lease: watch::Sender<u64>,
) {
    loop {
        tokio::select! {
            _ = stop.wait_for(|x| *x) => break,
            _ = sleep(Duration::from_millis(100).min(policy.lease / 6)) => {},
        }
        let now = process::clock_ms();
        let remaining = Duration::from_millis(lease.borrow().saturating_sub(now));
        let renew = remaining <= policy.lease * 2 / 3;
        let result = tokio::time::timeout(remaining, async {
            job.check_volume(&runtime.derived().media).await?;
            if renew {
                execution::renew(runtime.pg(), job, policy)
                    .await
                    .map(|()| true)
            } else {
                execution::check(runtime.pg(), job).await
            }
        })
        .await;
        match result {
            Ok(Ok(true)) => {
                if renew {
                    lease.send_replace(now + policy.lease.as_millis() as u64);
                }
            }
            Ok(Err(Error::Database(_))) => {}
            Ok(Err(Error::MediaStore)) => {
                runtime.set_worker_ready(false);
                tracing::warn!(event="derived_volume_changed", job_id=%job.job_id);
                break;
            }
            _ => break,
        }
    }
    cancel.send_replace(true);
}
