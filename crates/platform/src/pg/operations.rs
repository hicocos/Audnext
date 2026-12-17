use std::{
    collections::HashMap,
    ffi::CString,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

/// Cache only names accepted by this server's pg_timezone_names. PostgreSQL
/// still evaluates calendar boundaries and zone rules at each report time.
#[derive(Default)]
pub(crate) struct ReportingZones(Mutex<HashMap<String, Instant>>);

impl ReportingZones {
    pub fn known(&self, name: &str) -> bool {
        self.0.lock().is_ok_and(|entries| {
            entries
                .get(name)
                .is_some_and(|at| at.elapsed() < Duration::from_secs(3600))
        })
    }

    pub fn confirm(&self, name: String) {
        if let Ok(mut entries) = self.0.lock() {
            entries.insert(name, Instant::now());
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct BatchTarget {
    pub item_id: Uuid,
    pub revision: i64,
    pub title: String,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Batch {
    pub actor: Uuid,
    pub tags: Vec<String>,
    pub targets: Vec<BatchTarget>,
    pub filter: Option<String>,
}

#[derive(Deserialize)]
struct Backup {
    schema: i64,
    checked_at: DateTime<Utc>,
    recoverable_at: Option<DateTime<Utc>>,
    state: BackupCheck,
    stale_after_seconds: Option<i64>,
    last_success_at: Option<DateTime<Utc>>,
    last_restore_verified_at: Option<DateTime<Utc>>,
    last_verified_integrity_failed_at: Option<DateTime<Utc>>,
    last_verified_decryption_failed_at: Option<DateTime<Utc>>,
    last_verified_restore_failed_at: Option<DateTime<Utc>>,
    latest_bundle_id: Option<Uuid>,
    restored_bundle_id: Option<Uuid>,
    last_verified_bundle_id: Option<Uuid>,
    last_run_id: Option<Uuid>,
    backup_outcome: Option<BackupOutcome>,
    restore_outcome: Option<BackupOutcome>,
    catalog_outcome: Option<BackupOutcome>,
    failure_stage: Option<BackupFailureStage>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum BackupFailureStage {
    ArchiveAccess,
    ArchiveLock,
    ArchiveCatalog,
    EncryptAndRetain,
    DecryptAndRestore,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum BackupCheck {
    Verified,
    Unverified,
    Failed,
    Unsupported,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum BackupOutcome {
    Ok,
    Failed,
}

pub(crate) async fn backup_status(schema: Option<i64>) -> Value {
    // The operator installs this small, sanitized status record on successful
    // verification or after a failed attempt. It is not inferred from mtime.
    let Some(path) = std::env::var_os("AB_BACKUP_STATUS_FILE") else {
        return json!({"state":"unknown"});
    };
    let backup = match crate::local_file::read_async(path, 4096).await {
        Ok(bytes) => match serde_json::from_slice::<Backup>(&bytes) {
            Ok(backup) => backup,
            Err(_) => return json!({"state":"collection_error"}),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return json!({"state":"no_sample"});
        }
        Err(_) => return json!({"state":"collection_error"}),
    };
    let now = Utc::now();
    let stale_after = backup.stale_after_seconds.unwrap_or(86400);
    let state = match backup.state {
        _ if Some(backup.schema) != schema => "version_mismatch",
        _ if backup.checked_at > now || stale_after <= 0 => "collection_error",
        BackupCheck::Verified => match backup.recoverable_at {
            None => "collection_error",
            Some(at) if at > backup.checked_at => "collection_error",
            Some(at) if now.signed_duration_since(at).num_seconds() >= stale_after => "stale",
            Some(_) => "verified",
        },
        BackupCheck::Failed => "failed",
        BackupCheck::Unverified => "unverified",
        BackupCheck::Unsupported => "unsupported_ledger",
    };
    json!({"state":state,"schema":backup.schema,"checked_at":backup.checked_at,"recoverable_at":backup.recoverable_at,
        "stale_after_seconds":stale_after,"last_success_at":backup.last_success_at,
        "last_restore_verified_at":backup.last_restore_verified_at,
        "last_verified_integrity_failed_at":backup.last_verified_integrity_failed_at,
        "last_verified_decryption_failed_at":backup.last_verified_decryption_failed_at,
        "last_verified_restore_failed_at":backup.last_verified_restore_failed_at,"latest_bundle_id":backup.latest_bundle_id,
        "restored_bundle_id":backup.restored_bundle_id,"last_verified_bundle_id":backup.last_verified_bundle_id,
        "last_run_id":backup.last_run_id,"backup_outcome":backup.backup_outcome,
        "restore_outcome":backup.restore_outcome,"catalog_outcome":backup.catalog_outcome,
        "failure_stage":backup.failure_stage})
}

pub(crate) async fn space() -> Value {
    tokio::task::spawn_blocking(|| {
        let media = crate::scan::media_dir();
        json!({
            "track_store": filesystem(Some(media.join("tracks"))),
            "derived_store": filesystem(Some(media.join("derived"))),
            "original_mount":filesystem(std::env::var_os("AB_OPERATIONS_ORIGINAL_MOUNT").map(PathBuf::from)),
            "database_mount":filesystem(std::env::var_os("AB_OPERATIONS_DATABASE_MOUNT").map(PathBuf::from)),
            "backup_mount":filesystem(std::env::var_os("AB_OPERATIONS_BACKUP_MOUNT").map(PathBuf::from))
        })
    }).await.unwrap_or_else(|_| json!({"state":"collection_error"}))
}

pub(crate) fn filesystem_usage(path: &Path) -> std::io::Result<libc::statvfs> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut usage = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // The kernel initializes the entire result on success.
    if unsafe { libc::statvfs(path.as_ptr(), usage.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { usage.assume_init() })
}

fn filesystem(path: Option<PathBuf>) -> Value {
    let Some(path) = path else {
        return json!({"state":"unknown"});
    };
    let Ok(usage) = filesystem_usage(&path) else {
        return json!({"state":"collection_error"});
    };
    json!({"state":"measured","total_bytes":usage.f_blocks.saturating_mul(usage.f_frsize),
       "available_bytes":usage.f_bavail.saturating_mul(usage.f_frsize)})
}
