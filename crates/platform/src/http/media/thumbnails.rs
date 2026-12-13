use std::{
    collections::VecDeque,
    io::Cursor,
    path::{Path as FilePath, PathBuf},
    sync::Mutex,
};

use crate::metrics::Metrics;
use axum::{
    body::Bytes,
    extract::{Path, State, rejection::PathRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, imageops::FilterType};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex as AsyncMutex, Semaphore};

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
// A bounded set of locks coalesces identical misses before they compete for
// the two decoder slots. Collisions only serialize work, never share bytes.
static RENDER_LOCKS: [AsyncMutex<()>; 256] = [const { AsyncMutex::const_new(()) }; 256];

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
    let thumbnail = get_or_render(api.runtime.metrics(), key, path, source.size as usize).await?;
    let tag = etag(id, &thumbnail.hash);
    let cache = [
        (header::ETAG, tag.as_str()),
        (header::CACHE_CONTROL, "private, no-cache"),
    ];
    if super::not_modified(&headers, &tag) {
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

async fn get_or_render(
    metrics: &Metrics,
    key: Key,
    path: PathBuf,
    size: usize,
) -> Result<Thumbnail, Problem> {
    if let Some(thumbnail) = cached(&key) {
        metrics.thumbnail("hit");
        return Ok(thumbnail);
    }
    let slot = usize::from(key.hash[0]) ^ (key.width / 120) as usize;
    let guard = RENDER_LOCKS[slot].lock().await;
    if let Some(thumbnail) = cached(&key) {
        metrics.thumbnail("coalesced");
        return Ok(thumbnail);
    }

    let permit = RENDERING
        .acquire()
        .await
        .map_err(|_| Problem::Unavailable("cover_render"))?;
    metrics.thumbnail("miss");
    tokio::task::spawn_blocking(move || {
        // Cancellation must not release either lock while the codec is running.
        let _permits = (guard, permit);
        let body = render(&path, size, &key).map_err(|_| Problem::Gone)?;
        let thumbnail = Thumbnail {
            hash: Sha256::digest(&body).into(),
            body: body.into(),
        };
        let mut entries = CACHE.lock().unwrap();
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

fn render(path: &FilePath, size: usize, key: &Key) -> anyhow::Result<Vec<u8>> {
    let input = crate::local_file::read(path, size)?;
    anyhow::ensure!(input.len() == size && Sha256::digest(&input).as_slice() == key.hash);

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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_identical_misses_only_render_once() {
        let path = std::env::temp_dir().join(format!("ab-thumb-{}", uuid::Uuid::new_v4()));
        let mut input = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(300, 240)
            .write_to(&mut input, ImageFormat::Png)
            .unwrap();
        let data = input.into_inner();
        std::fs::write(&path, &data).unwrap();
        let metrics = Metrics::new().unwrap();
        let requests = (0..20).map(|_| {
            let key = Key {
                hash: Sha256::digest(&data).into(),
                width: 120,
                png: true,
            };
            get_or_render(&metrics, key, path.clone(), data.len())
        });
        let replies = futures_util::future::try_join_all(requests).await.unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(
            replies
                .iter()
                .all(|thumbnail| thumbnail.body == replies[0].body)
        );
        let resized = image::load_from_memory(&replies[0].body).unwrap();
        assert_eq!((resized.width(), resized.height()), (120, 96));
        let report = metrics.render().unwrap();
        assert!(report.contains("ab_cover_requests_total{result=\"miss\"} 1\n"));
    }
}
