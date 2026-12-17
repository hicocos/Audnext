//! One replaceable file per distinct cover. A reader needs only the index for
//! revalidation and one byte range for an image. The API never writes here.
use std::{
    fs::{File, OpenOptions},
    io::{self, Cursor},
    os::unix::fs::{FileExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, imageops::FilterType};
use sha2::{Digest, Sha256};

use crate::{local_file, scan::cover};

pub(crate) mod worker;

pub(crate) const WIDTHS: [u32; 4] = [120, 240, 360, 480];
const MAX_BYTES: usize = 8 * 1024 * 1024;
// v1: four (big-endian length, SHA-256) records, a checksum binding the
// index to its source, then the encoded images in WIDTHS order. Zero length
// points at the original, so a small cover is never copied four times.
// Bump the version if encoding, dimensions or layout change.
const VERSION: &str = "v1";
const RECORD: usize = 4 + 32;
const INDEX: usize = WIDTHS.len() * RECORD;
const HEADER: usize = INDEX + 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Source {
    hash: [u8; 32],
    size: usize,
    png: bool,
}

impl Source {
    pub(crate) fn new(hash: &[u8], size: i64, extension: &str) -> Option<Self> {
        if !(1..=MAX_BYTES as i64).contains(&size) || !matches!(extension, "jpg" | "png") {
            return None;
        }
        Some(Self {
            hash: hash.try_into().ok()?,
            size: size as usize,
            png: extension == "png",
        })
    }

    fn filename(self) -> String {
        let ext = if self.png { "png" } else { "jpg" };
        format!("{}.{ext}", cover::path_hash(&self.hash))
    }

    pub(crate) fn original(self, media: &Path) -> PathBuf {
        cover::folder(media).join(self.filename())
    }

    fn cache_name(self) -> String {
        format!("{}.{VERSION}", self.filename())
    }

    fn cached(self, media: &Path) -> PathBuf {
        media.join("thumbnails").join(self.cache_name())
    }

    pub(crate) fn slot(self, width: u32) -> usize {
        usize::from(self.hash[0]) ^ (width / 120) as usize
    }

    fn checksum(self, index: &[u8]) -> [u8; 32] {
        Sha256::new()
            .chain_update(VERSION)
            .chain_update(self.hash)
            .chain_update((self.size as u32).to_be_bytes())
            .chain_update([self.png as u8])
            .chain_update(index)
            .finalize()
            .into()
    }

    fn read(self, media: &Path) -> Result<Vec<u8>> {
        let bytes = local_file::read(&self.original(media), self.size)?;
        ensure!(bytes.len() == self.size && Sha256::digest(&bytes).as_slice() == self.hash);
        Ok(bytes)
    }

    fn decode(self, media: &Path) -> Result<Picture> {
        let input = self.read(media)?;
        let format = if self.png {
            ImageFormat::Png
        } else {
            ImageFormat::Jpeg
        };
        let mut reader = ImageReader::with_format(Cursor::new(&input), format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        let mut decoder = reader.into_decoder()?;
        ensure!(decoder.total_bytes() <= 64 * 1024 * 1024);
        let orientation = decoder.orientation()?;
        let mut image = DynamicImage::from_decoder(decoder)?;
        image.apply_orientation(orientation);
        Ok(Picture {
            input,
            image,
            format,
        })
    }

    pub(crate) fn render(self, media: &Path, width: u32) -> Result<Vec<u8>> {
        let picture = self.decode(media)?;
        Ok(picture.resize(width)?.unwrap_or(picture.input))
    }

    fn encode(self, media: &Path) -> Result<Vec<u8>> {
        let picture = self.decode(media)?;
        let mut bytes = vec![0; HEADER];
        for (index, width) in WIDTHS.into_iter().enumerate() {
            let start = index * RECORD;
            let hash = match picture.resize(width)? {
                Some(data) => {
                    ensure!((1..=MAX_BYTES).contains(&data.len()));
                    bytes[start..start + 4].copy_from_slice(&(data.len() as u32).to_be_bytes());
                    bytes.extend_from_slice(&data);
                    Sha256::digest(&data).into()
                }
                None => self.hash,
            };
            bytes[start + 4..start + RECORD].copy_from_slice(&hash);
        }
        let checksum = self.checksum(&bytes[..INDEX]);
        bytes[INDEX..HEADER].copy_from_slice(&checksum);
        Ok(bytes)
    }
}

struct Picture {
    input: Vec<u8>,
    image: DynamicImage,
    format: ImageFormat,
}

impl Picture {
    fn resize(&self, width: u32) -> Result<Option<Vec<u8>>> {
        // Preserve the old renderer, including tall artwork and EXIF rotation.
        let max_height = width * 2;
        if self.image.width() <= width && self.image.height() <= max_height {
            return Ok(None);
        }
        let resized = self.image.resize(width, max_height, FilterType::Triangle);
        let mut output = Cursor::new(Vec::new());
        resized.write_to(&mut output, self.format)?;
        Ok(Some(output.into_inner()))
    }
}

pub(crate) struct Bundle {
    file: File,
    source: Source,
    header: [u8; HEADER],
}

impl Bundle {
    pub(crate) fn open(media: &Path, source: Source) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(source.cached(media))?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut header = [0; HEADER];
        file.read_exact_at(&mut header, 0)?;
        if source.checksum(&header[..INDEX]) != header[INDEX..] {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let bundle = Self {
            file,
            source,
            header,
        };
        let mut total = HEADER as u64;
        for index in 0..WIDTHS.len() {
            let len = bundle.len(index);
            if len > MAX_BYTES || (len == 0 && bundle.hash(index) != source.hash) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            total += len as u64;
        }
        if total != meta.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(bundle)
    }

    fn len(&self, index: usize) -> usize {
        let start = index * RECORD;
        u32::from_be_bytes(self.header[start..start + 4].try_into().unwrap()) as usize
    }

    pub(crate) fn hash(&self, index: usize) -> [u8; 32] {
        self.header[index * RECORD + 4..(index + 1) * RECORD]
            .try_into()
            .unwrap()
    }

    pub(crate) fn read(&self, media: &Path, index: usize) -> Result<Vec<u8>> {
        if self.len(index) == 0 {
            return self.source.read(media);
        }
        let offset = HEADER + (0..index).map(|i| self.len(i)).sum::<usize>();
        let mut data = vec![0; self.len(index)];
        self.file.read_exact_at(&mut data, offset as u64)?;
        ensure!(Sha256::digest(&data).as_slice() == self.hash(index));
        Ok(data)
    }
}
