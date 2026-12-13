use std::{
    collections::VecDeque,
    ffi::{CStr, CString, OsStr},
    fs::{self, File, Metadata},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const NO_XDEV: u64 = 0x01;
const NO_SYMLINKS: u64 = 0x04;
const BENEATH: u64 = 0x08;
pub const MARKER: &str = ".audiobook-root";

pub(super) fn hidden(name: &OsStr) -> bool {
    name.as_bytes().starts_with(b".") || name.as_bytes().windows(6).any(|s| s == b"@eaDir")
}

/// Only a regular local marker counts. Do not follow a link or open a FIFO.
pub(super) fn ignored(handle: &File) -> io::Result<bool> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: the directory handle and C string outlive the call, and stat
    // is writable. Read the result only when fstatat reports success.
    let result = unsafe {
        libc::fstatat(
            handle.as_raw_fd(),
            c".ignore".as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result == 0 {
        return Ok(unsafe { stat.assume_init() }.st_mode & libc::S_IFMT == libc::S_IFREG);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::NotFound {
        Ok(false)
    } else {
        Err(error)
    }
}

pub(super) fn excluded(root: &File, path: &Path) -> bool {
    path.iter().any(hidden)
        || path
            .ancestors()
            .skip(1)
            .take_while(|p| !p.as_os_str().is_empty())
            .any(|dir| {
                relative(root, dir, true)
                    .and_then(|f| ignored(&f))
                    .unwrap_or(false)
            })
}

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

fn open_at(fd: RawFd, path: &OsStr, directory: bool, resolve: u64) -> io::Result<File> {
    let path = CString::new(path.as_bytes())?;
    let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK;
    let flags = if directory {
        flags | libc::O_DIRECTORY
    } else {
        flags
    };
    let how = OpenHow {
        flags: flags as u64,
        mode: 0,
        resolve,
    };
    // openat2 atomically enforces confinement while resolving all path components.
    let result = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            fd,
            path.as_ptr(),
            &how,
            size_of::<OpenHow>(),
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(result as RawFd) })
}

pub fn absolute(path: &Path) -> io::Result<File> {
    open_at(libc::AT_FDCWD, path.as_os_str(), true, NO_SYMLINKS)
}

pub fn relative(root: &File, path: &Path, directory: bool) -> io::Result<File> {
    let fd = open_relative(root, path, directory)?;
    if !directory && !fd.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a regular file",
        ));
    }
    Ok(fd)
}

fn open_relative(root: &File, path: &Path, directory: bool) -> io::Result<File> {
    let name = if path.as_os_str().is_empty() {
        OsStr::new(".")
    } else {
        path.as_os_str()
    };
    open_at(
        root.as_raw_fd(),
        name,
        directory,
        BENEATH | NO_SYMLINKS | NO_XDEV,
    )
}

pub type FileKey = (u64, u64, u128);

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Stamp {
    dev: u64,
    inode: u64,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
    birth: Option<u128>,
    links: u64,
}

impl Stamp {
    pub fn from(meta: Metadata) -> Self {
        Self {
            dev: meta.dev(),
            inode: meta.ino(),
            size: meta.size(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
            birth: meta
                .created()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos()),
            links: meta.nlink(),
        }
    }

    pub fn key(&self) -> String {
        format!(
            "stat-v1:{}:{}:{}:{:?}:{:?}:{:?}",
            self.dev, self.inode, self.size, self.mtime, self.ctime, self.birth
        )
    }

    pub fn file_key(&self) -> Option<FileKey> {
        self.birth.map(|birth| (self.dev, self.inode, birth))
    }

