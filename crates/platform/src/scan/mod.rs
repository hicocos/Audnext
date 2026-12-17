pub mod abs_import;
mod automation;
mod batch;
pub(crate) mod cover;
pub(crate) mod execution;
pub(crate) mod files;
mod inventory;
mod local;
pub(crate) mod media;
mod object_claims;
pub(crate) mod objects;
pub(crate) mod process;
mod recognition;
pub(crate) mod source;
pub(crate) mod store;
pub(crate) mod track_health;
mod warm;

use std::{
    collections::BTreeSet,
    env,
    fs::File,
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::Connection;
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};
use uuid::Uuid;

use crate::{
    config::{millis, number},
    http::{Runtime, next_backoff},
    pg::{self, Error, Pg, jobs},
};

use execution::{Execution, Policy};
use files::{Inventory, Root, Stamp};
use inventory::Checkpoint;
use media::{Probe, ProbeFailure};
use recognition::Sidecars;
use store::{Counts, FileDiagnostic, FileDiagnostics, Prepared, Publication, RootCoverage};

// Operators may opt in to a limit. Zero (or unset) removes the quota;
// the scanner still reads only one page and one book at a time.
fn count_limit(name: &str) -> Result<usize> {
    Ok(match number(name, 0, 0, i32::MAX as u32)? {
        0 => usize::MAX,
        n => n as usize,
    })
}

fn byte_limit(name: &str) -> Result<u64> {
    Ok(match number(name, 0, 0, u32::MAX)? {
        0 => u64::MAX,
        mib => u64::from(mib) * 1024 * 1024,
    })
}

pub(super) fn hash_timeout(base: Duration, bytes: u64) -> Duration {
    base.saturating_add(Duration::from_secs(bytes / (8 * 1024 * 1024)))
}

pub(crate) const METADATA_SOURCES: [&str; 6] = [
    "folderStructure",
    "audioMetatags",
    "nfoFile",
    "txtFiles",
    "opfFile",
    "absMetadata",
];

pub(crate) struct Settings {
    ffprobe: PathBuf,
    ffmpeg: PathBuf,
    media_dir: PathBuf,
    scan_entries: usize,
    copy_tracks: bool,
    parallelism: usize,
    enumeration_slice: usize,
    max_tracks: usize,
    max_chapters: usize,
    max_cover_bytes: usize,
    max_cover_side: u32,
    max_file_bytes: u64,
    track_budget: objects::Budget,
    cover_budget: objects::Budget,
    probe_bytes: usize,
    probe_timeout: Duration,
    probe_grace: Duration,
    policy: Policy,
    stability: Duration,
    reconcile_seconds: u32,
    watch_dirs: usize,
    max_queue: u32,
}

pub(crate) fn media_dir() -> PathBuf {
    env::var_os("AB_MEDIA_DIR")
        .map_or_else(|| PathBuf::from("/var/lib/audiobook/media"), PathBuf::from)
}

pub(crate) async fn track_store_ready(write: bool) -> bool {
    let dir = media_dir().join("tracks");
    if !tokio::fs::symlink_metadata(&dir)
        .await
        .is_ok_and(|entry| entry.is_dir())
    {
        return false;
    }
    let Ok(path) = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(dir.as_os_str()))
    else {
        return false;
    };
    let permissions = libc::R_OK | libc::X_OK | if write { libc::W_OK } else { 0 };
    // These are effective service credentials, including the configured worker UID.
    unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), permissions, libc::AT_EACCESS) == 0 }
}

pub(crate) fn max_queue() -> Result<u32> {
    number("AB_SCAN_QUEUE", jobs::MAX_QUEUE_DEFAULT, 1, 1000)
}

impl Settings {
    pub(crate) fn from_env() -> Result<Self> {
        Ok(Self {
            ffprobe: PathBuf::from(env::var_os("AB_FFPROBE").unwrap_or_else(|| "ffprobe".into())),
            ffmpeg: PathBuf::from(env::var_os("AB_FFMPEG").unwrap_or_else(|| "ffmpeg".into())),
            media_dir: media_dir(),
            scan_entries: count_limit("AB_SCAN_MAX_ENTRIES")?,
            copy_tracks: number("AB_SCAN_COPY_TRACKS", 0, 0, 1)? == 1,
            parallelism: number(
                "AB_SCAN_PARALLELISM",
                std::thread::available_parallelism().map_or(1, |n| n.get().min(4)) as u32,
                1,
                process::MAX_PROBES,
            )? as usize,
            enumeration_slice: number("AB_SCAN_ENUMERATION_SLICE", 512, 16, 4096)? as usize,
            max_tracks: count_limit("AB_SCAN_MAX_TRACKS")?,
            max_chapters: count_limit("AB_SCAN_MAX_CHAPTERS")?,
            max_cover_bytes: number("AB_SCAN_COVER_BYTES", 2_097_152, 1024, 8_388_608)? as usize,
            max_cover_side: number("AB_SCAN_COVER_SIDE", 2500, 64, 4096)?,
            max_file_bytes: byte_limit("AB_SCAN_FILE_MIB")?,
            track_budget: objects::Budget {
                bytes: byte_limit("AB_TRACK_STORE_MIB")?,
                objects: count_limit("AB_TRACK_STORE_OBJECTS")?,
            },
            cover_budget: objects::Budget {
                bytes: byte_limit("AB_COVER_STORE_MIB")?,
                objects: count_limit("AB_COVER_STORE_OBJECTS")?,
            },
            probe_bytes: number("AB_SCAN_PROBE_BYTES", 0, 0, u32::MAX)? as usize,
            probe_timeout: millis("AB_SCAN_PROBE_MS", 15_000, 100, 120_000)?,
            probe_grace: millis("AB_SCAN_PROBE_TERM_MS", 200, 20, 2_000)?,
            policy: Policy {
                lease: millis("AB_SCAN_LEASE_MS", 12_000, 1_000, 120_000)?,
                retry_base: millis("AB_SCAN_RETRY_BASE_MS", 500, 100, 30_000)?,
            },
            stability: millis("AB_SCAN_STABLE_MS", 100, 0, 60_000)?,
            reconcile_seconds: number("AB_SCAN_RECONCILE_SECONDS", 900, 0, 86_400)?,
            watch_dirs: number("AB_SCAN_WATCH_DIRS", 2048, 1, 8192)? as usize,
            max_queue: max_queue()?,
        })
    }
}

pub enum LibraryRegistration<'a> {
    Existing(Uuid),
    Create { name: &'a str, operator: &'a str },
}

