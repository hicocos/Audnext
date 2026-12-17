//! Temporary references for image hosts where a browser cannot reliably
//! read the pixels. A reference never grants access by itself. The handler
//! also requires the original operator and entity and rechecks visibility.
//! Do not accept client-supplied URLs, follow redirects or store images.
use std::{collections::VecDeque, io::Cursor, sync::Mutex, time::Instant};

use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder,
};

use super::*;

struct Ticket {
    expires: Instant,
    user: Uuid,
    entity: Uuid,
    token: Uuid,
    url: Url,
}

const LIFE: Duration = Duration::from_secs(180);
static TICKETS: Mutex<VecDeque<Ticket>> = Mutex::new(VecDeque::new());
static DOWNLOADS: Semaphore = Semaphore::const_new(6);
static DECODERS: Semaphore = Semaphore::const_new(2);

fn trusted(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let path = url.path();
    match url.host_str()? {
        "lain.bgm.tv"
            if (path.starts_with("/pic/crt/")
                || path.starts_with("/r/400/pic/crt/")
                || path.starts_with("/r/100/pic/crt/"))
                && path.contains("_prsn_") =>
        {
            Some(url)
        }
        "upload.wikimedia.org" | "thumb.wikimedia.org" if path.starts_with("/wikipedia/") => {
            Some(url)
        }
        "qidian.qpic.cn" if yuewen::photo(&url) => Some(url),
        "cdn.qimao.com" if qimao::photo(&url) => Some(url),
        _ if qidian::photo(&url) || heiyan::photo(&url) || kujiang::photo(&url) => Some(url),
        _ if narrators::xm_photo(&url) => Some(url),
        "pic.qtfm.cn" if profiles::radio_photo(&url) => Some(url),
        host if people::BAIKE_MEDIA.contains(&host)
            && path.starts_with("/tos-cn-i-")
            && path.ends_with(".image") =>
        {
            Some(url)
        }
        host if profiles::sina_host(host) && profiles::sina_photo(&url) => Some(url),
        "static.zongheng.com" if authors::zongheng_photo(&url) => Some(url),
        _ => None,
    }
}

pub(in crate::http) fn issue(user: Uuid, entity: Uuid, results: &mut Results) {
    let mut tickets = TICKETS.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    while tickets.front().is_some_and(|t| t.expires <= now) {
        tickets.pop_front();
    }
    for item in &mut results.items {
        let Some(url) = trusted(&item.image_url) else {
            continue;
        };
        let token = Uuid::new_v4();
        item.preview_id = Some(token);
        if tickets.len() >= 512 {
            tickets.pop_front();
        }
        tickets.push_back(Ticket {
            expires: now + LIFE,
            user,
            entity,
            token,
            url,
        });
    }
}

fn resolve(user: Uuid, entity: Uuid, token: Uuid) -> Result<Url, Problem> {
    let tickets = TICKETS.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    tickets
        .iter()
        .rev()
        .find(|t| t.token == token && t.user == user && t.entity == entity && t.expires > now)
        .map(|t| t.url.clone())
        .ok_or(Problem::Missing)
}

// Use only a second public host belonging to the same provider for
// the exact image object. Never forward signed query parameters to a
// different host, and never follow a redirect from an image response.
fn alternate(url: &Url) -> Option<Url> {
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let host = match url.host_str()? {
        "b-new.heiyanimg.com" if heiyan::photo(url) => "b.heiyanimg.com",
        host if people::BAIKE_MEDIA.contains(&host)
            && url.query().is_none()
            && url.path().starts_with("/tos-cn-i-")
            && url.path().ends_with(".image") =>
        {
            if host == "p9-sdbk2-media.byteimg.com" {
                "p3-sdbk2-media.byteimg.com"
            } else {
                "p9-sdbk2-media.byteimg.com"
            }
        }
        _ => return None,
    };
    let mut other = url.clone();
    other.set_host(Some(host)).ok()?;
    Some(other)
}