    pub fn move_key(&self) -> Option<FileKey> {
        self.file_key().filter(|_| self.links == 1)
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn old_enough(&self, minimum: std::time::Duration) -> bool {
        let age_since = |seconds: i64, nanos: i64| {
            let time = UNIX_EPOCH + std::time::Duration::new(seconds.max(0) as u64, nanos as u32);
            SystemTime::now()
                .duration_since(time)
                .is_ok_and(|age| age >= minimum)
        };
        age_since(self.mtime.0, self.mtime.1) && age_since(self.ctime.0, self.ctime.1)
    }
}

#[derive(Clone, sqlx::FromRow)]
pub struct Root {
    pub root_id: Uuid,
    pub library_id: Uuid,
    pub absolute_path: String,
    pub device: String,
    pub inode: String,
    pub marker: Uuid,
    pub marker_root: Option<String>,
    pub trust_local_moves: bool,
    pub generation: i64,
}

pub fn root_marker(root: &File) -> Result<Uuid> {
    let text = read_small(root, Path::new(MARKER), 40)?.context("missing root marker")?;
    Uuid::parse_str(std::str::from_utf8(&text.bytes)?.trim()).context("invalid root marker")
}

impl Root {
    pub fn open(&self) -> Result<File> {
        let path = Path::new(&self.absolute_path);
        let marker_path = self.marker_root.as_deref().map_or(path, Path::new);
        let anchor = absolute(marker_path)?;
        ensure!(
            root_marker(&anchor)? == self.marker,
            "scan marker does not match"
        );
        let root = if self.marker_root.is_some() {
            relative(&anchor, path.strip_prefix(marker_path)?, true)?
        } else {
            anchor
        };
        let meta = root.metadata()?;
        ensure!(
            meta.dev().to_string() == self.device && meta.ino().to_string() == self.inode,
            "scan root identity does not match"
        );
        Ok(root)
    }
}

/// One book with the complete directory membership observed at enumeration.
/// Both the checkpointed traversal and a targeted retry use this same view.
pub struct Inventory {
    pub group: String,
    pub paths: Vec<String>,
    pub directories: Vec<(String, String)>,
    pub total: i64,
}

fn disc_name(path: &Path) -> bool {
    path.file_name()
        .and_then(OsStr::to_str)
        .and_then(super::recognition::disc_folder)
        .is_some()
}

impl Inventory {
    pub fn current(&self, pin: &File) -> bool {
        self.directories
            .iter()
            .all(|(dir, stamp)| directory_matches(pin, dir, stamp))
    }

    pub fn single(&self) -> bool {
        self.paths.len() == 1 && self.paths[0] == self.group
    }

    pub fn book_boundary(&self) -> bool {
        if self.single() {
            return true;
        }
        let group = Path::new(&self.group);
        if group.components().count() > 1 && disc_name(group) {
            return false;
        }
        self.paths.iter().any(|path| {
            Path::new(path)
                .parent()
                .is_some_and(|dir| dir == group || dir.parent() == Some(group) && disc_name(dir))
        })
    }

    pub fn target(
        root: File,
        group: &str,
        cap: usize,
        stop: &tokio::sync::watch::Receiver<bool>,
    ) -> Result<Self> {
        let path = Path::new(group);
        ensure!(
            !path.as_os_str().is_empty()
                && path
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_))),
            "invalid target group"
        );
        let mut inventory = Self {
            group: group.to_owned(),
            paths: Vec::new(),
            directories: Vec::new(),
            total: 0,
        };
        if excluded(&root, path) {
            return Ok(inventory);
        }
        let mut remaining = cap;
        let mut pending = VecDeque::from([path.to_owned()]);
        while let Some(dir) = pending.pop_front() {
            ensure!(!*stop.borrow(), "enumeration cancelled");
            ensure!(
                dir.components().count() <= 48,
                "target directory depth exceeded"
            );
            let mut reader = match DirectoryReader::open(&root, &dir) {
                Ok(reader) => reader,
                Err(e) if dir == path && e.kind() == io::ErrorKind::NotFound => {
                    return Ok(inventory);
                }
                Err(e)
                    if dir == path
                        && e.kind() == io::ErrorKind::NotADirectory
                        && path.components().count() == 1
                        && audio(path) =>
                {
                    relative(&root, path, false)?;
                    inventory
                        .directories
                        .push((String::new(), Stamp::from(root.metadata()?).key()));
                    inventory.paths.push(group.to_owned());
                    break;
                }
                Err(error) => return Err(error.into()),
            };
            let name = dir.to_str().context("non-UTF-8 target directory")?;
            inventory
                .directories
                .push((name.to_owned(), reader.stamp.clone()));
            loop {
                let (entries, done) = reader.page(remaining.clamp(1, 512), stop)?;
                remaining = remaining
                    .checked_sub(entries.len())
                    .context("target enumeration budget exceeded")?;
                for entry in entries {
                    match entry {
                        Entry::Directory(child) => pending.push_back(dir.join(child)),
                        Entry::Track(leaf) => inventory.paths.push(format!("{name}/{leaf}")),
                        Entry::Other => {}
                    }
                }
                if done {
                    break;
                }
            }
        }
        sort_tracks(&mut inventory.paths);
        inventory.total = inventory.paths.len() as i64;
        Ok(inventory)
    }
}

// A Linux directory stream has one bounded kernel-read buffer. Store the
// cookie after the last consumed record, including when a page ends mid-buffer.
pub struct DirectoryReader {
    handle: File,
    buffer: Box<[u8; 32 * 1024]>,
    offset: usize,
    end: usize,
    pub stamp: String,
    pub cookie: i64,
    pub restartable: bool,
    ignored: bool,
}

