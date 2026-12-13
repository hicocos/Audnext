pub(super) mod downloads;
pub(super) mod thumbnails;

use std::path::PathBuf;

use axum::{
    extract::{Extension, Path, State, rejection::PathRejection},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};

use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    Problem, RequestId,
    auth::{Api, uuid},
};
use crate::{
    derived::{self, cache::Observation, integrity::Check},
    pg,
    scan::{cover, media_dir, objects, track_health},
};

pub(super) fn etag(id: Uuid, bytes_hash: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(id.as_bytes());
    hash.update(bytes_hash);
    format!("\"{}\"", cover::path_hash(&hash.finalize()))
}

pub(super) fn source_etag(id: Uuid, bytes_hash: &[u8], cache_key: Option<Uuid>) -> String {
    let mut digest = Sha256::new();
    // The namespace also invalidates source validators issued before repair
    // keys existed, including validators for old browser cache entries.
    digest.update(b"audiobook-source-v2");
    digest.update(bytes_hash);
    digest.update(cache_key.unwrap_or_default().as_bytes());
    etag(id, &digest.finalize())
}

struct Representation {
    etag: String,
    size: i64,
    mime: String,
    path: PathBuf,
    internal: String,
    ranges: bool,
    derived: Option<VerifiedObject>,
}

#[derive(sqlx::FromRow)]
struct VerifiedObject {
    #[sqlx(flatten)]
    observation: Observation,
    sha256: Vec<u8>,
    size_bytes: i64,
}

async fn verify_derived(
    api: &Api,
    path: &std::path::Path,
    object: &VerifiedObject,
) -> Result<(), Problem> {
    match api
        .runtime
        .0
        .derived_integrity
        .check(
            path,
            object.observation.file_id,
            object.size_bytes,
            &object.sha256,
        )
        .await
    {
        Check::Valid => Ok(()),
        Check::Pending => Err(Problem::Unavailable("derived_integrity_pending")),
        Check::Unavailable => {
            derived::cache::report_unavailable(api.runtime.pg(), &object.observation).await?;
            Err(Problem::Gone)
        }
    }
}

pub(super) struct CoverSource {
    hash: Vec<u8>,
    size: i64,
    extension: String,
}

impl CoverSource {
    const ACCESS: &str = "
        FROM media_covers c JOIN media_versions v USING(version_id)
        JOIN catalog_items i USING(item_id)
        JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
        WHERE NOT i.hidden";

    async fn lookup(
        conn: &mut sqlx::PgConnection,
        user: Uuid,
        version: Uuid,
        id: Uuid,
    ) -> Result<Self, Problem> {
        let statement = format!(
            "SELECT c.sha256,c.size_bytes,c.extension {} AND c.version_id=$2 AND c.cover_id=$3",
            Self::ACCESS
        );
        let (hash, size, extension): (Vec<u8>, i32, String) = sqlx::query_as(&statement)
            .bind(user)
            .bind(version)
            .bind(id)
            .fetch_optional(conn)
            .await
            .map_err(pg::Error::from)?
            .ok_or(Problem::Missing)?;
        Ok(Self {
            hash,
            size: size.into(),
            extension,
        })
    }

    pub(super) async fn lookup_current(
        conn: &mut sqlx::PgConnection,
        user: Uuid,
        item: Uuid,
    ) -> Result<(Uuid, Self), Problem> {
        let statement = format!(
            "SELECT c.cover_id,c.sha256,c.size_bytes,c.extension {}
             AND i.item_id=$2 AND i.version_id=c.version_id AND i.cover_id=c.cover_id",
            Self::ACCESS
        );
        let (id, hash, size, extension): (Uuid, Vec<u8>, i32, String) = sqlx::query_as(&statement)
            .bind(user)
            .bind(item)
            .fetch_optional(conn)
            .await
            .map_err(pg::Error::from)?
            .ok_or(Problem::Missing)?;
        Ok((
            id,
            Self {
                hash,
                size: size.into(),
                extension,
            },
        ))
    }

    fn representation(&self, id: Uuid) -> Representation {
        let filename = self.filename();
        Representation {
            etag: etag(id, &self.hash),
            size: self.size,
            mime: self.mime().into(),
            path: cover::folder(&media_dir()).join(&filename),
            internal: format!("covers/{filename}"),
            ranges: true,
            derived: None,
        }
    }

