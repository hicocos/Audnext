use std::{collections::VecDeque, path::PathBuf, sync::Mutex};

use axum::{
    body::Bytes,
    extract::{Path, State, rejection::PathRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex as AsyncMutex, Semaphore};
use uuid::Uuid;

use crate::{
    metrics::Metrics,
    thumbnails::{Bundle, Source, WIDTHS},
};

use super::{Api, CoverSource, Problem, etag, media_dir, not_modified, objects, uuid};

// Preserve the smaller working set when an operator selects 16 MiB or less.
fn entry_limit(memory_bytes: usize) -> usize {
    if memory_bytes <= 16 * 1024 * 1024 {
        64
    } else {
        1024
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    source: Source,
    index: usize,
}

#[derive(Clone)]
struct Thumbnail {
    body: Bytes,
    hash: [u8; 32],
}

struct Cache {
    entries: VecDeque<(Key, Thumbnail)>,
    bytes: usize,
}

impl Cache {
    fn get(&mut self, key: Key) -> Option<Thumbnail> {
        let index = self
            .entries
            .iter()
            .position(|(existing, _)| *existing == key)?;
        let entry = self.entries.remove(index)?;
        let thumbnail = entry.1.clone();
        self.entries.push_back(entry);
        Some(thumbnail)
    }

    fn insert(&mut self, key: Key, image: &Thumbnail, limit: usize) {
        if image.body.len() > limit {
            return;
        }
        while self.entries.len() >= entry_limit(limit) || self.bytes + image.body.len() > limit {
            let Some((_, evicted)) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= evicted.body.len();
        }
        self.bytes += image.body.len();
        self.entries.push_back((key, image.clone()));
    }
}

static CACHE: Mutex<Cache> = Mutex::new(Cache {
    entries: VecDeque::new(),
    bytes: 0,
});
static RENDERING: Semaphore = Semaphore::const_new(2);
// Coalesce identical misses before they compete for the two decoder slots.
// Collisions only serialize work, never share bytes.
static RENDER_LOCKS: [AsyncMutex<()>; 256] = [const { AsyncMutex::const_new(()) }; 256];

pub(in crate::http) async fn serve(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<(String, String, u32)>, PathRejection>,
) -> Result<Response, Problem> {
    let Path((version, id, width)) = path.map_err(|_| Problem::Invalid)?;
    let (version, id) = (uuid(&version)?, uuid(&id)?);
    let index = WIDTHS
        .iter()
        .position(|&w| w == width)
        .ok_or(Problem::Invalid)?;

    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let source = CoverSource::lookup(&mut conn, principal.user_id, version, id).await?;
    drop(conn);
    let media = media_dir();
    let key = Key {
        source: Source::new(&source.hash, source.size, &source.extension).ok_or(Problem::Gone)?,
        index,
    };
    // Even a validator or RAM hit must respect revocation and missing covers.
    if !objects::available(&key.source.original(&media), source.size).await {
        return Err(Problem::Gone);
    }
    let (tag, body) = get_or_render(
        api.runtime.metrics(),
        key,
        media,
        api.runtime.config().thumbnail_memory_bytes,
        api.runtime.config().thumbnail_prebuild,
        id,
        &headers,
    )
    .await?;
    let cache = [
        (header::ETAG, tag.as_str()),
        (header::CACHE_CONTROL, "private, no-cache"),
    ];
    let Some(body) = body else {
        return Ok((StatusCode::NOT_MODIFIED, cache).into_response());
    };
    Ok((
        cache,
        [
            (header::CONTENT_TYPE, source.mime()),
            (header::CONTENT_LENGTH, &body.len().to_string()),
            (header::ACCEPT_RANGES, "none"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        body,
    )
        .into_response())
}

async fn get_or_render(
    metrics: &Metrics,
    key: Key,
    media: PathBuf,
    limit: usize,
    prebuild: bool,
    id: Uuid,
    headers: &HeaderMap,
) -> Result<(String, Option<Bytes>), Problem> {
    let respond = |image: Thumbnail| {
        let tag = etag(id, &image.hash);
        let body = (!not_modified(headers, &tag)).then_some(image.body);
        (tag, body)
    };
    if let Some(image) = CACHE.lock().unwrap().get(key) {
        metrics.thumbnail("hit");
        return Ok(respond(image));
    }
    let width = WIDTHS[key.index];
    let guard = RENDER_LOCKS[key.source.slot(width)].lock().await;
    if let Some(image) = CACHE.lock().unwrap().get(key) {
        metrics.thumbnail("coalesced");
        return Ok(respond(image));
    }

    // Store the exact digest of the encoded bytes. Previously issued strong
    // validators survive upgrades, process restarts and memory eviction.
    let bundle = if prebuild {
        let dir = media.clone();
        tokio::task::spawn_blocking(move || Bundle::open(&dir, key.source))
            .await
            .ok()
            .and_then(Result::ok)
    } else {
        None
    };
    if let Some(bundle) = bundle {
        let hash = bundle.hash(key.index);
        let tag = etag(id, &hash);
        if not_modified(headers, &tag) {
            metrics.thumbnail("validated");
            return Ok((tag, None));
        }
        let dir = media.clone();
        if let Ok(Ok(body)) =
            tokio::task::spawn_blocking(move || bundle.read(&dir, key.index)).await
        {
            metrics.thumbnail("disk");
            let image = Thumbnail {
                body: body.into(),
                hash,
            };
            CACHE.lock().unwrap().insert(key, &image, limit);
            return Ok((tag, Some(image.body)));
        }
    }

    let permit = RENDERING
        .acquire()
        .await
        .map_err(|_| Problem::Unavailable("cover_render"))?;
    metrics.thumbnail("miss");
    let image = tokio::task::spawn_blocking(move || {
        // Cancellation must not release either lock while the codec is running.
        let _permits = (guard, permit);
        let body = key
            .source
            .render(&media, width)
            .map_err(|_| Problem::Gone)?;
        let image = Thumbnail {
            hash: Sha256::digest(&body).into(),
            body: body.into(),
        };
        CACHE.lock().unwrap().insert(key, &image, limit);
        Ok::<_, Problem>(image)
    })
    .await
    .map_err(|_| Problem::Unavailable("cover_render"))??;
    Ok(respond(image))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat};
    use std::{fs, io::Cursor};

    #[test]
    fn memory_budget_selects_the_entry_cap() {
        assert_eq!(entry_limit(16 * 1024 * 1024), 64);
        assert_eq!(entry_limit(128 * 1024 * 1024), 1024);
    }

    #[test]
    fn memory_limit_evicts_the_least_recently_used_without_flushing_for_oversize() {
        let mut cache = Cache {
            entries: VecDeque::new(),
            bytes: 0,
        };
        let source = Source::new(&[1; 32], 128, "jpg").unwrap();
        let key = |index| Key { source, index };
        let picture = Thumbnail {
            body: Bytes::from_static(b"abc"),
            hash: [0; 32],
        };
        cache.insert(key(0), &picture, 6);
        cache.insert(key(1), &picture, 6);
        assert!(cache.get(key(0)).is_some());
        cache.insert(key(2), &picture, 6);
        assert!(cache.get(key(1)).is_none());
        let large = Thumbnail {
            body: Bytes::from_static(b"1234567"),
            hash: [0; 32],
        };
        cache.insert(key(3), &large, 6);
        assert_eq!(cache.bytes, 6);
        assert!(cache.get(key(0)).is_some() && cache.get(key(2)).is_some());
        assert!(cache.get(key(3)).is_none());
    }

    #[tokio::test]
    async fn concurrent_identical_misses_only_render_once() {
        let media = std::env::temp_dir().join(format!("ab-thumb-{}", Uuid::new_v4()));
        fs::create_dir_all(media.join("covers")).unwrap();
        let mut input = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(300, 240)
            .write_to(&mut input, ImageFormat::Png)
            .unwrap();
        let data = input.into_inner();
        let source = Source::new(&Sha256::digest(&data), data.len() as i64, "png").unwrap();
        fs::write(source.original(&media), &data).unwrap();
        let metrics = Metrics::new().unwrap();
        let headers = HeaderMap::new();
        let id = Uuid::new_v4();
        let requests = (0..20).map(|_| {
            get_or_render(
                &metrics,
                Key { source, index: 0 },
                media.clone(),
                1 << 20,
                false,
                id,
                &headers,
            )
        });
        let replies = futures_util::future::try_join_all(requests).await.unwrap();
        fs::remove_dir_all(media).unwrap();
        assert!(replies.iter().all(|result| *result == replies[0]));
        let resized = image::load_from_memory(replies[0].1.as_ref().unwrap()).unwrap();
        assert_eq!((resized.width(), resized.height()), (120, 96));
        assert!(
            metrics
                .render()
                .unwrap()
                .contains("ab_cover_requests_total{result=\"miss\"} 1\n")
        );
    }
}