pub enum Entry {
    Directory(String),
    Track(String),
    Other,
}

impl DirectoryReader {
    pub fn open(root: &File, path: &Path) -> io::Result<Self> {
        let handle = relative(root, path, true)?;
        let stamp = Stamp::from(handle.metadata()?).key();
        let mut filesystem = std::mem::MaybeUninit::<libc::statfs>::uninit();
        // fstatfs initializes the output on success.
        let restartable = unsafe {
            libc::fstatfs(handle.as_raw_fd(), filesystem.as_mut_ptr()) == 0
                && filesystem.assume_init().f_type == libc::EXT4_SUPER_MAGIC
        };
        let ignored = !path.as_os_str().is_empty() && ignored(&handle)?;
        Ok(Self {
            ignored,
            handle,
            buffer: Box::new([0; 32 * 1024]),
            offset: 0,
            end: 0,
            stamp,
            cookie: 0,
            restartable,
        })
    }

    pub fn resume(&mut self, cookie: i64) -> io::Result<()> {
        // Only restore offsets for an unchanged directory on the supported
        // Linux ext family. Other filesystems restart a partial directory.
        let result = unsafe { libc::lseek(self.handle.as_raw_fd(), cookie, libc::SEEK_SET) };
        if result == -1 {
            return Err(io::Error::last_os_error());
        }
        if result != cookie {
            return Err(io::Error::other("directory cookie changed"));
        }
        self.cookie = cookie;
        Ok(())
    }

    pub fn page(
        &mut self,
        limit: usize,
        stop: &tokio::sync::watch::Receiver<bool>,
    ) -> Result<(Vec<Entry>, bool)> {
        let mut entries = Vec::new();
        if self.ignored {
            return Ok((entries, true));
        }
        while entries.len() < limit {
            ensure!(!*stop.borrow(), "enumeration cancelled");
            match self.next()? {
                Some(entry) => entries.push(entry),
                None => return Ok((entries, true)),
            }
        }
        Ok((entries, false))
    }

    fn next(&mut self) -> Result<Option<Entry>> {
        loop {
            if self.offset == self.end {
                // Linux getdents64 writes at most the advertised buffer length.
                let got = unsafe {
                    libc::syscall(
                        libc::SYS_getdents64,
                        self.handle.as_raw_fd(),
                        self.buffer.as_mut_ptr(),
                        self.buffer.len(),
                    )
                };
                if got < 0 {
                    let error = io::Error::last_os_error();
                    if error.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(error.into());
                }
                if got == 0 {
                    return Ok(None);
                }
                self.offset = 0;
                self.end = got as usize;
            }
            // linux_dirent64: inode, offset, record length, type, NUL-terminated name.
            let record = &self.buffer[self.offset..self.end];
            ensure!(record.len() >= 20, "short directory record");
            let size = usize::from(u16::from_ne_bytes(record[16..18].try_into()?));
            ensure!(
                (20..=record.len()).contains(&size),
                "invalid directory record length"
            );
            self.offset += size;
            self.cookie = i64::from_ne_bytes(record[8..16].try_into()?);
            let name = CStr::from_bytes_until_nul(&record[19..size])?;
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            if hidden(OsStr::from_bytes(name.to_bytes())) {
                return Ok(Some(Entry::Other));
            }
            let text = name.to_str().context("non-UTF-8 path")?;
            let ty = match record[18] {
                libc::DT_UNKNOWN => self.entry_type(name)?,
                kind => kind,
            };
            return Ok(Some(match ty {
                libc::DT_DIR => Entry::Directory(text.to_owned()),
                libc::DT_REG if audio(Path::new(text)) => Entry::Track(text.to_owned()),
                _ => Entry::Other,
            }));
        }
    }