    pub(super) async fn respond(
        &self,
        api: &Api,
        headers: &HeaderMap,
        method: Method,
        id: Uuid,
    ) -> Result<Response, Problem> {
        let (response, _) = self
            .representation(id)
            .respond(api, headers, method, false, false)
            .await?;
        Ok(response)
    }

    fn filename(&self) -> String {
        format!("{}.{}", cover::path_hash(&self.hash), self.extension)
    }

    fn mime(&self) -> &'static str {
        if self.extension == "png" {
            "image/png"
        } else {
            "image/jpeg"
        }
    }
}

pub(super) async fn serve(
    State(api): State<Api>,
    method: Method,
    headers: HeaderMap,
    channel: Option<Extension<super::AppChannel>>,
    request_id: Option<Extension<RequestId>>,
    path: Result<Path<(String, String, String)>, PathRejection>,
) -> Result<Response, Problem> {
    let Path((version, kind, id)) = path.map_err(|_| Problem::Invalid)?;
    let (version, id) = (uuid(&version)?, uuid(&id)?);
    let download = kind == "downloads";
    let audio = match kind.as_str() {
        "covers" | "downloads" => false,
        "tracks" | "artifacts" | "manifests" | "segments" => true,
        _ => return Err(Problem::Missing),
    };
    if audio && !super::playback::playback_channel(channel.as_deref(), &headers) {
        return Err(super::playback::APP_PLAYBACK_REQUIRED);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let dir = media_dir();
    let mut source_object = None;
    let media = match kind.as_str() {
        "covers" => {
            let source = CoverSource::lookup(&mut conn, principal.user_id, version, id).await?;
            source.representation(id)
        }
        "downloads" => {
            let (media, source) =
                downloads::resource(&mut conn, principal.user_id, version, id).await?;
            source_object = source;
            media
        }
        "tracks" => {
            let source =
                SourceTrack::lookup(&mut conn, principal.user_id, version, Some(id), None).await?;
            drop(conn);
            return source
                .stream(
                    &api,
                    &headers,
                    method,
                    version,
                    request_id.map(|Extension(id)| id),
                )
                .await;
        }
        "artifacts" | "manifests" | "segments" => {
            // Validate current permission before distinguishing retired media.
            let playable: Option<bool> = sqlx::query_scalar(
                "SELECT COALESCE(g.can_play,true) FROM media_versions v JOIN catalog_items i USING(item_id)
                 JOIN library_grants g ON g.library_id=i.library_id WHERE v.version_id=$1 AND g.user_id=$2 AND g.can_read AND NOT i.hidden",
            ).bind(version).bind(principal.user_id).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
            match playable {
                None => return Err(Problem::Missing),
                Some(false) => return Err(Problem::Forbidden),
                Some(true) => {}
            }
            let file: VerifiedObject = sqlx::query_as(
                "SELECT f.file_id,o.job_id,j.generation,o.snapshot_id,f.sha256,f.size_bytes
                 FROM derived_outputs o JOIN scan_jobs j USING(job_id) JOIN derived_files f USING(job_id)
                 WHERE o.retired_at IS NULL AND j.version_id=$1 AND f.kind=$3
                   AND CASE WHEN $3='manifests' THEN o.job_id=$2 AND f.file_id=o.snapshot_id ELSE f.file_id=$2 END
                   AND EXISTS (SELECT FROM playback_sessions s WHERE s.target_job_id=o.job_id
                       AND s.user_id=$4 AND s.device_id=$5 AND NOT s.closed
                       AND s.active_until>clock_timestamp() AND s.sync_deadline_at>clock_timestamp())",
            ).bind(version).bind(id).bind(&kind).bind(principal.user_id).bind(principal.device_id)
                .fetch_optional(&mut *conn).await.map_err(pg::Error::from)?.ok_or(Problem::Gone)?;
            let file_id = file.observation.file_id;
            Representation {
                etag: etag(file_id, &file.sha256),
                size: file.size_bytes,
                mime: if kind == "manifests" {
                    "application/vnd.apple.mpegurl"
                } else {
                    "audio/mp4"
                }
                .into(),
                path: derived::object_path(&dir, file_id),
                internal: format!("derived/{file_id}"),
                ranges: kind != "manifests",
                derived: Some(file),
            }
        }
        _ => return Err(Problem::Missing),
    };
    drop(conn);
    let reading_download = download && method == Method::GET;
    let result = media.respond(&api, &headers, method, download, audio).await;
    if matches!(result, Err(Problem::Gone))
        && let Some((hash, size)) = source_object
    {
        track_health::report_unavailable(
            api.runtime.pg(),
            version,
            &hash,
            size,
            request_id.map(|Extension(id)| id.0),
            "MEDIA_GONE",
        )
        .await;
    }
    let (response, full_bytes) = result?;
    if reading_download && response.headers().contains_key("x-accel-redirect") {
        downloads::admit(&api, &headers, &principal, version, full_bytes).await?;
    }
    Ok(response)
}

impl Representation {
    async fn respond(
        self,
        api: &Api,
        headers: &HeaderMap,
        method: Method,
        download: bool,
        audio: bool,
    ) -> Result<(Response, Option<i64>), Problem> {
        if let Some(object) = &self.derived {
            verify_derived(api, &self.path, object).await?;
        } else if !objects::available(&self.path, self.size).await {
            return Err(Problem::Gone);
        }
        let etag = self.etag;
        if not_modified(headers, &etag) {
            return Ok((
                (
                    StatusCode::NOT_MODIFIED,
                    [
                        (header::ETAG, etag.parse::<HeaderValue>().unwrap()),
                        (
                            header::CACHE_CONTROL,
                            HeaderValue::from_static(if audio || download {
                                "private, no-store"
                            } else {
                                "private, no-cache"
                            }),
                        ),
                    ],
                )
                    .into_response(),
                None,
            ));
        }
        let mut range = String::new();
        if self.ranges
            && method == Method::GET
            && header_value(headers, header::IF_RANGE).is_none_or(|value| value == etag)
            && let Some(value) = header_value(headers, header::RANGE)
            && let Some((first, last)) = byte_range(value, self.size)?
        {
            range = format!("{first}-{last}");
        }
        // Every variable in the path is server-derived. The edge forwards the
        // normalized range to the private static file location after auth.
        let internal = format!(
            "/_internal_media/{}?slice={range}&mime={}&digest={}&ranges={}{}",
            self.internal,
            self.mime,
            etag.trim_matches('"'),
            if self.ranges { "bytes" } else { "none" },
            if download {
                "&delivery=attachment"
            } else if audio {
                "&delivery=playback"
            } else {
                ""
            },
        );
        Ok((
            (
                StatusCode::OK,
                [(
                    header::HeaderName::from_static("x-accel-redirect"),
                    internal.parse::<HeaderValue>().unwrap(),
                )],
            )
                .into_response(),
            range.is_empty().then_some(self.size),
        ))
    }
}

fn not_modified(headers: &HeaderMap, etag: &str) -> bool {
    headers.get_all(header::IF_NONE_MATCH).iter().any(|header| {
        header.to_str().is_ok_and(|value| {
            value
                .split(',')
                .map(str::trim)
                .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == etag)
        })
    })
}

