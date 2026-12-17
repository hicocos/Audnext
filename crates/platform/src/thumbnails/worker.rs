//! Warm the cache independently of scan leases and API requests. A wakeup
//! is only a hint. The catalog remains authoritative after a crash or upgrade.
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    time::Duration,
};

use tokio::{
    sync::{Notify, watch},
    time::{Instant, sleep},
};
use uuid::Uuid;

use super::{Bundle, Source, VERSION, WIDTHS};
use crate::{config::number, http::Runtime, pg, scan};

static REFRESH: Notify = Notify::const_new();
const VERIFY_INTERVAL: Duration = Duration::from_secs(24 * 3600);
const TEMP: &str = ".building-v1";

pub(crate) fn refresh() {
    REFRESH.notify_one();
}

pub(crate) async fn run(runtime: Runtime, mut stop: watch::Receiver<bool>) -> anyhow::Result<()> {
    let limit = u64::from(number("AB_THUMBNAIL_CACHE_MIB", 8192, 0, u32::MAX)?) * 1024 * 1024;
    let limit = if limit == 0 { u64::MAX } else { limit };
    let mut verify_at = Instant::now();
    while !*stop.borrow() {
        let delay = if runtime.worker_ready() {
            let verify = Instant::now() >= verify_at;
            match reconcile(&runtime, limit, verify).await {
                Ok(Some(stats)) => {
                    if verify {
                        verify_at = Instant::now() + VERIFY_INTERVAL;
                    }
                    tracing::info!(
                        event = "thumbnail_cache_reconciled",
                        created = stats.created,
                        reused = stats.reused,
                        removed = stats.removed,
                        skipped = stats.skipped,
                        failed = stats.failed,
                        bytes = stats.bytes
                    );
                    verify_at.saturating_duration_since(Instant::now())
                }
                Ok(None) => Duration::from_secs(5),
                Err(cause) => {
                    tracing::warn!(event = "thumbnail_cache_unavailable", cause);
                    Duration::from_secs(60)
                }
            }
        } else {
            Duration::from_millis(500)
        };
        tokio::select! {
            _ = stop.changed() => break,
            _ = REFRESH.notified() => {},
            _ = sleep(delay) => {},
        }
    }
    Ok(())
}

type Covers = BTreeMap<String, Source>;

async fn reconcile(
    runtime: &Runtime,
    limit: u64,
    verify: bool,
) -> Result<Option<Stats>, &'static str> {
    let media = scan::media_dir();
    let dir = media.join("thumbnails");
    let lock = tokio::task::spawn_blocking(move || -> io::Result<_> {
        if let Err(e) = fs::create_dir(&dir)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e);
        }
        let handle = scan::files::absolute(&dir)?;
        match handle.try_lock() {
            Ok(()) => Ok(Some(handle)),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(e)) => Err(e),
        }
    })
    .await
    .map_err(|_| "lock")?
    .map_err(|_| "directory")?;
    let Some(lock) = lock else { return Ok(None) };

    // Release the connection between pages. No decoding or file I/O holds
    // a database connection. Never prune from a partial or failed enumeration.
    let mut active = Covers::new();
    let mut after: Option<Uuid> = None;
    loop {
        if !runtime.worker_ready() {
            return Ok(None);
        }
        let mut conn = runtime.pg().acquire().await.map_err(|e| e.category())?;
        let rows: Vec<(Uuid, Vec<u8>, i32, String)> = sqlx::query_as(
            "SELECT i.item_id,c.sha256,c.size_bytes,c.extension
             FROM catalog_items i JOIN media_covers c ON c.cover_id=i.cover_id
             WHERE NOT i.hidden AND ($1::uuid IS NULL OR i.item_id>$1)
             ORDER BY i.item_id LIMIT 512",
        )
        .bind(after)
        .persistent(false)
        .fetch_all(&mut *conn)
        .await
        .map_err(|_| "catalog")?;
        drop(conn);
        let last = rows.len() < 512;
        for (id, hash, size, ext) in rows {
            after = Some(id);
            if let Some(source) = Source::new(&hash, size.into(), &ext) {
                active.insert(source.cache_name(), source);
            }
        }
        if last {
            break;
        }
    }

    let runtime = runtime.clone();
    tokio::task::spawn_blocking(move || {
        let _lock = lock;
        maintain(&media, active, limit, verify, || runtime.worker_ready())
    })
    .await
    .map_err(|_| "maintenance")?
    .map_err(|error| match error.kind() {
        io::ErrorKind::StorageFull => "no_space",
        io::ErrorKind::PermissionDenied => "permissions",
        _ => "storage",
    })
}

