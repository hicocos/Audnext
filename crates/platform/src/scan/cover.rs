use std::{
    io::Cursor,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use image::{ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder};
use sha2::{Digest, Sha256};
use sqlx::{Connection, types::Json};
use tokio::sync::watch;

use super::{
    ScanInput, Verified, execution,
    files::{self, SmallFile},
    media::{self, Probe},
    store,
};
use crate::pg::{Error, Pg};

const INVALID: Error = Error::Scan("INVALID_COVER");
// Keep a bounded decode budget independent of the delivered thumbnail.
// An original larger than the delivery target is still valid artwork.
pub(super) const INPUT_BYTES: usize = 32 * 1024 * 1024;
const DECODE_BYTES: u64 = 128 * 1024 * 1024;

pub struct Cover {
    pub hash: Vec<u8>,
    pub size: i32,
    pub extension: &'static str,
}

pub fn path_hash(hash: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut name = String::with_capacity(hash.len() * 2);
    for &byte in hash {
        name.push(HEX[usize::from(byte >> 4)] as char);
        name.push(HEX[usize::from(byte & 15)] as char);
    }
    name
}

pub fn folder(media_dir: &Path) -> PathBuf {
    media_dir.join("covers")
}

pub fn path(media_dir: &Path, cover: &Cover) -> PathBuf {
    folder(media_dir).join(format!("{}.{}", path_hash(&cover.hash), cover.extension))
}

fn normalize(
    media_dir: &Path,
    bytes: &mut Vec<u8>,
    max_side: u32,
    max_bytes: usize,
) -> Result<Cover> {
    let format = image::guess_format(bytes)?;
    let mut cover = Cover {
        hash: Sha256::digest(&*bytes).to_vec(),
        size: bytes.len().try_into()?,
        extension: match format {
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Png | ImageFormat::WebP => "png",
            _ => anyhow::bail!("unsupported cover format"),
        },
    };
    let (width, height) =
        ImageReader::with_format(Cursor::new(&*bytes), format).into_dimensions()?;
    let pixels = u64::from(width) * u64::from(height);
    ensure!(
        pixels > 0 && pixels <= DECODE_BYTES / 4,
        "cover decode budget exceeded"
    );
    let reduce = width.max(height) > max_side || bytes.len() > max_bytes;
    if !reduce && format != ImageFormat::WebP && path(media_dir, &cover).exists() {
        return Ok(cover);
    }
    let mut reader = ImageReader::with_format(Cursor::new(&*bytes), format);
    let mut limits = Limits::default();
    limits.max_alloc = Some(DECODE_BYTES);
    reader.limits(limits);
    let mut picture = reader.decode()?;
    if reduce || format == ImageFormat::WebP {
        if width.max(height) > max_side {
            picture = picture.thumbnail(max_side, max_side);
        }
        // Retain transparent pixels and the existing JPEG/PNG delivery
        // contract. Re-encode only conversions or oversized originals.
        loop {
            bytes.clear();
            if format == ImageFormat::Jpeg {
                JpegEncoder::new_with_quality(&mut *bytes, 88).encode_image(&picture.to_rgb8())?;
            } else {
                picture.write_to(&mut Cursor::new(&mut *bytes), ImageFormat::Png)?;
            }
            if bytes.len() <= max_bytes {
                break;
            }
            let next = picture.width().max(picture.height()) * 3 / 4;
            ensure!(next > 0, "image cannot fit thumbnail budget");
            picture = picture.thumbnail(next, next);
        }
        cover.size = bytes.len().try_into()?;
        cover.hash = Sha256::digest(&*bytes).to_vec();
    }
    Ok(cover)
}

async fn embedded(
    pg: &Pg,
    input: ScanInput<'_>,
    source: &Path,
    track: &Verified,
    stream: i32,
    stop: &mut watch::Receiver<bool>,
) -> Result<(Cover, SmallFile, PathBuf), Error> {
    let settings = input.settings;
    let limit = settings.max_cover_bytes;
    let side = settings.max_cover_side;
    let dir = settings.media_dir.clone();
    // Cache the reference, not the picture. The image may have been reaped
    // after an interrupted scan, so validate the object before trusting it.
    let key = format!(
        "embedded-v1:{}:{stream}:{side}:{limit}",
        path_hash(&track.hash)
    );
    let cached: Option<Json<(Vec<u8>, String)>> = {
        let mut conn = pg.acquire_for_scan().await?;
        sqlx::query_scalar(
            "SELECT probe FROM scan_file_cache WHERE root_id=$1 AND fingerprint=$2 AND sha256=$3 AND size_bytes=$4"
        ).bind(input.root.root_id).bind(&key).bind(&track.hash).bind(track.size)
            .fetch_optional(&mut *conn).await?
    };
    if let Some(Json((hash, ext))) = &cached
        && matches!(ext.as_str(), "jpg" | "png")
        && hash.len() == 32
        && let Ok(folder) = files::absolute(&folder(&dir))
        && let Ok(Some(image)) = files::read_small(
            &folder,
            Path::new(&format!("{}.{ext}", path_hash(hash))),
            limit,
        )
        && Sha256::digest(&image.bytes).as_slice() == hash
    {
        let cover = Cover {
            hash: hash.clone(),
            size: image.bytes.len() as i32,
            extension: if ext == "jpg" { "jpg" } else { "png" },
        };
        return Ok((
            cover,
            SmallFile {
                bytes: image.bytes,
                stamp: track.stamp.clone(),
            },
            source.to_owned(),
        ));
    }
    let file = files::relative(input.directory, source, false)
        .map_err(|_| Error::Scan("SOURCE_SET_CHANGED"))?;
    if !super::matches_stamp(&file, &track.stamp) {
        return Err(Error::Scan("SOURCE_SET_CHANGED"));
    }
    let mut bytes = media::embedded_cover(pg, &file, input, stream, stop)
        .await
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::Interrupted {
                Error::Conflict
            } else {
                INVALID
            }
        })?;
    if !super::matches_stamp(&file, &track.stamp) {
        return Err(Error::Scan("SOURCE_SET_CHANGED"));
    }
    let (cover, bytes) = tokio::task::spawn_blocking(move || {
        let cover = normalize(&dir, &mut bytes, side, limit)?;
        Ok::<_, anyhow::Error>((cover, bytes))
    })
    .await
    .map_err(|_| INVALID)?
    .map_err(|_| INVALID)?;
    if cached.is_none() {
        let mut conn = pg.acquire_for_scan().await?;
        let mut tx = conn.begin().await?;
        execution::guard(&mut tx, input.job).await?;
        store::guard_root(&mut tx, input.root).await?;
        sqlx::query(
            "INSERT INTO scan_file_cache (root_id,fingerprint,sha256,size_bytes,probe)
            VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
        )
        .bind(input.root.root_id)
        .bind(key)
        .bind(&track.hash)
        .bind(track.size)
        .bind(Json((&cover.hash, cover.extension)))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
    }
    Ok((
        cover,
        SmallFile {
            bytes,
            stamp: track.stamp.clone(),
        },
        source.to_owned(),
    ))
}