fn header_value(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    // Invalid/multiple field values must never make an If-Range conditional hit.
    Some(if values.next().is_some() {
        ""
    } else {
        value.to_str().unwrap_or("")
    })
}

fn byte_range(value: &str, size: i64) -> Result<Option<(i64, i64)>, Problem> {
    let Some((unit, spec)) = value.trim().split_once('=') else {
        return Ok(None);
    };
    if !unit.eq_ignore_ascii_case("bytes") {
        return Ok(None);
    }
    let Some((first, last)) = spec.split_once('-') else {
        return Ok(None);
    };
    if !first
        .bytes()
        .chain(last.bytes())
        .all(|b| b.is_ascii_digit())
    {
        return Ok(None);
    }
    let parse = |s: &str| {
        s.bytes().fold(0i64, |n, b| {
            n.saturating_mul(10).saturating_add(i64::from(b - b'0'))
        })
    };
    let bounds = match (first.is_empty(), last.is_empty()) {
        (true, true) => None,
        (true, false) if parse(last) == 0 => return Err(Problem::Range(size)),
        (true, false) => Some((size.saturating_sub(parse(last)).max(0), size - 1)),
        (false, true) => Some((parse(first), size - 1)),
        (false, false) => {
            // Compare the decimal strings if both numbers overflow the machine length.
            let (start, end) = (first.trim_start_matches('0'), last.trim_start_matches('0'));
            if start.len() > end.len() || (start.len() == end.len() && start > end) {
                return Ok(None);
            }
            Some((parse(first), parse(last).min(size - 1)))
        }
    };
    if bounds.is_some_and(|(first, _)| first >= size) {
        return Err(Problem::Range(size));
    }
    Ok(bounds)
}