#[derive(Default)]
struct Stats {
    created: usize,
    reused: usize,
    removed: usize,
    skipped: usize,
    failed: usize,
    bytes: u64,
}

fn managed(name: &str) -> bool {
    let Some((hash, rest)) = name.split_once('.') else {
        return false;
    };
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && rest
            .split_once('.')
            .is_some_and(|(format, version)| matches!(format, "jpg" | "png") && version == VERSION)
}

fn maintain(
    media: &Path,
    mut active: Covers,
    limit: u64,
    verify: bool,
    ready: impl Fn() -> bool,
) -> io::Result<Option<Stats>> {
    let dir = media.join("thumbnails");
    let mut stats = Stats::default();
    // The directory lock serializes all writers, including other workers.
    // Leave unknown files, symlinks and every non-cache directory untouched.
    for entry in fs::read_dir(&dir)? {
        if !ready() {
            return Ok(None);
        }
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !entry.file_type()?.is_file() {
            if active.remove(&name).is_some() {
                stats.failed += 1;
            }
            continue;
        }
        if name == TEMP {
            fs::remove_file(entry.path())?;
            continue;
        }
        if !managed(&name) {
            continue;
        }
        if let Some(&source) = active.get(&name) {
            let bytes = entry.metadata()?.len();
            if bytes > limit.saturating_sub(stats.bytes) {
                active.remove(&name);
                stats.skipped += 1;
            } else if let Ok(bundle) = Bundle::open(media, source)
                && (!verify
                    || (0..WIDTHS.len())
                        .all(|i| bundle.len(i) == 0 || bundle.read(media, i).is_ok()))
            {
                active.remove(&name);
                stats.bytes += bytes;
                stats.reused += 1;
                continue;
            }
        }
        fs::remove_file(entry.path())?;
        stats.removed += 1;
    }

    let mut missing = active.into_values();
    while let Some(source) = missing.next() {
        if !ready() {
            return Ok(None);
        }
        if limit.saturating_sub(stats.bytes) < super::HEADER as u64 {
            stats.skipped += missing.len() + 1;
            break;
        }
        let Ok(data) = source.encode(media) else {
            stats.failed += 1;
            continue;
        };
        let bytes = data.len() as u64;
        if bytes > limit {
            stats.skipped += 1;
            continue;
        }
        if bytes > limit.saturating_sub(stats.bytes) {
            // A nearly full cache should not trigger a pointless re-encode
            // of every uncached book after each catalog change.
            stats.skipped += missing.len() + 1;
            break;
        }
        let space = pg::operations::filesystem_usage(&dir)?;
        if !crate::derived::cache::storage_fits(&space, bytes, 1) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        if !ready() {
            return Ok(None);
        }
        publish(&dir, &source.cached(media), &data)?;
        stats.created += 1;
        stats.bytes += bytes;
    }
    Ok(Some(stats))
}