/// Register an intentionally labelled root using the migration role.
pub async fn register(
    target: LibraryRegistration<'_>,
    path: &Path,
    trust_local_moves: bool,
) -> Result<Uuid> {
    ensure!(path.is_absolute(), "scan root must be absolute");
    let handle = files::absolute(path).context("open scan root")?;
    let path = path.canonicalize()?;
    ensure!(path.parent().is_some(), "the system root cannot be scanned");
    let marker = files::root_marker(&handle)?;
    let meta = handle.metadata()?;
    let mut conn = pg::migration_connection().await?;
    let mut tx = conn.begin().await?;
    sqlx::query("LOCK TABLE library_roots IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    let seen: Vec<(Uuid, String, String, String, Uuid, bool)> = sqlx::query_as(
        "SELECT library_id,absolute_path,device,inode,marker,trust_local_moves FROM library_roots WHERE detached_at IS NULL",
    )
    .fetch_all(&mut *tx)
    .await?;
    let device = meta.dev().to_string();
    let inode = meta.ino().to_string();
    let path_text = path.to_str().context("scan root must be UTF-8")?;
    let library = match target {
        LibraryRegistration::Existing(id) => id,
        LibraryRegistration::Create { name, operator } => {
            ensure!(
                !name.trim().is_empty() && name.chars().count() <= 256,
                "library name must contain 1–256 characters"
            );
            let user: Uuid = sqlx::query_scalar(
                "SELECT user_id FROM users WHERE username=$1 AND is_operator
                 AND disabled_at IS NULL AND erased_at IS NULL FOR SHARE",
            )
            .bind(operator)
            .fetch_optional(&mut *tx)
            .await?
            .context("active administrator account required")?;
            let id: Uuid = if let Some((id, ..)) = seen.iter().find(|row| row.1 == path_text) {
                let current: String =
                    sqlx::query_scalar("SELECT name FROM libraries WHERE library_id=$1 FOR SHARE")
                        .bind(id)
                        .fetch_one(&mut *tx)
                        .await?;
                ensure!(
                    current == name,
                    "root already belongs to a differently named library"
                );
                *id
            } else {
                let created = sqlx::query_scalar(
                    "INSERT INTO libraries(name) VALUES ($1) RETURNING library_id",
                )
                .bind(name)
                .fetch_one(&mut *tx)
                .await?;
                pg::accounts::groups::share_new_library(&mut tx, created)
                    .await
                    .map_err(|e| {
                        anyhow::anyhow!("grant default library access: {}", e.category())
                    })?;
                created
            };
            sqlx::query(
                "INSERT INTO library_grants (user_id,library_id,can_read,can_play,can_manage)
                 VALUES ($1,$2,true,true,true) ON CONFLICT (user_id,library_id)
                 DO UPDATE SET can_read=true,can_play=true,can_manage=true",
            )
            .bind(user)
            .bind(id)
            .execute(&mut *tx)
            .await?;
            id
        }
    };
    for (owner, other, dev, ino, token, trusted) in seen {
        if other == path_text {
            ensure!(
                (owner, dev, ino, token, trusted)
                    == (library, device, inode, marker, trust_local_moves),
                "existing root registration differs"
            );
            tx.commit().await?;
            return Ok(library);
        }
        let other = Path::new(&other);
        ensure!(
            !path.starts_with(other)
                && !other.starts_with(&path)
                && (dev != device || ino != inode)
                && token != marker,
            "scan root overlaps an existing root"
        );
    }
    sqlx::query(
        "INSERT INTO library_roots(library_id,absolute_path,device,inode,marker,trust_local_moves)
                 VALUES($1,$2,$3,$4,$5,$6)",
    )
    .bind(library)
    .bind(path_text)
    .bind(device)
    .bind(inode)
    .bind(marker)
    .bind(trust_local_moves)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE libraries SET availability=CASE
        WHEN EXISTS(SELECT 1 FROM library_roots WHERE library_id=$1 AND detached_at IS NULL AND availability<>'unknown')
        THEN 'degraded' ELSE 'unknown' END WHERE library_id=$1",
    )
    .bind(library)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(library)
}

pub fn probe_supervisor_cli() -> Option<i32> {
    process::supervisor_cli()
}

pub fn validate_settings() -> Result<()> {
    Settings::from_env().map(|_| ())
}

pub async fn run(runtime: Runtime, stop: watch::Receiver<bool>) -> Result<()> {
    let settings = Settings::from_env()?;
    let monitor = automation::start(&runtime, &settings).await;
    // Monitoring and inventory collection must keep progressing while the
    // scanner is waiting on a long book. All three share the same bounded pool.
    tokio::try_join!(
        consume(&runtime, &settings, stop.clone()),
        automation::run(monitor, &runtime, &settings, stop.clone()),
        inventory::cleanup(&runtime, stop),
    )?;
    Ok(())
}

async fn consume(
    runtime: &Runtime,
    settings: &Settings,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    const CLEANUP_INTERVAL: Duration = Duration::from_secs(2);

    let pg = runtime.pg();
    let interval = runtime.config().probe_interval;
    let ttl = (interval.as_secs() * 4 + 3).max(3) as i64;
    let mut delay = interval;
    let mut last_ready = false;
    let worker = Uuid::new_v4();
    let mut storage_id = None;
    let mut storage_prepared = false;
    let mut cleanup_after = Instant::now();
    loop {
        if runtime.is_draining() {
            break;
        }
        let started = Instant::now();
        let result = async {
            runtime.probe_worker_database().await?;
            if !track_store_ready(true).await {
                return Err(Error::MediaStore);
            }
            let id = match storage_id {
                Some(id) if process::volume_matches(&settings.media_dir, id).await => id,
                Some(_) => return Err(Error::MediaStore),
                None => {
                    let media = settings.media_dir.clone();
                    tokio::task::spawn_blocking(move || process::prepare(&media))
                        .await
                        .map_err(|_| Error::MediaStore)?
                        .map_err(|error| {
                            tracing::warn!(event="scan_store_prepare_failed", error_kind=?error.kind());
                            Error::MediaStore
                        })?
                }
            };
            execution::bind_storage(pg, id).await?;
            storage_id = Some(id);
            if !storage_prepared {
                storage_prepared = reap_objects(pg, &settings.media_dir).await;
                cleanup_after = Instant::now() + CLEANUP_INTERVAL;
            }
            store::heartbeat(pg, worker, Some(settings.reconcile_seconds), ttl).await?;
            Ok(id)
        }
        .await;
        let ready = result.is_ok();
        runtime.set_worker_ready(ready);
        delay = next_backoff(interval, runtime.config().probe_backoff_max, !ready, delay);
        if let Err(ref error) = result {
            if matches!(error, Error::MediaStore) {
                storage_prepared = false;
            }
            if last_ready {
                let _ = store::heartbeat(pg, worker, None, ttl).await;
            }
            tracing::warn!(
                event = "worker_probe_failed",
                cause = error.category(),
                elapsed_ms = started.elapsed().as_secs_f64() * 1000.0,
                next_probe_ms = delay.as_millis() as u64
            );
        } else if !last_ready {
            tracing::info!(event = "worker_ready");
        }
        last_ready = ready;
        if let Ok(volume) = result
            && !runtime.is_draining()
        {
            match execution::recover(pg, &settings.media_dir, settings.policy).await {
                Ok(recovered) if recovered > 0 => {
                    runtime.metrics().scan_event("expired", recovered);
                    cleanup_after = Instant::now();
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(event = "scan_recovery_failed", cause = error.category())
                }
            }
            if *stop.borrow() {
                break;
            }
            // Settlement can outlive the worker that was about to clear its objects.
            if Instant::now() >= cleanup_after {
                reap_objects(pg, &settings.media_dir).await;
                cleanup_after = Instant::now() + CLEANUP_INTERVAL;
            }
            let started = Instant::now();
            let deadline = process::clock_ms() + settings.policy.lease.as_millis() as u64;
            match execution::claim(runtime, worker, settings.policy).await {
                Ok(Some(claim)) => {
                    let job = claim.execution;
                    runtime.metrics().scan_claimed(claim.wait_seconds);
                    let (cancel, interrupted) = watch::channel(false);
                    let (renewed, lease) = watch::channel(deadline);
                    let (done, finished) = tokio::sync::oneshot::channel();
                    let (outcome, _) = tokio::join!(
                        async {
                            let outcome =
                                scan(pg, settings, job, interrupted, &lease, &claim.kind).await;
                            let _ = done.send(());
                            outcome
                        },
                        async {
                            tokio::select! {
                                biased;
                                _ = async { let _ = stop.wait_for(|value| *value).await; } => {
                                    cancel.send_replace(true);
                                    let _ = store::heartbeat(pg, worker, None, ttl).await;
                                },
                                _ = finished => {},
                                _ = monitor(runtime, job, settings, volume, &cancel, &renewed, ttl) => {},
                            }
                        }
                    );
                    // Never settle using the supervisor locks of a replacement
                    // volume. Recovery will take the original slot after expiry.
                    if !process::volume_matches(&settings.media_dir, volume).await {
                        runtime.set_worker_ready(false);
                        storage_prepared = false;
                        let _ = store::heartbeat(pg, worker, None, ttl).await;
                        tracing::warn!(event="scan_volume_changed", job_id=%job.job_id);
                        continue;
                    }
                    let ScanOutcome {
                        code,
                        stopped,
                        counts,
                    } = outcome;
                    let code = if stopped {
                        Some(if runtime.is_draining() {
                            "WORKER_DRAINED"
                        } else {
                            "SCAN_LEASE_UNCONFIRMED"
                        })
                    } else {
                        code
                    };
                    let result = execution::finish(
                        pg,
                        &settings.media_dir,
                        job,
                        settings.policy,
                        code,
                        &counts,
                    )
                    .await;
                    tracing::info!(event="scan_finished", job_id=%job.job_id, generation=job.generation,
                        elapsed_ms=started.elapsed().as_millis() as u64, enumerated=counts.enumerated,
                        cache_hits=counts.cache_hits, probe_calls=counts.probe_calls,
                        catalog_writes=counts.catalog_writes, error_code=code);
                    runtime.metrics().scan_work([
                        ("enumerated", counts.enumerated),
                        ("processed", counts.processed),
                        ("cache_hits", counts.cache_hits),
                        ("probe_calls", counts.probe_calls),
                        ("catalog_writes", counts.catalog_writes),
                    ]);
                    match result {
                        Ok(state) => {
                            if runtime.config().thumbnail_prebuild && counts.catalog_writes > 0 {
                                crate::thumbnails::worker::refresh();
                            }
                            runtime.metrics().scan_finished(&state, started.elapsed());
                            reap_objects(pg, &settings.media_dir).await;
                            cleanup_after = Instant::now() + CLEANUP_INTERVAL;
                        }
                        Err(error) => {
                            runtime.metrics().scan_event("finish_failed", 1);
                            tracing::warn!(event="scan_finish_failed", job_id=%job.job_id,
                                generation=job.generation, cause=error.category());
                        }
                    }
                }
                Ok(None) => {}
                Err(error) => tracing::warn!(event = "scan_claim_failed", cause = error.category()),
            }
        }
        tokio::select! {
            _ = stop.wait_for(|x| *x) => break,
            _ = sleep(delay) => {},
        }
    }
    let _ = store::heartbeat(pg, worker, None, ttl).await;
    runtime.set_worker_ready(false);
    tracing::info!(event = "worker_probe_stopped");
    Ok(())
}

