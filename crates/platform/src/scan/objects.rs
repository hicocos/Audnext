use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::watch,
    time::{Instant, sleep, sleep_until},
};

use crate::pg::Pg;

use super::{cover::path_hash, files::Stamp, media, object_claims, track_health::Observation};

pub fn name(hash: &[u8], size: i64) -> String {
    format!("{}-{size}", path_hash(hash))
}

pub fn path(dir: &Path, hash: &[u8], size: i64) -> PathBuf {
    dir.join("tracks").join(name(hash, size))
}

fn expected_file(entry: io::Result<fs::Metadata>, size: i64) -> bool {
    entry.is_ok_and(|entry| entry.is_file() && entry.len() == size as u64)
}

pub(super) fn available_sync(path: &Path, size: i64) -> bool {
    expected_file(fs::symlink_metadata(path), size)
}

pub async fn available(path: &Path, size: i64) -> bool {
    expected_file(tokio::fs::symlink_metadata(path).await, size)
}

/// Amortize blocking-pool dispatch across a bounded slice of a long book.
/// Preserve order, stop at the first missing object, and always re-stat the
/// files. Cancelling an HTTP request leaves at most one slice in progress.
pub(crate) async fn first_missing<'a>(
    dir: &Path,
    mut tracks: impl Iterator<Item = (&'a [u8], i64)>,
) -> Result<Option<(&'a [u8], i64)>, tokio::task::JoinError> {
    const CHUNK: usize = 128;
    let mut batch = Vec::with_capacity(CHUNK);
    loop {
        batch.clear();
        batch.extend(tracks.by_ref().take(CHUNK));
        if batch.is_empty() {
            return Ok(None);
        }
        let paths: Vec<_> = batch
            .iter()
            .map(|&(hash, size)| (path(dir, hash, size), size))
            .collect();
        let missing = tokio::task::spawn_blocking(move || {
            paths
                .into_iter()
                .position(|(file, size)| !available_sync(&file, size))
        })
        .await?;
        if let Some(index) = missing {
            return Ok(Some(batch[index]));
        }
    }
}

pub fn matches_stamp(path: &Path, stamp: &Stamp) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && Stamp::from(meta) == *stamp)
}

async fn verify_existing(
    path: &Path,
    hash: &[u8],
    size: i64,
    deadline: Instant,
    stop: &mut watch::Receiver<bool>,
) -> io::Result<Option<Stamp>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() != size as u64 {
        return Ok(None);
    }
    let stamp = Stamp::from(meta);
    let (actual, bytes) = tokio::time::timeout_at(deadline, media::hash(file, size as u64, stop))
        .await
        .map_err(|_| io::ErrorKind::TimedOut)??;
    if !matches_stamp(path, &stamp) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((bytes == size && actual == hash).then_some(stamp))
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Usage {
    bytes: u64,
    objects: usize,
    pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reconciled_repair: Option<String>,
}

impl Usage {
    async fn read(dir: &Path) -> io::Result<Self> {
        let saved = crate::local_file::read_async(dir.join(".quota.json"), 4096)
            .await
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok());
        if let Some(usage) = saved.filter(|usage| !usage.pending) {
            return Ok(usage);
        }
        Self::reconcile(dir).await
    }

    async fn reconcile(dir: &Path) -> io::Result<Self> {
        // A rebuild can examine a million objects. Walk the directory on
        // one blocking thread, without a separate dispatch per metadata read.
        // Save only after rejoining the caller, which owns the store lock.
        let path = dir.to_owned();
        let usage = tokio::task::spawn_blocking(move || {
            let mut usage = Self::default();
            for entry in fs::read_dir(&path)? {
                let entry = entry?;
                let name = entry.file_name();
                if [
                    ".quota.lock",
                    ".quota.json",
                    ".quota.tmp",
                    ".probe-slots",
                    ".staging",
                    ".claims-v1",
                ]
                .iter()
                .any(|ignored| name == *ignored)
                {
                    continue;
                }
                usage.bytes = usage
                    .bytes
                    .checked_add(entry.metadata()?.len())
                    .ok_or(io::ErrorKind::StorageFull)?;
                usage.objects += 1;
            }
            Ok::<_, io::Error>(usage)
        })
        .await
        .map_err(io::Error::other)??;
        tracing::info!(
            event = if dir.ends_with("tracks") {
                "track_quota_reconciled"
            } else {
                "cover_quota_reconciled"
            },
            inspected_objects = usage.objects,
            bytes = usage.bytes
        );
        usage.save(dir)?;
        Ok(usage)
    }

    fn save(&self, dir: &Path) -> io::Result<()> {
        let temp = Scratch(dir.join(".quota.tmp"));
        // Dropping the scratch path after a rename is harmless. It also removes
        // a torn previous write on the next attempt under the same lock.
        match fs::remove_file(&temp.0) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp.0)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.sync_all()?;
        fs::rename(&temp.0, dir.join(".quota.json"))?;
        File::open(dir)?.sync_all()
    }

    fn with_addition(&self, size: u64, quota: u64, objects: usize) -> io::Result<Self> {
        let bytes = self
            .bytes
            .checked_add(size)
            .filter(|bytes| *bytes <= quota)
            .ok_or(io::ErrorKind::StorageFull)?;
        let count = self
            .objects
            .checked_add(1)
            .filter(|count| *count <= objects)
            .ok_or(io::ErrorKind::StorageFull)?;
        Ok(Self {
            bytes,
            objects: count,
            pending: true,
            reconciled_repair: self.reconciled_repair.clone(),
        })
    }
}

