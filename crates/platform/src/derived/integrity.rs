//! Bounded on-read verification of published, immutable derived files.
use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, OpenOptions},
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};
use tokio::sync::watch;
use uuid::Uuid;

use crate::scan::files::Stamp;

const MAX_ACTIVE: usize = 2;
// Baseline capacity for concurrent streams. A larger published archive
// can reserve a working set for its own verification interval below.
const MEMO_SLOTS: usize = 16_384;
const MAX_FILE_BYTES: u64 = crate::pg::catalog::MAX_SAFE as u64;
const BUFFER_BYTES: usize = 128 * 1024;
const WAIT: Duration = Duration::from_millis(750);
const HASH_DEADLINE: Duration = Duration::from_secs(120);
const RECHECK: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Check {
    Valid,
    Unavailable,
    Pending,
}

#[derive(Clone, Eq, PartialEq)]
struct Key {
    file: Uuid,
    stamp: Stamp,
    digest: [u8; 32],
}

struct Memo {
    key: Key,
    result: Check,
    checked: Instant,
}

struct Flight {
    key: Key,
    result: watch::Receiver<Option<Check>>,
}

#[derive(Default)]
struct State {
    memo: HashMap<Uuid, Memo>,
    checked: BTreeSet<(Instant, Uuid)>,
    active: HashMap<Uuid, Flight>,
    archive: Option<(Instant, usize)>,
}

impl State {
    fn cached(&self, key: &Key) -> Option<Check> {
        self.memo
            .get(&key.file)
            .filter(|entry| entry.key == *key && entry.checked.elapsed() < RECHECK)
            .map(|entry| entry.result)
    }