async fn reap_objects(pg: &Pg, media_dir: &Path) -> bool {
    match objects::reap(pg, media_dir).await {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(event="scan_object_cleanup_failed", error_kind=?error.kind());
            false
        }
    }
}

async fn monitor(
    runtime: &Runtime,
    job: Execution,
    settings: &Settings,
    volume: Uuid,
    cancel: &watch::Sender<bool>,
    lease: &watch::Sender<u64>,
    ttl: i64,
) {
    let pg = runtime.pg();
    let policy = settings.policy;
    let mut last_beat = Instant::now();
    loop {
        sleep(media::POLL_CANCEL.min(policy.lease / 6)).await;
        let old_deadline = *lease.borrow();
        let now = process::clock_ms();
        let remaining = Duration::from_millis(old_deadline.saturating_sub(now));
        let renewing = remaining <= policy.lease * 2 / 3;
        let result = tokio::time::timeout(remaining, async {
            if renewing {
                execution::renew(pg, job, policy).await.map(|()| true)
            } else {
                execution::check(pg, job).await
            }
        })
        .await;
        match result {
            Ok(Ok(true)) => {
                if renewing {
                    lease.send_replace(now + policy.lease.as_millis() as u64);
                    runtime.metrics().scan_event("renewed", 1);
                }
            }
            Ok(Ok(false) | Err(Error::Conflict)) => break,
            Ok(Err(error)) => {
                runtime.metrics().scan_event("monitor_error", 1);
                tracing::warn!(event="scan_monitor_unavailable", job_id=%job.job_id,
                    generation=job.generation, cause=error.category());
            }
            Err(_) => break,
        }
        if last_beat.elapsed() >= runtime.config().probe_interval {
            // Keep liveness distinct from the execution lease and within its remaining budget.
            let budget = Duration::from_millis(lease.borrow().saturating_sub(process::clock_ms()));
            let beat = tokio::time::timeout(budget, async {
                if !process::volume_matches(&settings.media_dir, volume).await {
                    return Err(Error::MediaStore);
                }
                store::heartbeat(pg, job.worker_id, Some(settings.reconcile_seconds), ttl).await
            })
            .await;
            if matches!(beat, Ok(Err(Error::MediaStore))) {
                runtime.set_worker_ready(false);
                break;
            }
            last_beat = Instant::now();
        }
    }
    cancel.send_replace(true);
    runtime.metrics().scan_event("monitor_stopped", 1);
}

struct ScanOutcome {
    code: Option<&'static str>,
    stopped: bool,
    counts: Counts,
}

async fn scan(
    pg: &Pg,
    settings: &Settings,
    job: Execution,
    mut stop: watch::Receiver<bool>,
    lease: &watch::Receiver<u64>,
    kind: &str,
) -> ScanOutcome {
    tracing::info!(event = "scan_started", job_id = %job.job_id, generation=job.generation, library_id = %job.library_id);
    let mut counts = Counts::default();
    let result = if kind == "catalog_batch" {
        batch::apply(pg, job, &stop, &mut counts).await
    } else {
        scan_library(pg, settings, job, lease, &mut stop, &mut counts).await
    };
    let code = match result {
        Ok(code) => code,
        Err(Error::Conflict) => Some("SCAN_FENCE_CHANGED"),
        Err(Error::Probe) => Some("FFPROBE_UNAVAILABLE"),
        Err(Error::Scan(code)) => Some(code),
        Err(error) => {
            tracing::warn!(event = "scan_failed", job_id = %job.job_id, generation=job.generation, cause = error.category());
            Some(match error.category() {
                "pool_timeout" => "SCAN_POOL_TIMEOUT",
                "lock_timeout" => "SCAN_LOCK_TIMEOUT",
                "statement_timeout" => "SCAN_STATEMENT_TIMEOUT",
                _ => "SCAN_DATABASE_ERROR",
            })
        }
    };
    let stopped = *stop.borrow();
    ScanOutcome {
        code: if stopped { None } else { code },
        stopped,
        counts,
    }
}