async fn download(url: Url) -> Result<reqwest::Response, Problem> {
    let Some(other) = alternate(&url) else {
        return public_get(url.as_str(), &[]).await;
    };
    let client = HTTP.as_ref().map_err(|_| UNAVAILABLE)?;
    // Keep one permit and the same overall deadline. Any HTTP response
    // (including denial, challenge or rate limit) ends the attempt.
    match timeout(Duration::from_secs(3), client.get(url).send()).await {
        Ok(Ok(response)) => return Ok(response),
        Ok(Err(e)) if !e.is_timeout() && !e.is_connect() => return Err(UNAVAILABLE),
        _ => {}
    }
    client.get(other).send().await.map_err(|e| {
        if e.is_timeout() {
            SOURCE_TIMEOUT
        } else {
            UNAVAILABLE
        }
    })
}

pub(in crate::http) async fn load(
    user: Uuid,
    entity: Uuid,
    token: Uuid,
) -> Result<Vec<u8>, Problem> {
    let url = resolve(user, entity, token)?;
    timeout(TIMEOUT, async {
        let bytes = {
            let _permit = DOWNLOADS.acquire().await.map_err(|_| UNAVAILABLE)?;
            let response = download(url).await?;
            body(response, 5 * 1024 * 1024).await?
        };
        let permit = DECODERS.acquire().await.map_err(|_| UNAVAILABLE)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            sanitize(&bytes)
        })
        .await
        .map_err(|_| UNAVAILABLE)?
    })
    .await
    .map_err(|_| SOURCE_TIMEOUT)?
}