    fn entry_type(&self, name: &CStr) -> io::Result<u8> {
        let mut status = std::mem::MaybeUninit::<libc::stat>::uninit();
        // Directory handles stay pinned, and symlinks are not followed.
        if unsafe {
            libc::fstatat(
                self.handle.as_raw_fd(),
                name.as_ptr(),
                status.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(
            match unsafe { status.assume_init().st_mode } & libc::S_IFMT {
                libc::S_IFDIR => libc::DT_DIR,
                libc::S_IFREG => libc::DT_REG,
                _ => libc::DT_UNKNOWN,
            },
        )
    }
}

pub fn directory_matches(root: &File, path: &str, stamp: &str) -> bool {
    relative(root, Path::new(path), true)
        .and_then(|dir| dir.metadata())
        .is_ok_and(|meta| Stamp::from(meta).key() == stamp)
}

pub fn sort_tracks(tracks: &mut Vec<String>) {
    let mut keys: Vec<_> = tracks
        .drain(..)
        .map(|path| (crate::pg::catalog::normalized(&path), path))
        .collect();
    keys.sort_unstable_by(|(ka, pa), (kb, pb)| natural(ka, kb).then_with(|| pa.cmp(pb)));
    tracks.extend(keys.into_iter().map(|(_, path)| path));
}

pub(crate) fn audio(path: &Path) -> bool {
    if path.file_name().is_some_and(hidden) {
        return false;
    }
    path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "mp3"
                | "m4a"
                | "m4b"
                | "mp4"
                | "aac"
                | "flac"
                | "wav"
                | "ogg"
                | "opus"
                | "mka"
                | "wma"
                | "oga"
                | "aiff"
                | "aif"
                | "webm"
                | "webma"
                | "awb"
                | "caf"
                | "mpg"
                | "mpeg"
        )
    })
}

pub struct SmallFile {
    pub bytes: Vec<u8>,
    pub stamp: Stamp,
}

pub fn path_matches(root: &File, path: &Path, directory: bool, expected: Option<&Stamp>) -> bool {
    match (expected, relative(root, path, directory)) {
        (Some(expected), Ok(file)) => file
            .metadata()
            .is_ok_and(|meta| Stamp::from(meta) == *expected),
        (None, Err(error)) => error.kind() == io::ErrorKind::NotFound,
        _ => false,
    }
}

pub fn read_small(root: &File, path: &Path, max: usize) -> Result<Option<SmallFile>> {
    let file = match relative(root, path, false) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let stamp = Stamp::from(file.metadata()?);
    ensure!(
        stamp.size() <= max as u64,
        "auxiliary file exceeds byte limit"
    );
    let mut bytes = Vec::new();
    (&file).take(max as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= max && stamp == Stamp::from(file.metadata()?),
        "auxiliary file changed while reading"
    );
    Ok(Some(SmallFile { bytes, stamp }))
}

fn natural(left: &str, right: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::Equal;
    let (mut left, mut right) = (left.as_bytes(), right.as_bytes());
    while let (Some(a), Some(b)) = (left.first(), right.first()) {
        if a.is_ascii_digit() && b.is_ascii_digit() {
            let al = left.iter().take_while(|c| c.is_ascii_digit()).count();
            let bl = right.iter().take_while(|c| c.is_ascii_digit()).count();
            let significant = |digits: &[u8]| {
                digits
                    .iter()
                    .position(|&c| c != b'0')
                    .unwrap_or(digits.len())
            };
            let (an, bn) = (
                &left[significant(&left[..al])..al],
                &right[significant(&right[..bl])..bl],
            );
            let order = an.len().cmp(&bn.len()).then_with(|| an.cmp(bn));
            if order != Equal {
                return order;
            }
            left = &left[al..];
            right = &right[bl..];
        } else {
            let order = a.cmp(b);
            if order != Equal {
                return order;
            }
            left = &left[1..];
            right = &right[1..];
        }
    }
    left.len().cmp(&right.len())
}

pub fn missing(root: &File, path: &str) -> bool {
    // No directory flag is set for the leaf. ENOTDIR means an ancestor
    // of the old track is now a non-directory, so the track cannot exist.
    match open_relative(root, Path::new(path), false) {
        // A confined, readable directory cannot be the old regular track.
        // Other leaf types and resolution failures are inconclusive.
        Ok(file) => file.metadata().is_ok_and(|meta| meta.is_dir()),
        Err(e) => matches!(
            e.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        ),
    }
}

/// Discover a bounded set of notification paths. Scan coverage never relies on this set.
pub fn watch_paths(root: &File, slots: usize, entries: &mut usize) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut pending = VecDeque::from([PathBuf::new()]);
    while let Some(path) = pending.pop_front() {
        let Ok(handle) = relative(root, &path, true) else {
            continue;
        };
        paths.push(path.clone());
        if paths.len() >= slots {
            break;
        }
        if !path.as_os_str().is_empty() && ignored(&handle).unwrap_or(true) {
            continue;
        }
        let Ok(children) = fs::read_dir(format!("/proc/self/fd/{}", handle.as_raw_fd())) else {
            continue;
        };
        for entry in children {
            if *entries == 0 || paths.len() + pending.len() >= slots {
                break;
            }
            *entries -= 1;
            if let Ok(entry) = entry
                && !hidden(&entry.file_name())
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
            {
                pending.push_back(path.join(entry.file_name()));
            }
        }
    }
    paths
}