async fn scan_library(
    pg: &Pg,
    settings: &Settings,
    job: Execution,
    lease: &watch::Receiver<u64>,
    stop: &mut watch::Receiver<bool>,
    counts: &mut Counts,
) -> Result<Option<&'static str>, Error> {
    let scope = store::scope(pg, job).await?;
    let target = scope.target_item_id;
    let roots = store::roots_for_job(pg, job, target).await?;
    if roots.is_empty() {
        return Ok(Some(if target.is_some() {
            "SCAN_TARGET_MOVED"
        } else {
            "NO_SCAN_ROOT"
        }));
    }
    // Freeze the library priority for the entire scan, including any
    // relocation pass and all roots in the job.
    let policy = store::recognition(pg, job.library_id).await?;
    let mut issue = None;
    let mut roots = roots.into_iter().peekable();
    while let Some(root) = roots.next() {
        if *stop.borrow() {
            return Ok(None);
        }
        let op = root.clone();
        let pin = tokio::task::spawn_blocking(move || op.open()).await;
        let checkpoint = Checkpoint {
            pg,
            job,
            root: &root,
        };
        let scan_error = match pin {
            Ok(Ok(pin)) => {
                let input = ScanInput {
                    settings,
                    policy: &policy,
                    job,
                    lease,
                    root: &root,
                    directory: &pin,
                    automatic: scope.automatic,
                    verify_snapshots: target.is_some(),
                    last_root: roots.peek().is_none(),
                };
                if let Some(paths) = &scope.local_paths {
                    local::scan(pg, input, paths, stop, counts).await?
                } else if let Some(target) = target {
                    let path = store::target_path(pg, root.root_id, target).await?;
                    let Some(path) = path else {
                        store::finish_target(
                            pg,
                            job,
                            &root,
                            "interrupted",
                            &FileDiagnostics::new(),
                        )
                        .await?;
                        issue = Some("SCAN_TARGET_MOVED");
                        continue;
                    };
                    let handle = pin.try_clone().map_err(|_| Error::Scan("ROOT_OFFLINE"))?;
                    let cap = settings.scan_entries;
                    let scan_stop = stop.clone();
                    match tokio::task::spawn_blocking(move || {
                        Inventory::target(handle, &path, cap, &scan_stop)
                    })
                    .await
                    {
                        Ok(Ok(target)) => scan_target(pg, input, &target, stop, counts).await?,
                        _ if *stop.borrow() => return Ok(None),
                        _ => {
                            store::finish_target(
                                pg,
                                job,
                                &root,
                                "interrupted",
                                &FileDiagnostics::new(),
                            )
                            .await?;
                            Some("COVERAGE_INTERRUPTED")
                        }
                    }
                } else {
                    let mut skipped = automation::ActivePaths::default();
                    match checkpoint.walk(input, &mut skipped, stop).await {
                        _ if *stop.borrow() => return Ok(None),
                        Ok(true) => {
                            scan_inventory(pg, input, checkpoint, &skipped, stop, counts).await?
                        }
                        Ok(false) => {
                            finish_inventory(pg, input, false, false, None, counts).await?
                        }
                        Err(Error::Scan(automation::CHANGED)) => {
                            finish_inventory(
                                pg,
                                input,
                                false,
                                false,
                                Some(automation::CHANGED),
                                counts,
                            )
                            .await?
                        }
                        Err(Error::Scan(code)) => {
                            // A partial walk must never mark unvisited books missing.
                            finish_inventory(pg, input, false, false, None, counts).await?;
                            Some(code)
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            _ if *stop.borrow() => return Ok(None),
            _ => {
                if target.is_some() {
                    store::finish_target(pg, job, &root, "offline", &FileDiagnostics::new())
                        .await?;
                } else {
                    let (coverage, _) =
                        store::finish_root(pg, job, &root, RootCoverage::Offline, false, false)
                            .await?;
                    issue = coverage.error().or(issue);
                    continue;
                }
                Some("ROOT_OFFLINE")
            }
        };
        if let Some(error) = scan_error
            && (!matches!(error, automation::CHANGED | automation::RECONCILE) || issue.is_none())
        {
            issue = Some(error);
        }
    }
    store::progress(pg, job, counts, true).await?;
    Ok(counts.storage_issue.or(issue))
}

async fn scan_target(
    pg: &Pg,
    input: ScanInput<'_>,
    inventory: &Inventory,
    stop: &mut watch::Receiver<bool>,
    counts: &mut Counts,
) -> Result<Option<&'static str>, Error> {
    let mut diagnostics = FileDiagnostics::new();
    if inventory.paths.is_empty() {
        store::finish_target(pg, input.job, input.root, "interrupted", &diagnostics).await?;
        return Ok(Some("SCAN_TARGET_MOVED"));
    };
    if !inventory.book_boundary() {
        store::finish_target(pg, input.job, input.root, "interrupted", &diagnostics).await?;
        return Ok(Some("SCAN_TARGET_NEEDS_FULL_RECONCILIATION"));
    }
    counts.enumerated += inventory.total;
    store::progress(pg, input.job, counts, input.last_root).await?;
    let prepared = prepare(pg, input, inventory, stop, counts, &mut diagnostics).await?;
    if *stop.borrow() {
        return Ok(None);
    }
    let issue = match prepared {
        None => {
            counts.books.pending += 1;
            Some("SIDECAR_UNREADABLE")
        }
        Some(mut data) => {
            if input.root.trust_local_moves
                && stage_group(pg, input.root, inventory, &mut data)
                    .await?
                    .is_some()
            {
                store::finish_target(pg, input.job, input.root, "interrupted", &diagnostics)
                    .await?;
                return Ok(Some("SCAN_TARGET_NEEDS_FULL_RECONCILIATION"));
            }
            let code = data.diagnostic;
            if publish_observed(pg, input, inventory, data, counts).await? {
                code
            } else {
                Some("SOURCE_SET_CHANGED")
            }
        }
    };
    store::finish_target(
        pg,
        input.job,
        input.root,
        if issue.is_some() {
            "interrupted"
        } else {
            "complete"
        },
        &diagnostics,
    )
    .await?;
    Ok(issue)
}

#[derive(Deserialize, Serialize)]
struct MoveEvidence {
    origin: store::Location,
    stamps: Vec<Stamp>,
    sidecars: Vec<(PathBuf, Option<Stamp>)>,
    directories: Vec<(String, String)>,
}

struct StagedGroup {
    identity: Option<Vec<u8>>,
    movement: Option<MoveEvidence>,
}

async fn scan_inventory(
    pg: &Pg,
    input: ScanInput<'_>,
    checkpoint: Checkpoint<'_>,
    skipped: &automation::ActivePaths,
    stop: &mut watch::Receiver<bool>,
    counts: &mut Counts,
) -> Result<Option<&'static str>, Error> {
    let ScanInput {
        root,
        job,
        directory,
        settings,
        ..
    } = input;
    counts.enumerated += checkpoint.make_groups().await?;
    // Publish the final denominator as soon as the last root is enumerated.
    store::progress(pg, job, counts, input.last_root).await?;
    // A skipped subtree stays excluded for this entire attempt even if
    // its debounce timer expires while we are probing a different book.
    let mut coverage_changed = skipped.len() > 0;
    let mut issue = coverage_changed.then_some(automation::CHANGED);
    counts.books.pending += skipped.len() as i64;
    let mut unresolved = false;
    let mut staged_count = 0;
    let mut progress = (counts.processed, Instant::now());
    let mut after = 0;
    while !*stop.borrow() {
        let groups = checkpoint.groups(after, false).await?;
        if groups.is_empty() {
            break;
        }
        let active = automation::active(pg, input).await?;
        for group in groups {
            after = group.group_id;
            if skipped.contains(&group.group_path) {
                continue;
            }
            if active.contains(&group.group_path) {
                coverage_changed = true;
                counts.books.pending += 1;
                issue.get_or_insert(automation::CHANGED);
                continue;
            }
            let inventory = checkpoint.book(&group, settings.max_tracks).await?;
            if input.automatic && inventory.changed(directory) {
                coverage_changed = true;
                counts.books.pending += 1;
                issue.get_or_insert(automation::CHANGED);
                continue;
            }
            let mut diagnostics = FileDiagnostics::new();
            let started = Instant::now();
            let prepared = prepare(pg, input, &inventory, stop, counts, &mut diagnostics).await?;
            if input.automatic
                && (inventory.changed(directory)
                    || diagnostics
                        .values()
                        .any(|issue| issue.code == automation::CHANGED)
                    || ((started.elapsed() >= Duration::from_millis(500)
                        || !diagnostics.is_empty())
                        && automation::active(pg, input)
                            .await?
                            .contains(&group.group_path)))
            {
                coverage_changed = true;
                counts.books.pending += 1;
                issue.get_or_insert(automation::CHANGED);
                continue;
            }
            if *stop.borrow() {
                return Ok(None);
            }
            if root.open().is_err() {
                return finish_inventory(pg, input, false, false, issue, counts).await;
            }
            if let Some(mut prepared) = prepared {
                unresolved |= prepared.state == "pending";
                if prepared.state != "available"
                    && diagnostics.is_empty()
                    && let Some(code) = prepared.diagnostic
                {
                    diagnostics.insert(
                        group.group_path.clone(),
                        FileDiagnostic {
                            state: prepared.state,
                            code,
                        },
                    );
                }
                if let Some(staged) = stage_group(pg, root, &inventory, &mut prepared).await? {
                    checkpoint.stage(&group, &staged, &prepared.files).await?;
                    staged_count += 1;
                } else {
                    coverage_changed |=
                        !publish_observed(pg, input, &inventory, prepared, counts).await?;
                }
            } else {
                unresolved = true;
                counts.books.pending += 1;
                issue = Some("SIDECAR_UNREADABLE");
                diagnostics.insert(
                    group.group_path.clone(),
                    FileDiagnostic {
                        state: "pending",
                        code: "SIDECAR_UNREADABLE",
                    },
                );
                counts.catalog_writes +=
                    store::record_recheck(pg, job, root, &group.group_path, "SIDECAR_UNREADABLE")
                        .await?;
            }
            checkpoint.diagnostics(&diagnostics).await?;
            if counts.processed - progress.0 >= 16 || progress.1.elapsed() >= Duration::from_secs(1)
            {
                store::progress(pg, job, counts, false).await?;
                progress = (counts.processed, Instant::now());
            }
        }
    }
    if *stop.borrow() {
        return Ok(None);
    }
    let complete = !coverage_changed && checkpoint.current(directory, stop).await?;
    if staged_count > 0 {
        if !complete {
            counts.books.pending += staged_count;
            counts.catalog_writes += checkpoint.mark_staged_for_recheck().await?;
        } else {
            let moved = checkpoint.relocate(stop).await?;
            if let Some(written) = moved {
                counts.catalog_writes += written;
            } else {
                unresolved = true;
            }
            let mut after = 0;
            while !*stop.borrow() {
                let groups = checkpoint.groups(after, true).await?;
                if groups.is_empty() {
                    break;
                }
                for group in groups {
                    after = group.group_id;
                    let inventory = checkpoint.book(&group, settings.max_tracks).await?;
                    let mut diagnostics = FileDiagnostics::new();
                    if moved.is_none() && group.has_origin {
                        counts.books.pending += 1;
                        for path in inventory.paths {
                            diagnostics.insert(
                                path,
                                FileDiagnostic {
                                    state: "pending",
                                    code: "SOURCE_SET_CHANGED",
                                },
                            );
                        }
                    } else {
                        let prepared =
                            prepare(pg, input, &inventory, stop, counts, &mut diagnostics).await?;
                        if *stop.borrow() {
                            return Ok(None);
                        }
                        if let Some(prepared) = prepared {
                            if prepared.state == "pending"
                                || prepared.move_identity != group.identity
                            {
                                unresolved = true;
                                counts.books.pending += 1;
                            } else if !unresolved
                                || group.has_origin
                                || store::continues_claim(
                                    pg,
                                    root.root_id,
                                    &group.group_path,
                                    &prepared,
                                )
                                .await?
                            {
                                coverage_changed |=
                                    !publish_observed(pg, input, &inventory, prepared, counts)
                                        .await?;
                            } else {
                                counts.books.pending += 1;
                                diagnostics.insert(
                                    group.group_path.clone(),
                                    FileDiagnostic {
                                        state: "pending",
                                        code: "SOURCE_SET_CHANGED",
                                    },
                                );
                            }
                        } else {
                            unresolved = true;
                            counts.books.pending += 1;
                            issue = Some("SIDECAR_UNREADABLE");
                            diagnostics.insert(
                                group.group_path.clone(),
                                FileDiagnostic {
                                    state: "pending",
                                    code: "SIDECAR_UNREADABLE",
                                },
                            );
                        }
                    }
                    checkpoint.diagnostics(&diagnostics).await?;
                }
            }
        }
    }
    if *stop.borrow() {
        return Ok(None);
    }
    let complete = complete
        && !coverage_changed
        && (staged_count == 0 || checkpoint.current(directory, stop).await?);
    if *stop.borrow() {
        return Ok(None);
    }
    finish_inventory(
        pg,
        input,
        complete,
        !root.trust_local_moves || !unresolved,
        issue,
        counts,
    )
    .await
}

async fn finish_inventory(
    pg: &Pg,
    input: ScanInput<'_>,
    complete: bool,
    settle_missing: bool,
    issue: Option<&'static str>,
    counts: &mut Counts,
) -> Result<Option<&'static str>, Error> {
    let changing = input.automatic && issue.is_none_or(|e| e == automation::CHANGED);
    let proposed = if complete {
        RootCoverage::Complete
    } else if changing && issue == Some(automation::CHANGED) {
        RootCoverage::Changed
    } else {
        RootCoverage::Interrupted
    };
    let (coverage, written) = store::finish_root(
        pg,
        input.job,
        input.root,
        proposed,
        settle_missing,
        changing,
    )
    .await?;
    counts.catalog_writes += written;
    Ok(coverage.error().or(issue))
}

