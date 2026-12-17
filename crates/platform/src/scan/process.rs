//! Linux probe supervision. The supervisor owns the slot until its process tree is empty.
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            fs::{FileExt, OpenOptionsExt},
            net::UnixStream,
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use uuid::Uuid;

const JOB_SLOT_COUNT: i16 = 96;
const SCAN_SLOT_COUNT: i16 = 32;
pub(super) const IMPORT_SLOT: i16 = 2 * JOB_SLOT_COUNT - SCAN_SLOT_COUNT + 1;
// Existing job, validation and import slot numbers remain stable. Each
// additional concurrent probe gets its own supervised process group and lock.
pub(super) const MAX_PROBES: u32 = 8;
const SLOT_COUNT: i16 = IMPORT_SLOT + (MAX_PROBES as i16 - 1) * SCAN_SLOT_COUNT;

pub(super) fn scan_slot(slot: i16, lane: usize) -> i16 {
    debug_assert!((1..=SCAN_SLOT_COUNT).contains(&slot) && lane < MAX_PROBES as usize);
    if lane == 0 {
        slot
    } else {
        IMPORT_SLOT + (lane as i16 - 1) * SCAN_SLOT_COUNT + slot
    }
}

pub(crate) fn validation_slot(slot: i16) -> i16 {
    debug_assert!((SCAN_SLOT_COUNT + 1..=JOB_SLOT_COUNT).contains(&slot));
    slot + JOB_SLOT_COUNT - SCAN_SLOT_COUNT
}
pub(crate) const OUTPUT_LIMIT: &str = "AB_SUPERVISOR_OUTPUT_LIMIT";
const HANDSHAKE_MS: u64 = 2_000;
const MEDIA_ADDRESS_SPACE: libc::rlim_t = 1024 * 1024 * 1024;
pub(crate) const TIMED_OUT: i32 = 124;
pub(crate) const STOPPED: i32 = 125;
const SUPERVISOR_ERROR: i32 = 126;
static SIGNALLED: AtomicBool = AtomicBool::new(false);

fn directory(media: &Path) -> PathBuf {
    media.join("tracks/.probe-slots")
}

fn slot_file(media: &Path, slot: i16) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(directory(media).join(slot.to_string()))
}

pub fn prepare(media: &Path) -> io::Result<Uuid> {
    let dir = directory(media);
    fs::create_dir_all(&dir)?;
    let id_file = dir.join("id");
    if !id_file.exists() {
        let id = Uuid::new_v4().to_string();
        let temp = dir.join(&id);
        fs::write(&temp, &id)?;
        let result = fs::hard_link(&temp, &id_file);
        fs::remove_file(temp)?;
        match result {
            Ok(()) => File::open(&dir)?.sync_all()?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    for slot in 1..=SLOT_COUNT {
        let path = dir.join(slot.to_string());
        if !path.exists() {
            let temp = dir.join(Uuid::new_v4().to_string());
            fs::write(&temp, b"0")?;
            let result = fs::hard_link(&temp, path);
            fs::remove_file(temp)?;
            match result {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }
    File::open(&dir)?.sync_all()?;
    parse_id(&crate::local_file::read(&id_file, 128)?)
}

fn parse_id(bytes: &[u8]) -> io::Result<Uuid> {
    std::str::from_utf8(bytes)
        .map_err(io::Error::other)?
        .parse()
        .map_err(io::Error::other)
}

/// Reopen the marker by path on each probe. A running process can outlive
/// the mount it prepared, even if the replacement has the same directories.
pub(crate) async fn volume_matches(media: &Path, expected: Uuid) -> bool {
    crate::local_file::read_async(directory(media).join("id"), 128)
        .await
        .and_then(|bytes| parse_id(&bytes))
        .is_ok_and(|id| id == expected)
}

pub fn try_slot(media: &Path, slot: i16) -> io::Result<Option<File>> {
    let file = slot_file(media, slot)?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let err = io::Error::last_os_error();
        return if err.kind() == io::ErrorKind::WouldBlock {
            Ok(None)
        } else {
            Err(err)
        };
    }
    let mut dirty = [0];
    file.read_exact_at(&mut dirty, 0)?;
    // A force-killed supervisor leaves this byte set. Its lock closing is
    // insufficient proof, so fail closed until the operator verifies cleanup.
    Ok((dirty == *b"0").then_some(file))
}

// Recovery must fence every process that could belong to the previous
// attempt, including after a restart with fewer parallel probes configured.
pub(crate) fn try_job_slots(media: &Path, slot: i16) -> io::Result<Option<Vec<File>>> {
    let mut locks = Vec::new();
    let count = if slot <= SCAN_SLOT_COUNT {
        MAX_PROBES as usize
    } else {
        2
    };
    for lane in 0..count {
        let id = if slot <= SCAN_SLOT_COUNT {
            scan_slot(slot, lane)
        } else if lane == 0 {
            slot
        } else {
            validation_slot(slot)
        };
        let Some(lock) = try_slot(media, id)? else {
            return Ok(None);
        };
        locks.push(lock);
    }
    Ok(Some(locks))
}

pub fn clock_ms() -> u64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut now) },
        0
    );
    now.tv_sec as u64 * 1000 + now.tv_nsec as u64 / 1_000_000
}