    fn remember(&mut self, key: Key, result: Check) {
        if result == Check::Pending {
            return;
        }
        let file = key.file;
        let checked = Instant::now();
        if let Some(old) = self.memo.insert(
            file,
            Memo {
                key,
                result,
                checked,
            },
        ) {
            self.checked.remove(&(old.checked, file));
        }
        self.checked.insert((checked, file));
        // A hit never extends the verification interval.
        let capacity = self
            .archive
            .filter(|(at, _)| at.elapsed() < RECHECK)
            .map_or(MEMO_SLOTS, |(_, files)| MEMO_SLOTS.saturating_add(files));
        while self.memo.len() > capacity
            || self
                .checked
                .first()
                .is_some_and(|(at, _)| at.elapsed() >= RECHECK)
        {
            let Some((_, oldest)) = self.checked.pop_first() else {
                break;
            };
            self.memo.remove(&oldest);
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Verifier(Arc<Mutex<State>>);

enum Lookup {
    Known(Check),
    Joined(watch::Receiver<Option<Check>>),
    New(Reservation),
}

struct Reservation {
    notify: watch::Sender<Option<Check>>,
    active: usize,
}

impl Verifier {
    /// A full pass must not evict the beginning of the same archive before
    /// a retry can finish. This is a size hint, not a preallocation. Only
    /// actual verification results consume slots, and hits never extend TTL.
    pub(crate) fn note_archive(&self, files: usize) {
        let mut state = self.0.lock().unwrap();
        if state
            .archive
            .is_none_or(|(at, previous)| at.elapsed() >= RECHECK || previous <= files)
        {
            state.archive = Some((Instant::now(), files));
        }
    }

    /// Batch metadata reads and cold hashes on one blocking thread. Share the
    /// same reservations as playback. On contention, a slow page or any fault,
    /// the caller uses the per-file path to wait or report the affected file.
    pub(crate) async fn verified_page<'a>(
        &self,
        media: &Path,
        files: impl Iterator<Item = (Uuid, i64, &'a [u8])>,
    ) -> bool {
        let page: Option<Vec<_>> = files
            .map(|(file, size, digest)| {
                Some((
                    file,
                    u64::try_from(size).ok()?,
                    <[u8; 32]>::try_from(digest).ok()?,
                ))
            })
            .collect();
        let Some(page) = page else {
            return false;
        };
        let media = media.to_owned();
        let verifier = self.clone();
        let started = Instant::now();
        let task = tokio::task::spawn_blocking(move || {
            page.into_iter().all(|(file, size, digest)| {
                if started.elapsed() >= WAIT || !(1..=MAX_FILE_BYTES).contains(&size) {
                    return false;
                }
                let path = super::object_path(&media, file);
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    return false;
                };
                if !meta.is_file() || meta.len() != size {
                    return false;
                }
                let key = Key {
                    file,
                    stamp: Stamp::from(meta),
                    digest,
                };
                match verifier.lookup(&key) {
                    Lookup::Known(Check::Valid) => true,
                    Lookup::New(job) => verifier.finish(&path, key, job) == Check::Valid,
                    _ => false,
                }
            })
        });
        matches!(tokio::time::timeout(WAIT, task).await, Ok(Ok(true)))
    }

    pub(crate) async fn check(&self, path: &Path, file: Uuid, size: i64, digest: &[u8]) -> Check {
        let (Ok(size), Ok(digest)) = (u64::try_from(size), <[u8; 32]>::try_from(digest)) else {
            return Check::Unavailable;
        };
        if !(1..=MAX_FILE_BYTES).contains(&size) {
            return Check::Unavailable;
        }
        let stamp = match tokio::fs::symlink_metadata(path).await {
            Ok(meta) if meta.is_file() && meta.len() == size => Stamp::from(meta),
            Ok(_) => return Check::Unavailable,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Check::Unavailable,
            Err(_) => return Check::Pending,
        };
        let key = Key {
            file,
            stamp,
            digest,
        };
        let mut finished = match self.lookup(&key) {
            Lookup::Known(result) => return result,
            Lookup::Joined(finished) => finished,
            Lookup::New(job) => {
                let finished = job.notify.subscribe();
                let (verifier, path, key) = (self.clone(), path.to_owned(), key.clone());
                // Keep the reservation until the actual read finishes, even
                // if the HTTP request is cancelled while waiting for it.
                tokio::task::spawn_blocking(move || verifier.finish(&path, key, job));
                finished
            }
        };
        let result = tokio::time::timeout(WAIT, finished.wait_for(Option::is_some))
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|value| *value)
            .unwrap_or(Check::Pending);
        if result == Check::Pending {
            return result;
        }
        if tokio::fs::symlink_metadata(path)
            .await
            .is_ok_and(|meta| meta.is_file() && Stamp::from(meta) == key.stamp)
        {
            result
        } else {
            Check::Pending
        }
    }

    fn lookup(&self, key: &Key) -> Lookup {
        let mut state = self.0.lock().unwrap();
        if let Some(checked) = state.cached(key) {
            return Lookup::Known(checked);
        }
        if let Some(active) = state.active.get(&key.file) {
            return if active.key == *key {
                Lookup::Joined(active.result.clone())
            } else {
                Lookup::Known(Check::Pending)
            };
        }
        if state.active.len() == MAX_ACTIVE {
            return Lookup::Known(Check::Pending);
        }
        let (notify, result) = watch::channel(None);
        state.active.insert(
            key.file,
            Flight {
                key: key.clone(),
                result,
            },
        );
        Lookup::New(Reservation {
            notify,
            active: state.active.len(),
        })
    }

    fn finish(&self, path: &Path, key: Key, job: Reservation) -> Check {
        let file = key.file;
        let size = key.stamp.size();
        let checked = verify(path, &key, size).unwrap_or(Check::Pending);
        let mut state = self.0.lock().unwrap();
        state.active.remove(&file);
        state.remember(key, checked);
        drop(state);
        tracing::info!(event="derived_integrity_checked", file_id=%file, active_at_start=job.active,
            bytes=size, outcome=?checked);
        job.notify.send_replace(Some(checked));
        checked
    }
}

fn verify(path: &Path, key: &Key, size: u64) -> io::Result<Check> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || Stamp::from(meta) != key.stamp {
        return Ok(Check::Pending);
    }
    let started = Instant::now();
    let mut digest = Sha256::new();
    let mut remaining = size;
    let deadline = HASH_DEADLINE + Duration::from_secs(size / (8 * 1024 * 1024));
    let mut buffer = vec![0; size.min(BUFFER_BYTES as u64) as usize];
    while remaining != 0 {
        if started.elapsed() >= deadline {
            return Ok(Check::Pending);
        }
        let len = remaining.min(BUFFER_BYTES as u64) as usize;
        let count = file.read(&mut buffer[..len])?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
        remaining -= count as u64;
    }
    if Stamp::from(file.metadata()?) != key.stamp
        || !fs::symlink_metadata(path)
            .is_ok_and(|meta| meta.is_file() && Stamp::from(meta) == key.stamp)
    {
        return Ok(Check::Pending);
    }
    Ok(
        if remaining == 0 && digest.finalize().as_slice() == key.digest {
            Check::Valid
        } else {
            Check::Unavailable
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn archive_and_stream_use_the_same_reservation_and_recheck_replacements() {
        let verifier = Verifier::default();
        let id = Uuid::new_v4();
        let media = std::env::temp_dir().join(format!("ab-archive-{id}"));
        let path = crate::derived::object_path(&media, id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"good").unwrap();
        let digest: [u8; 32] = Sha256::digest(b"good").into();
        let stamp = Stamp::from(fs::metadata(&path).unwrap());
        let key = Key {
            file: id,
            stamp,
            digest,
        };
        let page = || verifier.verified_page(&media, [(id, 4, digest.as_slice())].into_iter());
        let Lookup::New(job) = verifier.lookup(&key) else {
            panic!("first caller must own the check")
        };
        assert!(!page().await);
        let Lookup::Joined(mut joined) = verifier.lookup(&key) else {
            panic!("a second reader must reuse the same check")
        };
        assert_eq!(verifier.finish(&path, key, job), Check::Valid);
        joined.changed().await.unwrap();
        assert_eq!(*joined.borrow(), Some(Check::Valid));
        assert!(page().await);
        let replacement = media.join("new");
        fs::write(&replacement, b"same").unwrap();
        fs::rename(&replacement, &path).unwrap();
        assert!(!page().await);
        assert_eq!(
            verifier.check(&path, id, 4, &digest).await,
            Check::Unavailable
        );
        fs::write(&replacement, b"good").unwrap();
        fs::rename(&replacement, &path).unwrap();
        assert!(page().await);
        assert!(verifier.0.lock().unwrap().active.is_empty());
        fs::remove_dir_all(&media).unwrap();
    }

    #[test]
    fn long_archives_share_low_id_bits_without_discarding_live_results() {
        let mut state = State::default();
        let stamp = Stamp::from(fs::metadata(std::env::current_exe().unwrap()).unwrap());
        let key = |n: usize| Key {
            file: Uuid::from_u128((n as u128) << 16),
            stamp: stamp.clone(),
            digest: [0; 32],
        };
        for n in 0..MEMO_SLOTS {
            state.remember(key(n), Check::Valid);
        }
        assert!((0..MEMO_SLOTS).all(|n| state.cached(&key(n)) == Some(Check::Valid)));
        state.remember(key(0), Check::Unavailable);
        state.remember(key(MEMO_SLOTS), Check::Valid);
        assert_eq!(state.cached(&key(0)), Some(Check::Unavailable));
        assert_eq!(state.cached(&key(1)), None);
        assert_eq!(state.memo.len(), MEMO_SLOTS);
        assert_eq!(state.checked.len(), MEMO_SLOTS);
        let different = Key {
            digest: [1; 32],
            ..key(2)
        };
        state.remember(different.clone(), Check::Pending);
        assert_eq!(state.cached(&different), None);
        let entry = state.memo.get_mut(&key(2).file).unwrap();
        entry.checked -= RECHECK;
        assert_eq!(state.cached(&key(2)), None);
    }

    #[test]
    fn a_full_verifier_joins_existing_checks_and_refuses_new_work() {
        let verifier = Verifier::default();
        let path = std::env::current_exe().unwrap();
        let mut keys = (0..=MAX_ACTIVE).map(|id| Key {
            file: Uuid::from_u128(id as u128),
            stamp: Stamp::from(fs::metadata(&path).unwrap()),
            digest: [0; 32],
        });
        let active = keys.by_ref().take(MAX_ACTIVE).collect::<Vec<_>>();
        let refused = keys.next().unwrap();
        for key in &active {
            let (_, result) = watch::channel(None);
            verifier.0.lock().unwrap().active.insert(
                key.file,
                Flight {
                    key: key.clone(),
                    result,
                },
            );
        }
        assert!(matches!(verifier.lookup(&active[0]), Lookup::Joined(_)));
        assert!(matches!(
            verifier.lookup(&refused),
            Lookup::Known(Check::Pending)
        ));
        assert_eq!(verifier.0.lock().unwrap().active.len(), MAX_ACTIVE);
    }
}