#[derive(sqlx::FromRow)]
pub(super) struct SourceTrack {
    track_id: Uuid,
    sha256: Vec<u8>,
    size_bytes: i64,
    content_type: Option<String>,
    playable: bool,
    snapshot_cache_key: Option<Uuid>,
    snapshot_unavailable: bool,
}

impl SourceTrack {
    pub(super) async fn lookup(
        conn: &mut sqlx::PgConnection,
        user: Uuid,
        version: Uuid,
        track: Option<Uuid>,
        ordinal: Option<i32>,
    ) -> Result<Self, Problem> {
        let source: Self = sqlx::query_as(
            "SELECT t.track_id,t.sha256,t.size_bytes,f.content_type,COALESCE(g.can_play,true) AS playable,
                    c.snapshot_cache_key,c.snapshot_unavailable
             FROM media_tracks t JOIN media_versions v USING(version_id)
             JOIN media_snapshot_access c ON c.sha256=t.sha256 AND c.size_bytes=t.size_bytes
             JOIN catalog_items i USING(item_id)
             JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$3 AND g.can_read
             LEFT JOIN media_formats f ON (f.sha256,f.size_bytes,f.stream_index)=(t.sha256,t.size_bytes,t.stream_index)
             WHERE t.version_id=$1 AND (t.track_id=$2 OR t.ordinal=$4) AND NOT i.hidden",
        )
        .bind(version)
        .bind(track)
        .bind(user)
        .bind(ordinal)
        .fetch_optional(conn)
        .await
        .map_err(pg::Error::from)?
        .ok_or(Problem::Missing)?;
        if !source.playable {
            return Err(Problem::Forbidden);
        }
        if source.snapshot_unavailable || source.content_type.is_none() {
            return Err(Problem::Gone);
        }
        Ok(source)
    }

    fn representation(&self, dir: &std::path::Path) -> Representation {
        Representation {
            path: objects::path(dir, &self.sha256, self.size_bytes),
            internal: format!("tracks/{}", objects::name(&self.sha256, self.size_bytes)),
            etag: source_etag(self.track_id, &self.sha256, self.snapshot_cache_key),
            size: self.size_bytes,
            mime: self
                .content_type
                .clone()
                .expect("validated source content type"),
            ranges: true,
            derived: None,
        }
    }

    pub(super) async fn stream(
        self,
        api: &Api,
        headers: &HeaderMap,
        method: Method,
        version: Uuid,
        request_id: Option<RequestId>,
    ) -> Result<Response, Problem> {
        let result = self
            .representation(&media_dir())
            .respond(api, headers, method, false, true)
            .await;
        if matches!(result, Err(Problem::Gone)) {
            track_health::report_unavailable(
                api.runtime.pg(),
                version,
                &self.sha256,
                self.size_bytes,
                request_id.map(|id| id.0),
                "MEDIA_GONE",
            )
            .await;
        }
        result.map(|(response, _)| response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validators_match_lists_and_weak_tags_but_not_substrings() {
        let mut headers = HeaderMap::new();
        headers.append(header::IF_NONE_MATCH, "\"abc1234\"".parse().unwrap());
        assert!(!not_modified(&headers, "\"abc123\""));
        headers.append(
            header::IF_NONE_MATCH,
            "\"other\", W/\"abc123\"".parse().unwrap(),
        );
        assert!(not_modified(&headers, "\"abc123\""));
        headers.insert(header::IF_NONE_MATCH, "*".parse().unwrap());
        assert!(not_modified(&headers, "\"another\""));
    }

    #[test]
    fn single_ranges_handle_suffixes_long_decimals_and_unsatisfiable_offsets() {
        let ranges = [
            ("bytes=0-0", Some((0, 0))),
            ("bytes=-2", Some((8, 9))),
            ("bytes=2-", Some((2, 9))),
            ("bytes=2-999999999999999999999999999", Some((2, 9))),
            ("bytes=-99999999999999999999999999", Some((0, 9))),
            ("bytes=4-2", None),
            ("bytes=4-5,6-7", None),
            ("bytes=9x-10", None),
            ("other=1-3", None),
        ];
        for (value, expected) in ranges {
            assert_eq!(byte_range(value, 10).unwrap(), expected);
        }
        for value in ["bytes=10-", "bytes=-0", "bytes=99999999999999999999999999-"] {
            assert!(matches!(byte_range(value, 10), Err(Problem::Range(10))));
        }
    }
}