pub(crate) fn command(
    file: &File,
    media: &Path,
    slot: i16,
    program: &Path,
    arguments: &[&str],
    timeout: Duration,
    grace: Duration,
) -> io::Result<(tokio::process::Command, tokio::net::UnixStream)> {
    let (parent, child) = UnixStream::pair()?;
    parent.set_nonblocking(true)?;
    let socket = tokio::net::UnixStream::from_std(parent)?;
    let fd = file.as_raw_fd();
    let mut command = Command::new("/proc/self/exe");
    command
        .env_remove(OUTPUT_LIMIT)
        .arg("--probe-supervisor")
        .arg(media)
        .arg(slot.to_string())
        .arg(timeout.as_millis().to_string())
        .arg(grace.as_millis().to_string())
        .arg(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    unsafe {
        command.pre_exec(move || {
            let control = libc::fcntl(child.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10);
            if control < 0 {
                return Err(io::Error::last_os_error());
            }
            let result = if libc::dup2(fd, 3) < 0
                || libc::fcntl(3, libc::F_SETFD, 0) < 0
                || libc::dup2(control, 4) < 0
            {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            };
            libc::close(control);
            result
        });
    }
    Ok((command.into(), socket))
}

extern "C" fn stop_signal(_: libc::c_int) {
    SIGNALLED.store(true, Ordering::Relaxed);
}

// Each frame is one absolute CLOCK_BOOTTIME deadline, including zero to stop.
// Keep partial frames across polls. EOF also covers abrupt worker death.
#[derive(Default)]
struct Frame {
    bytes: [u8; 8],
    filled: usize,
}

impl Frame {
    fn read(&mut self, socket: &mut UnixStream, deadline: &mut u64) -> io::Result<()> {
        match socket.read(&mut self.bytes[self.filled..]) {
            Ok(0) => *deadline = 0,
            Ok(n) => {
                self.filled += n;
                if self.filled == self.bytes.len() {
                    *deadline = u64::from_ne_bytes(self.bytes);
                    self.filled = 0;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }
}

fn child_descriptor(child: &std::process::Child) -> Option<OwnedFd> {
    // The supervisor is the sole reaper. The PID cannot be reused until
    // this child has been waited on. Some container profiles forbid pidfds.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, child.id() as libc::pid_t, 0) };
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) })
}

fn wait_for_event(socket: &UnixStream, child: Option<&OwnedFd>) -> io::Result<()> {
    // Wake immediately for authorization, lease changes, EOF or tool exit.
    // The 10 ms cap preserves the original polling bound for process signals,
    // absolute deadlines, and kernels without pidfd_open support.
    let mut fds = [
        libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: child.map_or(-1, AsRawFd::as_raw_fd),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 10) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}

pub fn supervisor_cli() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new("--probe-supervisor")) {
        return None;
    }
    let result = supervise(args.collect());
    Some(match result {
        Ok(status) => status,
        Err(e) => {
            eprintln!("probe supervisor: {e}");
            SUPERVISOR_ERROR
        }
    })
}