pub(super) async fn find(
    pg: &Pg,
    input: ScanInput<'_>,
    candidates: Vec<PathBuf>,
    known: &[(&String, Verified)],
    stop: &mut watch::Receiver<bool>,
) -> Result<Option<(Cover, SmallFile, PathBuf)>, Error> {
    let directory = input
        .directory
        .try_clone()
        .map_err(|_| Error::Scan("COVER_STORE_IO"))?;
    let dir = input.settings.media_dir.clone();
    let max_bytes = input.settings.max_cover_bytes;
    let side = input.settings.max_cover_side;
    let external = tokio::task::spawn_blocking(move || {
        let mut invalid = false;
        for path in candidates {
            match files::read_small(&directory, &path, INPUT_BYTES) {
                Ok(Some(mut file)) => {
                    if let Ok(cover) = normalize(&dir, &mut file.bytes, side, max_bytes) {
                        return Ok(Some((cover, file, path)));
                    }
                    invalid = true;
                }
                Ok(None) => {}
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .and_then(std::io::Error::raw_os_error)
                        == Some(libc::ELOOP) => {}
                Err(_) => invalid = true,
            }
        }
        ensure!(!invalid, "invalid cover");
        Ok::<_, anyhow::Error>(None)
    })
    .await
    .map_err(|_| INVALID)?
    .map_err(|_| INVALID);
    if matches!(external, Ok(Some(_))) {
        return external;
    }
    if let Some((path, track, stream)) = known.iter().find_map(|(path, file)| match &file.probe {
        Probe::Valid(audio) => audio.cover_stream.map(|stream| (path, file, stream)),
        _ => None,
    }) {
        return embedded(pg, input, Path::new(path), track, stream, stop)
            .await
            .map(Some);
    }
    external
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{RgbImage, RgbaImage};

    #[test]
    fn large_valid_artwork_yields_a_bounded_deterministic_thumbnail() {
        let pixels = RgbImage::from_fn(512, 384, |x, y| {
            image::Rgb([x as u8, y as u8, (x * y) as u8])
        });
        let mut original = Vec::new();
        JpegEncoder::new_with_quality(&mut original, 98)
            .encode_image(&pixels)
            .unwrap();
        assert!(original.len() > 4096);
        let mut first = original.clone();
        let dir = Path::new("/nonexistent/cover-test");
        let cover = normalize(dir, &mut first, 256, 4096).unwrap();
        assert_eq!(cover.extension, "jpg");
        assert_eq!(cover.size as usize, first.len());
        assert!(first.len() <= 4096);
        let image = image::load_from_memory(&first).unwrap();
        assert!(image.width() <= 256 && image.height() <= 192);
        assert_eq!(
            normalize(dir, &mut original, 256, 4096).unwrap().hash,
            cover.hash
        );
        assert_eq!(original, first);
    }

    #[test]
    fn preserve_alpha_and_reject_bad_images() {
        let dir = Path::new("/nonexistent/cover-test");
        let mut png = Vec::new();
        RgbaImage::from_pixel(512, 256, image::Rgba([44, 88, 90, 125]))
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let cover = normalize(dir, &mut png, 64, 4096).unwrap();
        assert_eq!(cover.extension, "png");
        let result = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(result.dimensions(), (64, 32));
        assert_eq!(result.get_pixel(0, 0)[3], 125);
        assert!(normalize(dir, &mut vec![0, 1, 2], 64, 4096).is_err());
    }
}