async fn stage_group(
    pg: &Pg,
    root: &Root,
    inventory: &Inventory,
    prepared: &mut Prepared,
) -> Result<Option<StagedGroup>, Error> {
    let path = &inventory.group;
    if !root.trust_local_moves || prepared.state == "pending" {
        return Ok(None);
    }
    let previous = store::claimed_source(pg, root.root_id, path).await?;
    if previous.as_ref().is_some_and(|old| old.matches(prepared)) {
        return Ok(None);
    }
    let candidates = if let Some(identity) = &prepared.move_identity {
        store::moves(pg, root.root_id, identity).await?
    } else {
        Vec::new()
    };
    if previous.is_none() && candidates.is_empty() {
        // This path is unclaimed. A claim without identity evidence stays
        // staged so unresolved sources elsewhere in this root can be considered.
        return Ok(None);
    }

    // Keep the previous claims intact until every possible destination has been
    // observed. A replacement at the old name may belong to another moving item.
    let movement = if candidates.len() == 1 {
        Some(MoveEvidence {
            origin: candidates.into_iter().next().unwrap(),
            stamps: std::mem::take(&mut prepared.source_stamps),
            sidecars: std::mem::take(&mut prepared.sidecars),
            directories: inventory.directories.clone(),
        })
    } else {
        None
    };
    Ok(Some(StagedGroup {
        identity: prepared.move_identity.take(),
        movement,
    }))
}