fn supervise(args: Vec<OsString>) -> io::Result<i32> {
    let [media, slot, timeout, grace, executable, arguments @ ..] = args.as_slice() else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let number = |arg: &OsStr| -> io::Result<u64> {
        arg.to_string_lossy().parse().map_err(io::Error::other)
    };
    let slot = i16::try_from(number(slot)?).map_err(io::Error::other)?;
    let timeout = number(timeout)?;
    let grace = number(grace)?;
    // Only derived media lanes accept a duration-scaled deadline. Keep the
    // existing short upper bound for probes and imports.
    let max_timeout = if (SCAN_SLOT_COUNT + 1..IMPORT_SLOT).contains(&slot) {
        crate::pg::catalog::MAX_SAFE as u64
    } else {
        120_000
    };
    if !(1..=SLOT_COUNT).contains(&slot)
        || !(100..=max_timeout).contains(&timeout)
        || !(20..=2_000).contains(&grace)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if unsafe { libc::fcntl(4, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut socket = unsafe { UnixStream::from_raw_fd(4) };
    // The slot must be held before the worker validates its execution.
    // Send the authorization handshake only once the lock has been obtained.
    let Some(lock) = try_slot(Path::new(media), slot)? else {
        return Ok(STOPPED);
    };
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        libc::signal(
            libc::SIGTERM,
            stop_signal as *const () as libc::sighandler_t,
        );
        libc::signal(libc::SIGINT, stop_signal as *const () as libc::sighandler_t);
    }
    socket.write_all(b"L")?;
    socket.set_nonblocking(true)?;
    let handshake = clock_ms() + HANDSHAKE_MS;
    let mut frame = Frame::default();
    let mut deadline = u64::MAX;
    while deadline == u64::MAX && clock_ms() < handshake && !SIGNALLED.load(Ordering::Relaxed) {
        frame.read(&mut socket, &mut deadline)?;
        if deadline == u64::MAX {
            wait_for_event(&socket, None)?;
        }
    }
    if deadline == u64::MAX || deadline <= clock_ms() || SIGNALLED.load(Ordering::Relaxed) {
        return Ok(STOPPED);
    }

    lock.write_all_at(b"1", 0)?;
    let mut command = Command::new(executable);
    command
        .args(arguments)
        .process_group(0)
        .env_clear()
        .env("LC_ALL", "C")
        .envs(std::env::vars_os().filter(|(key, _)| {
            matches!(key.to_str(), Some("PATH" | "LD_LIBRARY_PATH" | "LD_PRELOAD"))
                // Local gates and fault adapters used by the Debian suites.
                || key.as_encoded_bytes().starts_with(b"AB_TEST_")
        }));
    let supervisor = unsafe { libc::getpid() };
    let output_limit = std::env::var(OUTPUT_LIMIT)
        .ok()
        .map(|value| value.parse::<libc::rlim_t>().map_err(io::Error::other))
        .transpose()?;
    unsafe {
        command.pre_exec(move || {
            let mut address_space = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::getrlimit(libc::RLIMIT_AS, &mut address_space) != 0 {
                return Err(io::Error::last_os_error());
            }
            address_space.rlim_cur = address_space.rlim_cur.min(MEDIA_ADDRESS_SPACE);
            address_space.rlim_max = address_space.rlim_max.min(MEDIA_ADDRESS_SPACE);
            if libc::setrlimit(libc::RLIMIT_AS, &address_space) != 0 {
                return Err(io::Error::last_os_error());
            }
            if let Some(maximum) = output_limit {
                let limit = libc::rlimit {
                    rlim_cur: maximum,
                    rlim_max: maximum,
                };
                if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != supervisor {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(())
        });
    }
    let result = (|| {
        let mut child = command.spawn()?;
        let descriptor = child_descriptor(&child);
        let limit = clock_ms() + timeout;
        loop {
            frame.read(&mut socket, &mut deadline)?;
            let now = clock_ms();
            if now >= deadline || SIGNALLED.load(Ordering::Relaxed) {
                break Ok(STOPPED);
            }
            if now >= limit {
                break Ok(TIMED_OUT);
            }
            if let Some(status) = child.try_wait()? {
                break Ok(status.code().unwrap_or(SUPERVISOR_ERROR));
            }
            wait_for_event(&socket, descriptor.as_ref())?;
        }
    })();
    reap_tree(grace)?;
    lock.write_all_at(b"0", 0)?;
    result
}

fn reap_tree(grace: u64) -> io::Result<()> {
    let force_at = clock_ms() + grace;
    loop {
        let result = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
        if result > 0 {
            continue;
        }
        if result < 0 {
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::ECHILD) => return Ok(()),
                Some(libc::EINTR) => continue,
                _ => return Err(error),
            }
        }
        // As each parent dies its children are adopted by this subreaper,
        // including descendants which created a new process group or session.
        let signal = if clock_ms() >= force_at {
            libc::SIGKILL
        } else {
            libc::SIGTERM
        };
        for pid in fs::read_to_string("/proc/thread-self/children")?.split_whitespace() {
            let pid = pid.parse::<libc::pid_t>().map_err(io::Error::other)?;
            if unsafe { libc::kill(pid, signal) } != 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(error);
                }
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_lanes_never_share_supervisor_locks() {
        let mut slots = std::collections::HashSet::new();
        for id in 1..=SCAN_SLOT_COUNT {
            for lane in 0..MAX_PROBES as usize {
                assert!(slots.insert(scan_slot(id, lane)));
            }
        }
        for id in SCAN_SLOT_COUNT + 1..=JOB_SLOT_COUNT {
            assert!(slots.insert(id));
            assert!(slots.insert(validation_slot(id)));
        }
        assert!(slots.insert(IMPORT_SLOT));
        assert_eq!(slots.len(), SLOT_COUNT as usize);
        assert!(slots.into_iter().all(|id| (1..=SLOT_COUNT).contains(&id)));
    }

    #[test]
    fn settlement_waits_for_all_lanes() {
        let dir = std::env::temp_dir().join(format!("ab-slots-{}", Uuid::new_v4()));
        prepare(&dir).unwrap();
        let lane = try_slot(&dir, scan_slot(1, 3)).unwrap().unwrap();
        assert!(try_job_slots(&dir, 1).unwrap().is_none());
        assert!(try_job_slots(&dir, 2).unwrap().is_some());
        drop(lane);
        assert!(try_job_slots(&dir, 1).unwrap().is_some());
        fs::remove_dir_all(dir).unwrap();
    }
}