fn publish(dir: &Path, path: &Path, data: &[u8]) -> io::Result<()> {
    let temp = dir.join(TEMP);
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o644)
        .open(&temp)?;
    // A crash may lose a disposable entry. Readers can never open a partial
    // write, and verify both the index and the selected payload on use.
    let result = file.write_all(data).and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};
    use sha2::{Digest, Sha256};
    use std::{io::Cursor, os::unix::fs::symlink, path::PathBuf};

    struct Fixture(PathBuf);

    impl Fixture {
        fn create() -> Self {
            let media = std::env::temp_dir().join(format!("ab-variants-{}", Uuid::new_v4()));
            fs::create_dir_all(media.join("covers")).unwrap();
            fs::create_dir(media.join("thumbnails")).unwrap();
            Self(media)
        }

        fn png(&self, width: u32, height: u32) -> Source {
            let mut encoded = Cursor::new(Vec::new());
            RgbaImage::from_pixel(width, height, Rgba([40, 80, 160, 122]))
                .write_to(&mut encoded, ImageFormat::Png)
                .unwrap();
            let data = encoded.into_inner();
            let source = Source::new(&Sha256::digest(&data), data.len() as i64, "png").unwrap();
            fs::write(source.original(&self.0), data).unwrap();
            source
        }

        fn maintain(&self, sources: &[Source], limit: u64) -> Stats {
            let entries = sources.iter().map(|&s| (s.cache_name(), s)).collect();
            maintain(&self.0, entries, limit, true, || true)
                .unwrap()
                .unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn tall_transparent_picture_matches_live_renderer_and_reuses_original() {
        let tmp = Fixture::create();
        let source = tmp.png(180, 720);
        assert_eq!(tmp.maintain(&[source], u64::MAX).created, 1);
        let bundle = Bundle::open(&tmp.0, source).unwrap();
        for (index, width) in WIDTHS.into_iter().enumerate() {
            let body = bundle.read(&tmp.0, index).unwrap();
            assert_eq!(body, source.render(&tmp.0, width).unwrap());
            let image = image::load_from_memory(&body).unwrap().into_rgba8();
            assert_eq!(
                image.dimensions(),
                ((width / 2).min(180), (width * 2).min(720))
            );
            assert_eq!(image.get_pixel(0, 0)[3], 122);
            assert_eq!(bundle.len(index) == 0, width >= 360);
        }
    }

    #[test]
    fn partial_wrong_or_corrupt_index_is_not_trusted() {
        let tmp = Fixture::create();
        let one = tmp.png(160, 160);
        let two = tmp.png(161, 160);
        let target = one.cached(&tmp.0);
        let data = one.encode(&tmp.0).unwrap();
        fs::write(&target, &data[..data.len() - 1]).unwrap();
        assert!(Bundle::open(&tmp.0, one).is_err());
        fs::write(&target, two.encode(&tmp.0).unwrap()).unwrap();
        assert!(Bundle::open(&tmp.0, one).is_err());
        let mut damaged = data.clone();
        damaged[4] ^= 1;
        fs::write(&target, &damaged).unwrap();
        assert!(Bundle::open(&tmp.0, one).is_err());
        assert_eq!(tmp.maintain(&[one], u64::MAX).created, 1);
        assert_eq!(fs::read(target).unwrap(), data);
        assert_eq!(tmp.maintain(&[one], u64::MAX).reused, 1);
    }

    #[test]
    fn quota_cleanup_and_cancel_are_confined_to_owned_cache_files() {
        let tmp = Fixture::create();
        let source = tmp.png(90, 100);
        let second = tmp.png(90, 101);
        let dir = tmp.0.join("thumbnails");
        let bytes = super::super::HEADER as u64;
        fs::write(dir.join(TEMP), "interrupted").unwrap();
        fs::write(dir.join("keep"), "operator").unwrap();
        symlink(dir.join("keep"), second.cached(&tmp.0)).unwrap();
        let stats = tmp.maintain(&[source, second], bytes);
        assert_eq!((stats.created, stats.failed, stats.bytes), (1, 1, bytes));
        assert!(!dir.join(TEMP).exists());
        assert!(second.cached(&tmp.0).is_symlink());
        assert!(Bundle::open(&tmp.0, second).is_err());
        assert!(
            maintain(&tmp.0, Covers::new(), bytes, true, || false)
                .unwrap()
                .is_none()
        );
        assert!(source.cached(&tmp.0).is_file());
        let lower = tmp.maintain(&[source], bytes - 1);
        assert_eq!((lower.removed, lower.skipped, lower.bytes), (1, 1, 0));
        assert!(source.original(&tmp.0).is_file());
        assert_eq!(fs::read_to_string(dir.join("keep")).unwrap(), "operator");
        fs::remove_file(second.cached(&tmp.0)).unwrap();
        let stats = tmp.maintain(&[source, second], bytes);
        assert_eq!((stats.created, stats.skipped, stats.bytes), (1, 1, bytes));
        assert_eq!(tmp.maintain(&[], u64::MAX).removed, 1);
    }
}
