//! Bounded on-read verification of published, immutable derived files.
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};
use tokio::sync::watch;
use uuid::Uuid;

use crate::scan::files::Stamp;

const MAX_ACTIVE: usize = 2;
const MEMO_SLOTS: usize = 4096;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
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

struct State {
    memo: Box<[Option<Memo>]>,
    active: HashMap<Uuid, Flight>,
}

pub(crate) struct Verifier(Arc<Mutex<State>>);

impl Default for Verifier {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State {
            memo: (0..MEMO_SLOTS).map(|_| None).collect(),
            active: HashMap::new(),
        })))
    }
}

impl Verifier {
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
        let mut finished = match self.start_or_join(path, key.clone(), size) {
            Ok(finished) => finished,
            Err(result) => return result,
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

    fn start_or_join(
        &self,
        path: &Path,
        key: Key,
        size: u64,
    ) -> Result<watch::Receiver<Option<Check>>, Check> {
        let mut state = self.0.lock().unwrap();
        if let Some(entry) = &state.memo[slot(key.file)]
            && entry.key == key
            && entry.checked.elapsed() < RECHECK
        {
            return Err(entry.result);
        }
        if let Some(active) = state.active.get(&key.file) {
            return (active.key == key)
                .then(|| active.result.clone())
                .ok_or(Check::Pending);
        }
        if state.active.len() == MAX_ACTIVE {
            return Err(Check::Pending);
        }
        let (notify, result) = watch::channel(None);
        let file = key.file;
        state.active.insert(
            file,
            Flight {
                key: key.clone(),
                result: result.clone(),
            },
        );
        let active = state.active.len();
        let state = self.0.clone();
        let path = path.to_owned();
        // Keep the reservation until the actual read finishes, even if its HTTP
        // request times out. A later request joins the read or uses its result.
        tokio::task::spawn_blocking(move || {
            let checked = verify(path, &key, size).unwrap_or(Check::Pending);
            let mut state = state.lock().unwrap();
            state.active.remove(&file);
            if checked != Check::Pending {
                state.memo[slot(file)] = Some(Memo {
                    key,
                    result: checked,
                    checked: Instant::now(),
                });
            }
            tracing::info!(event="derived_integrity_checked", file_id=%file, active_at_start=active,
                bytes=size, outcome=?checked);
            notify.send_replace(Some(checked));
        });
        Ok(result)
    }
}

fn slot(file: Uuid) -> usize {
    (file.as_u128() % MEMO_SLOTS as u128) as usize
}

fn verify(path: PathBuf, key: &Key, size: u64) -> io::Result<Check> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || Stamp::from(meta) != key.stamp {
        return Ok(Check::Pending);
    }
    let started = Instant::now();
    let mut digest = Sha256::new();
    let mut remaining = size;
    let mut buffer = vec![0; BUFFER_BYTES];
    while remaining != 0 {
        if started.elapsed() >= HASH_DEADLINE {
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
        assert!(verifier.start_or_join(&path, active[0].clone(), 1).is_ok());
        assert_eq!(
            verifier.start_or_join(&path, refused, 1).err(),
            Some(Check::Pending)
        );
        assert_eq!(verifier.0.lock().unwrap().active.len(), MAX_ACTIVE);
    }
}