#[derive(Clone, Copy)]
pub struct Budget {
    pub bytes: u64,
    pub objects: usize,
}

pub struct Snapshot<'a> {
    pub destination: PathBuf,
    pub hash: &'a [u8],
    pub size: i64,
    pub budget: Budget,
    pub attempt: &'a str,
    pub timeout: Duration,
    pub verify_existing: bool,
}

#[derive(Clone, Default)]
pub(super) enum Verification {
    #[default]
    Unchecked,
    Verified(Stamp),
    WriteFailed,
}

fn lock_file(dir: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(dir.join(".quota.lock"))
}

fn try_lock(lock: &File) -> io::Result<bool> {
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::WouldBlock {
        Ok(false)
    } else {
        Err(error)
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn clear_staging(dir: &Path) -> io::Result<PathBuf> {
    // All staged writers keep this directory's lock. A new lock holder can
    // remove interrupted writes, including the legacy v8 temporary file.
    remove(&dir.join(".copy.tmp"))?;
    remove(&dir.join(".quota.tmp"))?;
    let staging = dir.join(".staging");
    fs::create_dir_all(&staging)?;
    for orphan in fs::read_dir(&staging)? {
        let orphan = orphan?;
        if orphan.file_type()?.is_file() {
            remove(&orphan.path())?;
        }
    }
    Ok(staging)
}

pub async fn reap(pg: &Pg, media_dir: &Path) -> io::Result<()> {
    for name in ["tracks", "covers"] {
        let dir = media_dir.join(name);
        if dir.is_dir() {
            let lock = lock_file(&dir)?;
            if try_lock(&lock)? {
                clear_staging(&dir)?;
                object_claims::reap_locked(pg, &dir, name == "tracks").await?;
                if !dir.join(".quota.json").exists() {
                    let _ = Usage::read(&dir).await?;
                }
            }
        }
    }
    Ok(())
}

pub async fn remove_unreferenced(dir: &Path, paths: &[PathBuf]) -> io::Result<usize> {
    let mut existing = Vec::new();
    for path in paths {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => existing.push((path, meta.len())),
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    if existing.is_empty() {
        // A prior reaper may have unlinked a file but died before syncing.
        if !paths.is_empty() {
            File::open(dir)?.sync_all()?;
        }
        return Ok(0);
    }

    let journal = async {
        let mut used = Usage::read(dir).await?;
        used.pending = true;
        used.save(dir)?;
        Ok::<_, io::Error>(used)
    }
    .await;
    let used = match journal {
        Ok(used) => Some(used),
        Err(error) if error.kind() == io::ErrorKind::StorageFull => {
            remove(&dir.join(".quota.json"))?;
            File::open(dir)?.sync_all()?;
            None
        }
        Err(error) => return Err(error),
    };
    let bytes = existing.iter().map(|(_, size)| size).sum();
    for (path, _) in &existing {
        remove(path)?;
    }
    File::open(dir)?.sync_all()?;
    let counts = used.and_then(|used| {
        Some((
            used.bytes.checked_sub(bytes)?,
            used.objects.checked_sub(existing.len())?,
        ))
    });
    if let Some((bytes, objects)) = counts {
        Usage {
            bytes,
            objects,
            pending: false,
            ..Usage::default()
        }
        .save(dir)?;
    } else {
        Usage::read(dir).await?;
    }
    Ok(existing.len())
}

pub(super) async fn publish(
    snapshot: Snapshot<'_>,
    mut source: impl AsyncRead + Unpin,
    mut stop: watch::Receiver<bool>,
    pin: impl AsyncFnOnce() -> io::Result<object_claims::Pin>,
    report_unavailable: impl AsyncFnOnce(Observation) -> io::Result<()>,
    reclaim: impl AsyncFnOnce(&Path) -> io::Result<()>,
) -> io::Result<Option<Stamp>> {
    let Snapshot {
        destination: dest,
        hash,
        size,
        budget,
        attempt,
        timeout,
        verify_existing: verify_requested,
    } = snapshot;
    let deadline = Instant::now() + timeout;
    let dir = dest.parent().expect("store directory").to_owned();
    let lock = lock_file(&dir)?;
    while !try_lock(&lock)? {
        tokio::select! {
            _ = stop.wait_for(|x| *x) => return Err(io::ErrorKind::Interrupted.into()),
            _ = sleep_until(deadline) => return Err(io::ErrorKind::TimedOut.into()),
            _ = sleep(Duration::from_millis(40)) => {}
        }
    }
    let pin = pin().await?;
    let needs_verification =
        verify_requested || pin.faulted || pin.recheck_required || pin.installed != Some(true);
    let existing = match tokio::fs::symlink_metadata(&dest).await {
        Ok(entry) => Some(entry),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if existing
        .as_ref()
        .is_some_and(|entry| entry.is_file() && entry.len() == size as u64)
    {
        if !needs_verification {
            return Ok(None);
        }
        if let Some(stamp) = verify_existing(&dest, hash, size, deadline, &mut stop).await? {
            return Ok(Some(stamp));
        }
    }
    // A present file that failed validation is current evidence, even when
    // an older observation was archived and the object still needs recheck.
    let observation = match (existing.is_some(), pin.installed, pin.recheck_required) {
        (_, Some(false), _) => None,
        (true, _, _) => Some(Observation::InvalidSnapshot),
        (false, Some(true), _) => Some(Observation::VerifiedInstallation),
        (false, None, false) => Some(Observation::UnverifiedHistory),
        (false, None, true) => None,
    };
    if let Some(observation) = observation.filter(|_| pin.referenced && !pin.faulted) {
        tokio::select! {
            biased;
            _ = stop.wait_for(|x| *x) => return Err(io::ErrorKind::Interrupted.into()),
            _ = sleep_until(deadline) => return Err(io::ErrorKind::TimedOut.into()),
            result = report_unavailable(observation) => result?,
        }
    }

    let staging = clear_staging(&dir)?;
    let scratch = Scratch(staging.join(attempt));
    let mut used = Usage::read(&dir).await?;
    if fs::symlink_metadata(&dest).is_ok() {
        // An operator may have restored a damaged object. Rebuild accounting
        // before removing it, so no uncertain subtraction can free quota.
        fs::remove_file(&dest)?;
        fs::remove_file(dir.join(".quota.json"))?;
        File::open(&dir)?.sync_all()?;
        used = Usage::read(&dir).await?;
    } else if pin.referenced
        && pin.installed == Some(true)
        && used.reconciled_repair.as_deref() != Some(attempt)
    {
        // The journal may still include a lost, previously installed object.
        // Recount before charging for its replacement. One pass accounts for
        // all files missing at the start of this repair, even on a full store.
        used = Usage::reconcile(&dir).await?;
        used.reconciled_repair = Some(attempt.to_owned());
    }
    let reserve = |usage: &Usage| usage.with_addition(size as u64, budget.bytes, budget.objects);
    let mut next = match reserve(&used) {
        Ok(next) => next,
        Err(_) => {
            // Retry admission once under the same lock, before any file bytes are copied.
            tokio::select! {
                biased;
                _ = stop.wait_for(|x| *x) => return Err(io::ErrorKind::Interrupted.into()),
                _ = sleep_until(deadline) => return Err(io::ErrorKind::TimedOut.into()),
                result = reclaim(&dir) => result?,
            }
            reserve(&Usage::read(&dir).await?)?
        }
    };

    let mut output = tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o444)
        .open(&scratch.0)
        .await?;
    let mut digest = Sha256::new();
    let mut copied = 0;
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let read = tokio::select! {
            biased;
            _ = stop.wait_for(|x| *x) => return Err(io::ErrorKind::Interrupted.into()),
            _ = sleep_until(deadline) => return Err(io::ErrorKind::TimedOut.into()),
            read = source.read(&mut buffer) => read?,
        };
        if read == 0 {
            break;
        }
        copied += read as i64;
        if copied > size {
            return Err(io::ErrorKind::InvalidData.into());
        }
        digest.update(&buffer[..read]);
        // Keep ownership of the staging lock while an actual write is in flight.
        output.write_all(&buffer[..read]).await?;
        output.flush().await?;
    }
    if copied != size || digest.finalize().as_slice() != hash {
        return Err(io::ErrorKind::InvalidData.into());
    }
    output.sync_all().await?;
    if output.metadata().await?.len() != size as u64 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    // Both journal updates and the directory sync can stall on a busy disk.
    // Keep them off the runtime threads that renew leases. Move the lock and
    // scratch guard together so cancellation cannot expose a partial commit.
    let interrupted = stop.clone();
    let (_lock, dest) = tokio::task::spawn_blocking(move || {
        let held = lock;
        let staged = scratch;
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if *interrupted.borrow() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        // A crash before publication leaves only the scratch file. After
        // marking the journal pending, the next holder reconciles on recovery.
        next.save(&dir)?;
        fs::hard_link(&staged.0, &dest)?;
        fs::remove_file(&staged.0)?;
        File::open(&dir)?.sync_all()?;
        next.pending = false;
        next.save(&dir)?;
        tracing::info!(
            event = if dir.ends_with("tracks") {
                "track_snapshot_published"
            } else {
                "cover_snapshot_published"
            },
            bytes = size,
            accounted_objects = next.objects,
            accounted_bytes = next.bytes
        );
        Ok::<_, io::Error>((held, dest))
    })
    .await
    .map_err(io::Error::other)??;
    // Read back replacements for reported failures from the published path.
    if needs_verification || pin.referenced {
        return verify_existing(&dest, hash, size, deadline, &mut stop)
            .await?
            .map(Some)
            .ok_or_else(|| io::ErrorKind::InvalidData.into());
    }
    // Fresh objects already have a digest from the verified staged copy.
    // Keep the final stamp so the catalog transaction can reject later changes.
    Ok(Some(Stamp::from(output.metadata().await?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    struct Directory(PathBuf);

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn batch_stats_preserve_order_and_recheck_size_and_file_type() {
        let directory =
            Directory(std::env::temp_dir().join(format!("ab-track-{}", Uuid::new_v4())));
        let dir = &directory.0;
        fs::create_dir(dir).unwrap();
        fs::create_dir(dir.join("tracks")).unwrap();
        let hashes: Vec<_> = (0_u32..260)
            .map(|i| Sha256::digest(i.to_be_bytes()))
            .collect();
        let tracks = || hashes.iter().map(|hash| (hash.as_slice(), 4));
        for (hash, size) in tracks() {
            fs::write(path(dir, hash, size), [0; 4]).unwrap();
        }
        assert_eq!(first_missing(dir, tracks()).await.unwrap(), None);
        let (first, last) = (hashes[128].as_slice(), hashes[259].as_slice());
        fs::remove_file(path(dir, last, 4)).unwrap();
        fs::write(path(dir, first, 4), [0; 3]).unwrap();
        assert_eq!(
            first_missing(dir, tracks()).await.unwrap(),
            Some((first, 4))
        );
        fs::remove_file(path(dir, first, 4)).unwrap();
        std::os::unix::fs::symlink(path(dir, &hashes[0], 4), path(dir, first, 4)).unwrap();
        assert_eq!(
            first_missing(dir, tracks()).await.unwrap(),
            Some((first, 4))
        );
        fs::remove_file(path(dir, first, 4)).unwrap();
        fs::write(path(dir, first, 4), [0; 4]).unwrap();
        assert_eq!(first_missing(dir, tracks()).await.unwrap(), Some((last, 4)));
    }

    #[tokio::test]
    async fn repairing_a_missing_object_does_not_double_charge_a_full_store() {
        let directory =
            Directory(std::env::temp_dir().join(format!("ab-track-{}", Uuid::new_v4())));
        let store = directory.0.join("tracks");
        fs::create_dir_all(&store).unwrap();
        // Simulate a lost pair of objects covered by a pre-upgrade journal.
        fs::write(
            store.join(".quota.json"),
            br#"{"bytes":32,"objects":2,"pending":false}"#,
        )
        .unwrap();
        let (_send, stop) = watch::channel(false);
        for n in 1..=2 {
            let hash = Sha256::digest([n; 16]);
            let dest = path(&directory.0, &hash, 16);
            let stamp = publish(
                Snapshot {
                    destination: dest.clone(),
                    hash: &hash,
                    size: 16,
                    budget: Budget {
                        bytes: 32,
                        objects: 2,
                    },
                    attempt: "repair",
                    timeout: Duration::from_secs(2),
                    verify_existing: false,
                },
                io::Cursor::new([n; 16]),
                stop.clone(),
                async || {
                    Ok(object_claims::Pin {
                        referenced: true,
                        faulted: true,
                        installed: Some(true),
                        recheck_required: false,
                    })
                },
                async |_| panic!("already reported"),
                async |_| panic!("repair must fit without evicting another object"),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(matches_stamp(&dest, &stamp));
        }
        let usage = Usage::read(&store).await.unwrap();
        assert_eq!((usage.objects, usage.bytes, usage.pending), (2, 32, false));
        assert!(usage.with_addition(1, 32, 2).is_err());
    }

    #[tokio::test]
    async fn concurrent_quota_stays_bounded_and_pending_usage_recovers() {
        let directory =
            Directory(std::env::temp_dir().join(format!("ab-track-{}", Uuid::new_v4())));
        let dir = &directory.0;
        fs::create_dir(dir).unwrap();
        fs::create_dir(dir.join("tracks")).unwrap();
        fs::write(dir.join("one"), [1; 16]).unwrap();
        fs::write(dir.join("two"), [2; 16]).unwrap();
        let one = Sha256::digest([1; 16]);
        let two = Sha256::digest([2; 16]);
        let sources = || {
            (
                File::open(dir.join("one")).unwrap(),
                File::open(dir.join("two")).unwrap(),
            )
        };
        let publish_track = |source, hash, bytes, objects, stop| {
            publish(
                Snapshot {
                    destination: path(dir, hash, 16),
                    hash,
                    size: 16,
                    budget: Budget { bytes, objects },
                    attempt: "test",
                    timeout: Duration::from_secs(2),
                    verify_existing: false,
                },
                tokio::fs::File::from_std(source),
                stop,
                async || {
                    Ok(object_claims::Pin {
                        referenced: false,
                        faulted: false,
                        installed: Some(false),
                        recheck_required: false,
                    })
                },
                async |_| Ok(()),
                async |_| Ok(()),
            )
        };
        let (_send, stop) = watch::channel(false);
        let (a, b) = sources();
        let (first, second) = tokio::join!(
            publish_track(a, &one, 16, 100, stop.clone()),
            publish_track(b, &two, 16, 100, stop.clone()),
        );
        assert_ne!(first.is_ok(), second.is_ok());
        let (retained, missing, name) = if first.is_ok() {
            (&one, &two, "two")
        } else {
            (&two, &one, "one")
        };
        let existing = path(dir, retained, 16);
        assert!(available(&existing, 16).await);
        assert!(!available(&path(dir, missing, 16), 16).await);

        let store = dir.join("tracks");
        // Crash before final accounting with a stale scratch file. One
        // successful publication must reconstruct and preserve the old count.
        Usage {
            bytes: 48,
            objects: 9,
            pending: true,
            ..Usage::default()
        }
        .save(&store)
        .unwrap();
        fs::write(store.join(".copy.tmp"), [0; 20]).unwrap();
        publish_track(
            File::open(dir.join(name)).unwrap(),
            missing,
            32,
            2,
            stop.clone(),
        )
        .await
        .unwrap();
        let usage = Usage::read(&store).await.unwrap();
        assert_eq!((usage.objects, usage.bytes, usage.pending), (2, 32, false));
        assert!(!store.join(".copy.tmp").exists());
        assert!(available(&existing, 16).await);
        assert!(available(&path(dir, missing, 16), 16).await);

        let other = Sha256::digest([3; 16]);
        let (sender, cancelled) = watch::channel(true);
        assert_eq!(
            publish_track(
                File::open(dir.join("one")).unwrap(),
                &other,
                64,
                4,
                cancelled
            )
            .await
            .unwrap_err()
            .kind(),
            io::ErrorKind::Interrupted,
        );
        drop(sender);
        assert!(!path(dir, &other, 16).exists() && !store.join(".copy.tmp").exists());
    }
}