// Decode under the same pixel and memory budgets as cover thumbnails.
// Return a fresh JPEG, never remote markup, arbitrary bytes or embedded EXIF.
fn sanitize(bytes: &[u8]) -> Result<Vec<u8>, Problem> {
    let format = image::guess_format(bytes).map_err(|_| UNAVAILABLE)?;
    if !matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
    ) {
        return Err(UNAVAILABLE);
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| UNAVAILABLE)?;
    let (w, h) = decoder.dimensions();
    if w < 32 || h < 32 || decoder.total_bytes() > 64 * 1024 * 1024 {
        return Err(UNAVAILABLE);
    }
    let orientation = decoder.orientation().map_err(|_| UNAVAILABLE)?;
    let mut bitmap = DynamicImage::from_decoder(decoder).map_err(|_| UNAVAILABLE)?;
    bitmap.apply_orientation(orientation);
    let small = if w.max(h) > 768 {
        bitmap.thumbnail(768, 768)
    } else {
        bitmap
    };
    let rgb = if small.color().has_alpha() {
        let mut background = image::RgbaImage::from_pixel(
            small.width(),
            small.height(),
            image::Rgba([247, 248, 245, 255]),
        );
        image::imageops::overlay(&mut background, &small.to_rgba8(), 0, 0);
        DynamicImage::ImageRgba8(background).into_rgb8()
    } else {
        small.into_rgb8()
    };
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&rgb)
        .map_err(|_| UNAVAILABLE)?;
    Ok(jpeg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_preserves_the_exact_object_and_accepts_no_user_hosts() {
        let raw = "https://p3-sdbk2-media.byteimg.com/tos-cn-i-abc/test.image";
        let changed = alternate(&trusted(raw).unwrap()).unwrap();
        assert_eq!(
            changed.as_str(),
            "https://p9-sdbk2-media.byteimg.com/tos-cn-i-abc/test.image"
        );
        assert_eq!(alternate(&changed).unwrap().as_str(), raw);
        let cover = "https://b-new.heiyanimg.com/people/11.jpg@!ul?2";
        assert_eq!(
            alternate(&trusted(cover).unwrap()).unwrap().as_str(),
            "https://b.heiyanimg.com/people/11.jpg@!ul?2"
        );
        for bad in [
            "https://p3-sdbk2-media.byteimg.com/other/test.image",
            "https://p3-sdbk2-media.byteimg.com/tos-cn-i-abc/test.image?token=private",
            "https://p3-sdbk2-media.byteimg.com.invalid/tos-cn-i-a/test.image",
            "https://b-new.heiyanimg.com/people/11.jpg@!ul?token=x",
            "https://b-new.heiyanimg.com/book/11.jpg@!ul?2",
            "https://user@b-new.heiyanimg.com/people/11.jpg@!ul?1",
            "http://b-new.heiyanimg.com/people/11.jpg@!ul?1",
        ] {
            assert!(alternate(&Url::parse(bad).unwrap()).is_none());
        }
    }

    #[test]
    fn no_user_links_and_no_cross_entity_reuse() {
        let url = "https://lain.bgm.tv/pic/crt/l/01/02/12_prsn_id.jpg";
        for other in [
            "http://lain.bgm.tv/pic/crt/l/01/02/12_prsn_id.jpg",
            "https://lain.bgm.tv.other.invalid/pic/crt/l/01/02/12_prsn_id.jpg",
            "https://example.org/image.jpg",
            "https://user@lain.bgm.tv/pic/crt/l/id_prsn_x.jpg",
            "https://upload.wikimedia.org/a.jpg",
            "https://p3-sdbk2-media.byteimg.com/settings/other.image",
            "https://p3-sdbk2-media.byteimg.com/tos-cn-i-abc/other.html",
            "https://127.0.0.1/pic/crt/l/a_prsn_b.jpg",
            "https://lain.bgm.tv:234/pic/crt/l/a_prsn_b.jpg",
            "https://lain.bgm.tv/pic/crt/../../a_prsn_b.png",
        ] {
            assert!(trusted(other).is_none(), "{other}");
        }
        assert!(trusted("https://p3-sdbk2-media.byteimg.com/tos-cn-i-abc/123.image").is_some());
        for candidate in [
            "https://imagev2.xmcdn.com/group88/M09/9F/5B/portrait.jpg",
            "https://imagev2.xmcdn.com/storages/channel/52/06/portrait.jpeg!op_type=5&upload_type=header",
        ] {
            assert!(trusted(candidate).is_some());
        }
        for invalid in [
            "https://imagev2.xmcdn.com.invalid/group1/photo.jpg",
            "https://imagev2.xmcdn.com/common/default/photo.jpg",
            "https://imagev2.xmcdn.com/group1/track.mp3",
            "https://imagev2.xmcdn.com/storages/file.html",
        ] {
            assert!(trusted(invalid).is_none());
        }
        let user = Uuid::new_v4();
        let person = Uuid::new_v4();
        let mut results = Results {
            items: vec![Candidate {
                name: "山月".into(),
                detail: "作者".into(),
                image_url: url.into(),
                source_url: "link".into(),
                credit_url: None,
                preview_id: None,
            }],
            matched_title: None,
            next_page: None,
            through_page: None,
        };
        issue(user, person, &mut results);
        let token = results.items[0].preview_id.unwrap();
        assert_eq!(resolve(user, person, token).unwrap().as_str(), url);
        assert!(resolve(Uuid::new_v4(), person, token).is_err());
        assert!(resolve(user, Uuid::new_v4(), token).is_err());
        assert!(resolve(user, person, Uuid::new_v4()).is_err());
        TICKETS
            .lock()
            .unwrap()
            .iter_mut()
            .find(|t| t.token == token)
            .unwrap()
            .expires = Instant::now();
        assert!(resolve(user, person, token).is_err());
    }

    #[test]
    fn returns_only_decoded_pixels_with_original_aspect_ratio() {
        assert!(sanitize(b"<svg>html</svg>").is_err());
        let mut encoded = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(10, 10)
            .write_to(&mut encoded, ImageFormat::Png)
            .unwrap();
        assert!(sanitize(encoded.get_ref()).is_err());
        let mut encoded = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(1024, 512)
            .write_to(&mut encoded, ImageFormat::Png)
            .unwrap();
        let mut input = encoded.into_inner();
        input.extend_from_slice(b"discard me");
        let clean = sanitize(&input).unwrap();
        assert!(!clean.ends_with(b"discard me"));
        let reader = ImageReader::new(Cursor::new(clean))
            .with_guessed_format()
            .unwrap();
        assert_eq!(reader.format(), Some(ImageFormat::Jpeg));
        assert_eq!(reader.into_dimensions().unwrap(), (768, 384));
    }
}