fn previous_names_released(pin: &File, movement: &MoveEvidence) -> io::Result<bool> {
    if !movement.origin.path_claimed {
        return Ok(true);
    }
    let moved_keys: BTreeSet<_> = movement.stamps.iter().filter_map(Stamp::move_key).collect();
    for path in movement.origin.files.iter() {
        match files::relative(pin, Path::new(path), false) {
            Ok(file) => {
                let key = Stamp::from(file.metadata()?)
                    .move_key()
                    .ok_or(io::ErrorKind::Unsupported)?;
                if moved_keys.contains(&key) {
                    return Ok(false);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

fn sources_match(
    pin: &File,
    paths: &[String],
    stamps: &[Stamp],
    sidecars: &[(PathBuf, Option<Stamp>)],
) -> bool {
    stamps
        .iter()
        .zip(paths)
        .all(|(expected, path)| files::path_matches(pin, Path::new(path), false, Some(expected)))
        && sidecars
            .iter()
            .all(|(path, expected)| files::path_matches(pin, path, false, expected.as_ref()))
}

async fn publish_observed(
    pg: &Pg,
    input: ScanInput<'_>,
    inventory: &Inventory,
    prepared: Prepared,
    counts: &mut Counts,
) -> Result<bool, Error> {
    let path = &inventory.group;
    let state = prepared.state;
    let publication = store::publish(
        pg,
        input.job,
        input.root,
        path,
        prepared,
        input.settings.copy_tracks,
        |data| {
            input.root.open().is_ok_and(|pin| {
                sources_match(&pin, &data.files, &data.source_stamps, &data.sidecars)
                    && data.cover_source.as_ref().is_none_or(|(path, stamp)| {
                        files::path_matches(&pin, path, false, Some(stamp))
                    })
                    && inventory.current(&pin)
            })
        },
    )
    .await?;
    match publication {
        Publication::Written(written) => {
            counts.catalog_writes += written;
            match state {
                "available" => counts.books.available += 1,
                "invalid" => counts.books.invalid += 1,
                _ => counts.books.pending += 1,
            }
        }
        Publication::Deferred => counts.books.pending += 1,
        Publication::Changed => {
            counts.books.pending += 1;
            counts.catalog_writes +=
                store::record_recheck(pg, input.job, input.root, path, "SOURCE_SET_CHANGED")
                    .await?;
            return Ok(false);
        }
    }
    Ok(true)
}

struct Verified {
    cache_key: Option<String>,
    stamp: Stamp,
    snapshot: objects::Verification,
    hash: Vec<u8>,
    size: i64,
    probe: Probe,
}

#[derive(Clone, Copy)]
struct ScanInput<'a> {
    settings: &'a Settings,
    policy: &'a store::RecognitionPolicy,
    job: Execution,
    lease: &'a watch::Receiver<u64>,
    root: &'a Root,
    directory: &'a File,
    automatic: bool,
    verify_snapshots: bool,
    last_root: bool,
}

enum VerifyError {
    Pending(&'static str),
    Abort(Error),
}

impl From<Error> for VerifyError {
    fn from(error: Error) -> Self {
        Self::Abort(error)
    }
}

fn probe_key(stamp: &Stamp, settings: &Settings) -> String {
    format!(
        "{}:probe-v4:{}:{}",
        stamp.key(),
        settings.max_chapters,
        // Retain existing, verified results across the streaming upgrade.
        if settings.probe_bytes == 0 {
            1_048_576
        } else {
            settings.probe_bytes
        }
    )
}

async fn verify(
    pg: &Pg,
    input: ScanInput<'_>,
    path: &str,
    lane: usize,
    stop: &mut watch::Receiver<bool>,
    counts: &mut Counts,
) -> Result<Verified, VerifyError> {
    let settings = input.settings;
    let open = || files::relative(input.directory, Path::new(path), false);
    let Ok(file) = open() else {
        return Err(VerifyError::Pending("SOURCE_PENDING"));
    };
    let Ok(meta) = file.metadata() else {
        return Err(VerifyError::Pending("SOURCE_PENDING"));
    };
    let stamp = Stamp::from(meta);
    if !stamp.old_enough(settings.stability) {
        return Err(VerifyError::Pending(
            if input.automatic && stamp.old_enough(Duration::ZERO) {
                automation::CHANGED
            } else {
                "SOURCE_PENDING"
            },
        ));
    }
    if stamp.size() > settings.max_file_bytes {
        return Ok(Verified {
            cache_key: None,
            stamp,
            snapshot: objects::Verification::Unchecked,
            hash: Vec::new(),
            size: 0,
            probe: Probe::Invalid("FILE_SIZE_LIMIT".into()),
        });
    }
    let mut fingerprint = probe_key(&stamp, settings);
    let mut cached = store::cached(pg, input.root.root_id, &fingerprint).await?;
    // Cache rows are immutable. Retry only former output-limit failures and
    // keep their new result separately, without re-probing a healthy library.
    if settings.probe_bytes == 0
        && matches!(&cached, Some((_, _, probe))
        if matches!(&probe.0, Probe::Invalid(code) if code == "PROBE_OUTPUT_LIMIT"))
    {
        fingerprint.push_str(":stream");
        cached = store::cached(pg, input.root.root_id, &fingerprint).await?;
    }
    let mut cache_key = None;
    let (hash, size, mut probe) = if let Some((hash, size, cached)) = cached {
        // A staged move can re-open an already counted source for validation.
        if counts.processed < counts.enumerated {
            counts.cache_hits += 1;
        }
        (hash, size, cached.0)
    } else {
        let Ok(clone) = file.try_clone() else {
            return Err(VerifyError::Pending("SOURCE_PENDING"));
        };
        let Ok(Ok((hash, size))) = tokio::time::timeout(
            hash_timeout(settings.probe_timeout, stamp.size()),
            media::hash(clone, settings.max_file_bytes, stop),
        )
        .await
        else {
            return Err(VerifyError::Pending("SOURCE_PENDING"));
        };
        if !matches_stamp(&file, &stamp) || size as u64 != stamp.size() {
            return Err(VerifyError::Pending(source_change_code(
                input, path, &stamp,
            )));
        }
        let probe = match media::probe(pg, &file, input, lane, &mut counts.probe_calls, stop).await
        {
            Ok(probe) => probe,
            Err(ProbeFailure::Retry("PROBE_TIMEOUT")) => {
                return Err(Error::Scan("PROBE_TIMEOUT").into());
            }
            Err(ProbeFailure::Retry(code)) => {
                return Err(VerifyError::Pending(code));
            }
            Err(ProbeFailure::Tool(error)) if error.kind() == io::ErrorKind::Interrupted => {
                return Err(VerifyError::Pending("SOURCE_PENDING"));
            }
            Err(ProbeFailure::Tool(error)) => {
                tracing::warn!(event="scan_probe_error", job_id=%input.job.job_id, generation=input.job.generation, error_kind=?error.kind());
                return Err(Error::Probe.into());
            }
        };
        if !matches_stamp(&file, &stamp) || !open().is_ok_and(|new| matches_stamp(&new, &stamp)) {
            return Err(VerifyError::Pending(source_change_code(
                input, path, &stamp,
            )));
        }
        // Only the legacy publisher needs an immediate media row. Raw
        // ADTS also keeps the unmodified probe before duration correction.
        if settings.copy_tracks
            || matches!(&probe, Probe::Valid(audio)
            if audio.format.as_ref().is_some_and(|f| f.container == "aac"))
        {
            store::cache(
                pg,
                input,
                &[store::CacheEntry {
                    key: &fingerprint,
                    hash: &hash,
                    size,
                    probe: &probe,
                }],
            )
            .await?;
        } else {
            cache_key = Some(fingerprint);
        }
        (hash, size, probe)
    };
    if let Probe::Valid(audio) = &mut probe
        && audio
            .format
            .as_ref()
            .is_some_and(|format| format.container == "aac")
    {
        let source = open().map_err(|_| VerifyError::Pending("SOURCE_PENDING"))?;
        match tokio::time::timeout(
            settings.probe_timeout,
            media::adts_duration(source, size as u64, stop),
        )
        .await
        {
            Ok(Ok(duration)) => {
                // The verified frame count is authoritative for the current
                // timeline. A changed duration yields a new immutable version.
                audio.duration_ms = duration;
            }
            Ok(Err(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                ) =>
            {
                probe = Probe::Invalid("NO_VERIFIED_TIMELINE".into());
            }
            _ => return Err(VerifyError::Pending("SOURCE_PENDING")),
        }
    }
    let snapshot = if settings.copy_tracks
        && matches!(&probe, Probe::Valid(audio) if audio.format.is_some())
    {
        let result = async {
            let source = open()?;
            if !matches_stamp(&source, &stamp) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let attempt = format!("{}-{}", input.job.job_id, input.job.generation);
            objects::publish(
                objects::Snapshot {
                    destination: objects::path(&settings.media_dir, &hash, size),
                    hash: &hash,
                    size,
                    attempt: &attempt,
                    budget: settings.track_budget,
                    timeout: settings.probe_timeout,
                    verify_existing: input.verify_snapshots,
                },
                tokio::fs::File::from_std(source),
                stop.clone(),
                async || object_claims::pin(pg, input.job, "track", &hash, size).await,
                async |observation| {
                    track_health::record_worker_observation(pg, input.job, &hash, size, observation)
                        .await
                        .map_err(|error| io::Error::other(error.category()))
                },
                async |dir| object_claims::reap_locked(pg, dir, true).await,
            )
            .await
        };
        match result.await {
            Ok(Some(stamp)) => objects::Verification::Verified(stamp),
            Ok(None) => objects::Verification::Unchecked,
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                return Err(VerifyError::Pending("SOURCE_PENDING"));
            }
            Err(error) => {
                tracing::warn!(event="track_snapshot_unavailable", job_id=%input.job.job_id,
                    generation=input.job.generation, error_kind=?error.kind(), errno=error.raw_os_error());
                let issue = match error.raw_os_error() {
                    Some(libc::ENOSPC) => "TRACK_WRITE_ENOSPC",
                    _ if error.kind() == io::ErrorKind::StorageFull => "TRACK_SPACE_EXHAUSTED",
                    _ => "TRACK_STORE_IO",
                };
                counts.storage_issue.get_or_insert(issue);
                objects::Verification::WriteFailed
            }
        }
    } else {
        objects::Verification::Unchecked
    };
    Ok(Verified {
        cache_key,
        stamp,
        snapshot,
        hash,
        size,
        probe,
    })
}

// An in-place replacement changes the track stamp even when the parent
// directory never changes and the event was lost. I/O errors alone are
// insufficient evidence to suppress the original pending diagnostic.
fn source_change_code(input: ScanInput<'_>, path: &str, expected: &Stamp) -> &'static str {
    if input.automatic
        && files::relative(input.directory, Path::new(path), false)
            .and_then(|f| f.metadata())
            .is_ok_and(|m| Stamp::from(m) != *expected)
    {
        automation::CHANGED
    } else {
        "SOURCE_PENDING"
    }
}

fn matches_stamp(file: &File, stamp: &Stamp) -> bool {
    file.metadata()
        .is_ok_and(|metadata| Stamp::from(metadata) == *stamp)
}

// Assign the next file as soon as a supervised probe finishes. A single
// slow disk or track should not stall the other lanes. Never reuse a lock
// until its probe has been reaped, including on cancellation or error.
async fn verify_window(
    pg: &Pg,
    input: ScanInput<'_>,
    window: &[String],
    stop: &watch::Receiver<bool>,
    counts: &mut Counts,
    last_update: &mut Instant,
) -> Result<Vec<Result<Verified, &'static str>>, Error> {
    use futures_util::{StreamExt, stream::FuturesUnordered};

    let first_pass = counts.processed < counts.enumerated;
    let mut hits = warm::lookup(pg, input, window).await?;
    // The legacy copy journal is serialized. For originals, interleave reads
    // within one small window, since nearby episodes often share one disk.
    let width = if input.settings.copy_tracks {
        1
    } else {
        input.settings.parallelism
    };
    let stride = window.len().div_ceil(width);
    let mut pending = (0..stride).flat_map(|start| (start..window.len()).step_by(stride));
    let mut next = |lane| {
        let index = pending.next()?;
        let hit = hits.get_mut(index).and_then(Option::take);
        let mut cancel = stop.clone();
        Some(async move {
            let mut local = Counts {
                enumerated: i64::from(first_pass),
                ..Counts::default()
            };
            let result = if let Some(file) = hit {
                local.cache_hits = i64::from(first_pass);
                Ok(file)
            } else {
                verify(pg, input, &window[index], lane, &mut cancel, &mut local).await
            };
            (lane, index, result, local)
        })
    };
    let mut running: FuturesUnordered<_> = (0..width).filter_map(&mut next).collect();
    let mut results = Vec::with_capacity(window.len());
    let mut abort = None;
    while let Some((lane, index, result, local)) = running.next().await {
        counts.cache_hits += local.cache_hits;
        counts.probe_calls += local.probe_calls;
        if let Some(issue) = local.storage_issue {
            counts.storage_issue.get_or_insert(issue);
        }
        match result {
            Ok(file) => results.push((index, Ok(file))),
            Err(VerifyError::Pending(code)) => results.push((index, Err(code))),
            Err(VerifyError::Abort(error)) => {
                abort.get_or_insert(error);
                continue;
            }
        }
        if first_pass {
            counts.processed += 1;
        }
        if abort.is_some() || *stop.borrow() {
            continue;
        }
        if let Some(check) = next(lane) {
            running.push(check);
        }
    }
    if let Some(error) = abort {
        return Err(error);
    }
    // FuturesUnordered is polled by this task. Acquiring another connection
    // mid-window could suspend the futures that hold the pool and job lock.
    if !*stop.borrow() {
        let mut fresh: Vec<_> = results
            .iter()
            .filter_map(|(_, result)| {
                let file = result.as_ref().ok()?;
                Some(store::CacheEntry {
                    key: file.cache_key.as_deref()?,
                    hash: &file.hash,
                    size: file.size,
                    probe: &file.probe,
                })
            })
            .collect();
        if !fresh.is_empty() {
            // Consistent order for shared content across concurrent roots.
            fresh.sort_unstable_by_key(|row| (row.hash, row.size, row.key));
            store::cache(pg, input, &fresh).await?;
        }
        if first_pass && last_update.elapsed() >= Duration::from_secs(1) {
            store::progress(pg, input.job, counts, false).await?;
            *last_update = Instant::now();
        }
    }
    results.sort_unstable_by_key(|(index, _)| *index);
    Ok(results.into_iter().map(|(_, result)| result).collect())
}

async fn prepare(
    pg: &Pg,
    input: ScanInput<'_>,
    inventory: &Inventory,
    stop: &mut watch::Receiver<bool>,
    counts: &mut Counts,
    diagnostics: &mut FileDiagnostics,
) -> Result<Option<Prepared>, Error> {
    let ScanInput {
        settings,
        root,
        directory,
        ..
    } = input;
    let paths = &inventory.paths;
    let mut prepared = Prepared {
        files: paths.to_vec(),
        source_stamps: Vec::new(),
        sidecars: Vec::new(),
        cover_source: None,
        tracks: Vec::new(),
        duration: None,
        chapters: Vec::new(),
        move_identity: None,
        metadata: recognition::book_metadata(
            &inventory.group,
            inventory.single(),
            input.policy.parse_subtitle,
        ),
        cover: None,
        state: "pending",
        diagnostic: Some("SOURCE_PENDING"),
    };
    // A staged move may be re-verified later in this root. Only the first
    // pass advances the file count; books with thousands of tracks still
    // report progress while probing, before the atomic catalog publication.
    let first_pass = counts.processed < counts.enumerated;
    if paths.len() > settings.max_tracks {
        if first_pass {
            counts.processed += inventory.total;
        }
        prepared.state = "invalid";
        prepared.diagnostic = Some("TRACK_LIMIT");
        return Ok(Some(prepared));
    }
    let mut known = Vec::with_capacity(paths.len());
    let mut pending = None;
    let mut last_update = Instant::now();
    let mut chapter_table = None;
    for window in paths.chunks(warm::WINDOW) {
        if *stop.borrow() {
            return Ok(Some(prepared));
        }
        let results = verify_window(pg, input, window, stop, counts, &mut last_update).await?;
        if *stop.borrow() {
            return Ok(Some(prepared));
        }
        for (path, result) in window.iter().zip(results) {
            match result {
                Ok(mut file) => {
                    // The window commit has consumed the fingerprint.
                    file.cache_key = None;
                    if let Probe::Valid(audio) = &mut file.probe {
                        // Book tags are consumed only from the winning track.
                        // Thousands of copies of an embedded synopsis can be large.
                        if !known.is_empty() {
                            audio.tags = Default::default();
                        }
                        // Some multipart files repeat one complete chapter table.
                        // Retain one shared copy before merging the timeline.
                        if !audio.chapters.is_empty() {
                            if let Some(first) = &chapter_table
                                && *first == audio.chapters
                            {
                                audio.chapters.clone_from(first);
                            } else {
                                chapter_table.get_or_insert_with(|| audio.chapters.clone());
                            }
                        }
                    }
                    if let Probe::Invalid(code) = &file.probe {
                        diagnostics.insert(
                            path.clone(),
                            FileDiagnostic {
                                state: "invalid",
                                code: invalid_diagnostic(code),
                            },
                        );
                    }
                    known.push((path, file));
                }
                Err(code) => {
                    let state = if code == "SOURCE_PENDING" {
                        "pending"
                    } else {
                        "retryable"
                    };
                    diagnostics.insert(path.clone(), FileDiagnostic { state, code });
                    pending.get_or_insert(code);
                }
            }
        }
    }
    if let Some(code) = pending {
        prepared.diagnostic = Some(code);
        return Ok(Some(prepared));
    }
    recognition::order_tracks(&prepared.metadata, &inventory.group, &mut known);
    if let Some((path, file)) = known
        .iter_mut()
        .find(|(_, file)| matches!(file.probe, Probe::Valid(_)))
        && Some(*path) != paths.first()
        && let Probe::Valid(audio) = &mut file.probe
    {
        // Sorting changed the winner. Reload just this immutable probe;
        // never run FFprobe twice or count a second cache hit for one file.
        let key = probe_key(&file.stamp, settings);
        let Some((hash, size, cached)) = store::cached(pg, root.root_id, &key).await? else {
            return Err(Error::Scan("SOURCE_SET_CHANGED"));
        };
        let Probe::Valid(winner) = cached.0 else {
            return Err(Error::Schema);
        };
        if hash != file.hash || size != file.size {
            return Err(Error::Scan("SOURCE_SET_CHANGED"));
        }
        audio.tags = winner.tags;
    }
    prepared.files = known.iter().map(|(path, _)| (*path).clone()).collect();
    let mut diagnostic = known.iter().find_map(|(_, file)| match &file.probe {
        Probe::Invalid(code) => Some(invalid_diagnostic(code)),
        _ => None,
    });
    let mut invalid = diagnostic.is_some();
    let side = match Sidecars::read(directory, inventory, settings, stop).await {
        Ok(side) => side,
        Err(_) => return Ok(None),
    };
    let (metadata, duration, candidates) = match side.apply(
        &mut prepared,
        &known,
        &mut diagnostic,
        settings.max_chapters,
        &input.policy.metadata_precedence,
    ) {
        Ok(result) => result,
        Err(code) => {
            prepared.state = "invalid";
            prepared.diagnostic = Some(code);
            return Ok(Some(prepared));
        }
    };
    if prepared.chapters.len() > settings.max_chapters {
        diagnostic = Some("CHAPTER_LIMIT");
        invalid = true;
    }
    if !invalid {
        match cover::find(pg, input, candidates, &known, stop).await {
            Ok(Some((cover, file, path))) => {
                let attempt = format!("{}-{}", input.job.job_id, input.job.generation);
                let dest = cover::path(&settings.media_dir, &cover);
                let result = async {
                    objects::publish(
                        objects::Snapshot {
                            destination: dest.clone(),
                            hash: &cover.hash,
                            size: i64::from(cover.size),
                            budget: settings.cover_budget,
                            timeout: settings.probe_timeout,
                            attempt: &attempt,
                            verify_existing: false,
                        },
                        io::Cursor::new(&file.bytes),
                        stop.clone(),
                        async || {
                            object_claims::pin(
                                pg,
                                input.job,
                                cover.extension,
                                &cover.hash,
                                i64::from(cover.size),
                            )
                            .await
                        },
                        async |_| Ok(()),
                        async |dir| object_claims::reap_locked(pg, dir, false).await,
                    )
                    .await?;
                    if crate::local_file::read_async(dest, file.bytes.len()).await? != file.bytes {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    Ok::<_, io::Error>(())
                };
                let issue = match result.await {
                    Ok(())
                        if files::path_matches(
                            input.directory,
                            &path,
                            false,
                            Some(&file.stamp),
                        ) =>
                    {
                        prepared.cover = Some(cover);
                        prepared.cover_source = Some((path, file.stamp));
                        None
                    }
                    Ok(()) => Some("SOURCE_PENDING"),
                    Err(error) if error.raw_os_error() == Some(libc::ENOSPC) => {
                        Some("COVER_WRITE_ENOSPC")
                    }
                    Err(error) if error.kind() == io::ErrorKind::StorageFull => {
                        Some("COVER_SPACE_EXHAUSTED")
                    }
                    _ => Some("COVER_STORE_IO"),
                };
                if let Some(issue) = issue {
                    prepared.diagnostic = Some(issue);
                    if issue != "SOURCE_PENDING" {
                        counts.storage_issue.get_or_insert(issue);
                    }
                    // Preserve the last verified projection until the requested cover is available.
                    return Ok(Some(prepared));
                }
            }
            Ok(None) => {}
            Err(Error::Scan("INVALID_COVER")) => {
                diagnostic.get_or_insert("INVALID_COVER");
            }
            Err(error) => return Err(error),
        }
    }
    let mut source_changed = false;
    for &(path, ref file) in &known {
        if !files::path_matches(directory, Path::new(path), false, Some(&file.stamp)) {
            diagnostics.insert(
                path.clone(),
                FileDiagnostic {
                    state: "pending",
                    code: source_change_code(input, path, &file.stamp),
                },
            );
            source_changed = true;
        }
    }
    if source_changed {
        return Ok(Some(Prepared {
            tracks: Vec::new(),
            chapters: Vec::new(),
            cover: None,
            ..prepared
        }));
    }
    prepared.metadata = metadata;
    prepared.diagnostic = diagnostic;
    prepared.state = if invalid { "invalid" } else { "available" };
    prepared.duration = (!invalid).then_some(duration);
    prepared
        .chapters
        .sort_by(|a, b| (a.start_ms, a.end_ms, &a.title).cmp(&(b.start_ms, b.end_ms, &b.title)));
    prepared.source_stamps = known.into_iter().map(|(_, file)| file.stamp).collect();
    if root.trust_local_moves && !invalid {
        prepared.move_identity = prepared.ordered_move_identity();
    }
    Ok(Some(prepared))
}

fn invalid_diagnostic(code: &str) -> &'static str {
    match code {
        "FILE_SIZE_LIMIT" => "FILE_SIZE_LIMIT",
        "PROBE_OUTPUT_LIMIT" => "PROBE_OUTPUT_LIMIT",
        "NO_VERIFIED_TIMELINE" => "NO_VERIFIED_TIMELINE",
        _ => "PROBE_REJECTED",
    }
}
