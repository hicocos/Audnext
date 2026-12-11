use std::{
    collections::VecDeque,
    fs::OpenOptions,
    io::{Cursor, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path as FilePath, PathBuf},
    sync::Mutex,
};

use axum::{
    body::Bytes,
    extract::{Path, State, rejection::PathRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, imageops::FilterType};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use super::{Api, CoverSource, Problem, cover, etag, media_dir, objects, uuid};

const WIDTHS: [u32; 4] = [120, 240, 360, 480];
const MAX_SOURCE_BYTES: i64 = 8 * 1024 * 1024;
const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 64;

#[derive(PartialEq, Eq)]
struct Key {
    hash: [u8; 32],
    width: u32,
    png: bool,
}

#[derive(Clone)]
struct Thumbnail {
    body: Bytes,
    hash: [u8; 32],
}

static CACHE: Mutex<VecDeque<(Key, Thumbnail)>> = Mutex::new(VecDeque::new());
static RENDERING: Semaphore = Semaphore::const_new(2);

pub(in crate::http) async fn serve(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<(String, String, u32)>, PathRejection>,
) -> Result<Response, Problem> {
    let Path((version, id, width)) = path.map_err(|_| Problem::Invalid)?;
    let (version, id) = (uuid(&version)?, uuid(&id)?);
    if !WIDTHS.contains(&width) {
        return Err(Problem::Invalid);
    }

    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let source = CoverSource::lookup(&mut conn, principal.user_id, version, id).await?;
    drop(conn);
    let path = cover::folder(&media_dir()).join(source.filename());
    if !(1..=MAX_SOURCE_BYTES).contains(&source.size)
        || !objects::available(&path, source.size).await
    {
        return Err(Problem::Gone);
    }
    let key = Key {
        hash: source
            .hash
            .as_slice()
            .try_into()
            .map_err(|_| Problem::Gone)?,
        width,
        png: source.extension == "png",
    };
    let thumbnail = get_or_render(key, path, source.size as u64).await?;
    let tag = etag(id, &thumbnail.hash);
    let cache = [
        (header::ETAG, tag.as_str()),
        (header::CACHE_CONTROL, "private, no-cache"),
    ];
    if headers.get_all(header::IF_NONE_MATCH).iter().any(|header| {
        header.to_str().is_ok_and(|value| {
            value
                .split(',')
                .map(str::trim)
                .any(|value| value == "*" || value.strip_prefix("W/").unwrap_or(value) == tag)
        })
    }) {
        return Ok((StatusCode::NOT_MODIFIED, cache).into_response());
    }
    Ok((
        cache,
        [
            (header::CONTENT_TYPE, source.mime()),
            (header::CONTENT_LENGTH, &thumbnail.body.len().to_string()),
            (header::ACCEPT_RANGES, "none"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        thumbnail.body,
    )
        .into_response())
}

fn cached(key: &Key) -> Option<Thumbnail> {
    let mut entries = CACHE.lock().unwrap();
    let index = entries.iter().position(|(existing, _)| existing == key)?;
    let entry = entries.remove(index)?;
    let thumbnail = entry.1.clone();
    entries.push_back(entry);
    Some(thumbnail)
}

async fn get_or_render(key: Key, path: PathBuf, size: u64) -> Result<Thumbnail, Problem> {
    if let Some(thumbnail) = cached(&key) {
        return Ok(thumbnail);
    }

    let permit = RENDERING
        .acquire()
        .await
        .map_err(|_| Problem::Unavailable("cover_render"))?;
    tokio::task::spawn_blocking(move || {
        // Retain the slot even if the request times out while the image codec runs.
        let _permit = permit;
        if let Some(thumbnail) = cached(&key) {
            return Ok(thumbnail);
        }
        let body = render(&path, size, &key).map_err(|_| Problem::Gone)?;
        let thumbnail = Thumbnail {
            hash: Sha256::digest(&body).into(),
            body: body.into(),
        };
        let mut entries = CACHE.lock().unwrap();
        // A concurrent render of the same cover may have populated the cache.
        if let Some((_, existing)) = entries.iter().find(|(existing, _)| existing == &key) {
            return Ok(existing.clone());
        }
        let mut used: usize = entries.iter().map(|(_, item)| item.body.len()).sum();
        while entries.len() >= MAX_CACHE_ENTRIES || used + thumbnail.body.len() > MAX_CACHE_BYTES {
            let Some((_, evicted)) = entries.pop_front() else {
                return Ok(thumbnail);
            };
            used -= evicted.body.len();
        }
        entries.push_back((key, thumbnail.clone()));
        Ok(thumbnail)
    })
    .await
    .map_err(|_| Problem::Unavailable("cover_render"))?
}

fn render(path: &FilePath, size: u64, key: &Key) -> anyhow::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let entry = file.metadata()?;
    anyhow::ensure!(entry.is_file() && entry.len() == size);
    let mut input = Vec::with_capacity(size as usize);
    file.take(size + 1).read_to_end(&mut input)?;
    anyhow::ensure!(input.len() as u64 == size && Sha256::digest(&input).as_slice() == key.hash);

    let format = if key.png {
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
    anyhow::ensure!(decoder.total_bytes() <= 64 * 1024 * 1024);
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);

    // Keep portrait aspect ratios and bound extremely tall art along both axes.
    let max_height = key.width * 2;
    if image.width() <= key.width && image.height() <= max_height {
        return Ok(input);
    }
    let resized = image.resize(key.width, max_height, FilterType::Triangle);
    let mut output = Cursor::new(Vec::new());
    resized.write_to(&mut output, format)?;
    Ok(output.into_inner())
}
