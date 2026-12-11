use std::{
    io::Cursor,
    path::{Path, PathBuf},
};

use anyhow::Result;
use image::{ImageFormat, ImageReader, Limits};
use sha2::{Digest, Sha256};

pub struct Cover {
    pub hash: Vec<u8>,
    pub size: i32,
    pub extension: &'static str,
}

pub fn path_hash(hash: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut name = String::with_capacity(hash.len() * 2);
    for byte in hash {
        write!(name, "{byte:02x}").unwrap();
    }
    name
}

pub fn folder(media_dir: &Path) -> PathBuf {
    media_dir.join("covers")
}

pub fn path(media_dir: &Path, cover: &Cover) -> PathBuf {
    folder(media_dir).join(format!("{}.{}", path_hash(&cover.hash), cover.extension))
}

pub fn validate(
    media_dir: &Path,
    data: &[u8],
    extension: &'static str,
    max_pixels_side: u32,
) -> Result<Cover> {
    let cover = Cover {
        hash: Sha256::digest(data).to_vec(),
        size: data.len().try_into()?,
        extension,
    };
    if !path(media_dir, &cover).exists() {
        let format = if extension == "png" {
            ImageFormat::Png
        } else {
            ImageFormat::Jpeg
        };
        let mut reader = ImageReader::with_format(Cursor::new(data), format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(max_pixels_side);
        limits.max_image_height = Some(max_pixels_side);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        reader.decode()?;
    }
    Ok(cover)
}
