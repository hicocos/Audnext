//! Bounded reads of local control files and immutable media objects.
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub(crate) fn read_handle(file: File, max: usize) -> io::Result<Vec<u8>> {
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if meta.len() > max as u64 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    // A concurrent write can invalidate the size observed at open time.
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

pub(crate) fn read(path: &Path, max: usize) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    read_handle(file, max)
}

pub(crate) async fn read_async(path: impl Into<PathBuf>, max: usize) -> io::Result<Vec<u8>> {
    let path = path.into();
    tokio::task::spawn_blocking(move || read(&path, max))
        .await
        .map_err(io::Error::other)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[tokio::test]
    async fn accepts_exact_limit_and_rejects_larger_or_indirect_files() {
        let dir = std::env::temp_dir().join(format!("ab-bounded-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("data");
        let link = dir.join("link");
        fs::write(&file, b"abcd").unwrap();
        symlink(&file, &link).unwrap();
        assert_eq!(read_async(&file, 4).await.unwrap(), b"abcd");
        assert_eq!(
            read(&file, 3).unwrap_err().kind(),
            io::ErrorKind::FileTooLarge
        );
        assert!(read(&dir, 4096).is_err());
        assert!(read_async(&link, 4).await.is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
