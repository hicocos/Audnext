pub(in crate::http) mod archive;
use axum::{Json, http::StatusCode};
use serde::Serialize;
use sqlx::{Connection, PgConnection, Postgres, pool::PoolConnection};

use super::*;
use crate::pg::{Pg, catalog::MAX_SAFE, playback};

const NOT_READY: Problem = Problem::Domain(
    StatusCode::CONFLICT,
    "DOWNLOAD_NOT_READY",
    "完整文件尚未发布",
);

async fn authorize(
    conn: &mut PgConnection,
    user: Uuid,
    version: Uuid,
    item: Option<Uuid>,
    admission: Option<Channel>,
) -> Result<Uuid, Problem> {
    let query = "SELECT i.item_id,d.user_id IS NOT NULL
         FROM media_versions v JOIN catalog_items i USING(item_id)
         JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
         LEFT JOIN library_downloaders d ON d.library_id=g.library_id AND d.user_id=g.user_id
         WHERE v.version_id=$2 AND ($3::uuid IS NULL OR v.item_id=$3) AND NOT i.hidden";
    let statement = if let Some(channel) = admission {
        let current = if channel == Channel::Audiobookshelf {
            " AND i.version_id=v.version_id"
        } else {
            ""
        };
        format!("{query}{current} FOR SHARE OF i")
    } else {
        query.to_owned()
    };
    let (item, allowed): (Uuid, bool) = sqlx::query_as(&statement)
        .bind(user)
        .bind(version)
        .bind(item)
        .fetch_optional(conn)
        .await
        .map_err(pg::Error::from)?
        .ok_or(Problem::Missing)?;
    if !allowed {
        return Err(Problem::Forbidden);
    }
    Ok(item)
}

#[derive(sqlx::FromRow)]
struct Download {
    resource_id: Uuid,
    track_id: Uuid,
    sha256: Vec<u8>,
    size_bytes: i64,
    mime: String,
    job_id: Option<Uuid>,
    generation: Option<i64>,
    snapshot_cache_key: Option<Uuid>,
    source_key: Option<Uuid>,
    snapshot_unavailable: bool,
}

#[derive(Serialize)]
pub(in crate::http) struct Manifest {
    item_id: Uuid,
    media_version_id: Uuid,
    timeline: playback::Timeline,
    offline_valid_until: chrono::DateTime<chrono::Utc>,
    files: Vec<ManifestFile>,
}

#[derive(Serialize)]
struct ManifestFile {
    resource_id: Uuid,
    track_ids: [Uuid; 1],
    url: String,
    content_type: String,
    length_bytes: i64,
    etag: String,
    sha256: String,
}

impl ManifestFile {
    fn source(version: Uuid, track: &playback::Track) -> Result<Self, Problem> {
        let id = track.track_id;
        Ok(Self {
            resource_id: id,
            track_ids: [id],
            url: format!("/api/v1/media/{version}/downloads/{id}"),
            content_type: track.content_type.clone().ok_or(NOT_READY)?,
            length_bytes: track.size_bytes,
            etag: source_etag(id, &track.sha256, track.snapshot_cache_key),
            sha256: cover::path_hash(&track.sha256),
        })
    }

    fn archive(version: Uuid, file: Download) -> Self {
        let id = file.resource_id;
        Self {
            resource_id: id,
            track_ids: [file.track_id],
            url: format!("/api/v1/media/{version}/downloads/{id}"),
            etag: file.etag(),
            content_type: file.mime,
            length_bytes: file.size_bytes,
            sha256: cover::path_hash(&file.sha256),
        }
    }
}

impl Download {
    fn etag(&self) -> String {
        if self.job_id.is_some() {
            etag(self.resource_id, &self.sha256)
        } else {
            source_etag(self.resource_id, &self.sha256, self.snapshot_cache_key)
        }
    }

    fn verification(&self, job_id: Uuid) -> Result<VerifiedObject, Problem> {
        Ok(VerifiedObject {
            observation: Observation {
                file_id: self.resource_id,
                job_id,
                generation: self
                    .generation
                    .ok_or(Problem::Unavailable("derived_metadata"))?,
                snapshot_id: None,
            },
            sha256: self.sha256.clone(),
            size_bytes: self.size_bytes,
        })
    }

    fn representation(&self, dir: &std::path::Path) -> Result<Representation, Problem> {
        let (path, internal, derived) = if let Some(job) = self.job_id {
            (
                derived::object_path(dir, self.resource_id),
                format!("derived/{}", self.resource_id),
                Some(self.verification(job)?),
            )
        } else {
            (
                objects::path(dir, &self.sha256, self.size_bytes),
                format!("tracks/{}", objects::name(&self.sha256, self.size_bytes)),
                None,
            )
        };
        Ok(Representation {
            etag: self.etag(),
            size: self.size_bytes,
            mime: self.mime.clone(),
            path,
            original: self.source_key.map(|key| (self.track_id, key)),
            internal,
            ranges: true,
            derived,
        })
    }
}

async fn source_available(
    pg: &Pg,
    timeline: &playback::Timeline,
    request_id: Option<Uuid>,
) -> Result<bool, Problem> {
    let eligible = |track: &playback::Track| {
        !track.snapshot_unavailable
            && track.content_type.is_some()
            && (1..=MAX_SAFE).contains(&track.size_bytes)
            && track.sha256.len() == 32
    };
    let tracks = timeline
        .tracks
        .iter()
        .filter(|t| eligible(t) && t.source_key.is_none())
        .map(|t| (t.sha256.as_slice(), t.size_bytes));
    if let Some((hash, size)) = objects::first_missing(&media_dir(), tracks)
        .await
        .map_err(|_| Problem::Unavailable("track_store"))?
    {
        // Report one newly observed missing object per manifest request.
        track_health::report_unavailable(
            pg,
            timeline.media_version_id,
            hash,
            size,
            request_id,
            "MEDIA_GONE",
        )
        .await;
        return Ok(false);
    }
    Ok(timeline.tracks.iter().all(eligible))
}

pub(in crate::http) async fn manifest(
    State(api): State<Api>,
    channel: Option<Extension<crate::http::AppChannel>>,
    headers: HeaderMap,
    request_id: Option<Extension<RequestId>>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Manifest>, Problem> {
    let Path((item, version)) = path.map_err(|_| Problem::Invalid)?;
    let (item, version) = (uuid(&item)?, uuid(&version)?);
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Channel::native(channel.as_deref(), &headers, &principal)
        .download(&mut conn)
        .await?;
    authorize(&mut conn, principal.user_id, version, Some(item), None).await?;
    let timeline = playback::timeline(&mut conn, item, version).await?;
    if !timeline.complete() {
        return Err(NOT_READY);
    }
    drop(conn);
    let available_source = source_available(
        api.runtime.pg(),
        &timeline,
        request_id.map(|Extension(id)| id.0),
    )
    .await?;
    let files = if available_source {
        timeline
            .tracks
            .iter()
            .map(|track| ManifestFile::source(version, track))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
        Channel::native(channel.as_deref(), &headers, &principal)
            .download(&mut conn)
            .await?;
        authorize(&mut conn, principal.user_id, version, Some(item), None).await?;
        let archives: Vec<Download> = sqlx::query_as(
            "WITH archive AS (
                SELECT j.job_id,j.generation,j.result_artifact_ids FROM scan_jobs j JOIN derived_outputs o USING(job_id)
                WHERE j.version_id=$1 AND j.state='succeeded' AND o.retired_at IS NULL
                  AND j.mode='mp4' AND j.generation_spec->'output'->>'format'='mp4' AND NOT o.detached
                ORDER BY j.ended_at DESC,j.job_id DESC LIMIT 1
             ), published AS MATERIALIZED (
                SELECT job_id,generation,unnest(result_artifact_ids) AS file_id FROM archive
             )
             SELECT f.file_id AS resource_id,t.track_id,f.sha256,f.size_bytes,'audio/mp4' AS mime,a.job_id,a.generation,
               NULL::uuid AS snapshot_cache_key,false AS snapshot_unavailable,NULL::uuid AS source_key
             FROM published a JOIN derived_files f USING(job_id,generation,file_id)
             JOIN media_tracks t ON t.track_id=f.track_id AND t.version_id=$1 AND t.offset_ms=f.origin_ms
             WHERE f.kind='artifacts'
             ORDER BY t.ordinal",
        ).bind(version).fetch_all(&mut *conn).await.map_err(pg::Error::from)?;
        if archives.len() != timeline.tracks.len()
            || !archives
                .iter()
                .zip(&timeline.tracks)
                .all(|(f, t)| f.track_id == t.track_id)
        {
            if timeline.tracks.iter().all(|t| t.content_type.is_some()) {
                return Err(Problem::Gone);
            }
            let published: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM scan_jobs WHERE version_id=$1 AND state='succeeded'
                   AND mode='mp4' AND generation_spec->'output'->>'format'='mp4' AND cardinality(result_artifact_ids)>0)",
            )
            .bind(version)
            .fetch_one(&mut *conn)
            .await
            .map_err(pg::Error::from)?;
            return Err(if published { Problem::Gone } else { NOT_READY });
        }
        drop(conn);
        let dir = media_dir();
        api.runtime.0.derived_integrity.note_archive(archives.len());
        for page in archives.chunks(128) {
            let files = page
                .iter()
                .map(|file| (file.resource_id, file.size_bytes, file.sha256.as_slice()));
            if api
                .runtime
                .0
                .derived_integrity
                .verified_page(&dir, files)
                .await
            {
                continue;
            }
            for file in page {
                let job = file
                    .job_id
                    .ok_or(Problem::Unavailable("derived_metadata"))?;
                verify_derived(
                    &api,
                    &derived::object_path(&dir, file.resource_id),
                    &file.verification(job)?,
                )
                .await?;
            }
        }
        archives
            .into_iter()
            .map(|file| ManifestFile::archive(version, file))
            .collect()
    };
    // File checks can outlive a permission change. Check the credential and
    // download grant again before issuing a portable offline authorization.
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Channel::native(channel.as_deref(), &headers, &principal)
        .download(&mut conn)
        .await?;
    authorize(&mut conn, principal.user_id, version, Some(item), None).await?;
    drop(conn);
    let window = chrono::Utc::now() + chrono::TimeDelta::days(30);
    let offline_valid_until = principal
        .membership_expires_at
        .filter(|_| !principal.is_operator)
        .map_or(window, |expiry| expiry.min(window));
    Ok(Json(Manifest {
        item_id: item,
        media_version_id: version,
        timeline: timeline.display_names(),
        offline_valid_until,
        files,
    }))
}

// Direct-play eligibility also tests timestamps and stream layout. An ABS
// file download is an attachment of the authorized original, even when a
// player cannot seek it directly. Never put an untrusted probe string in a
// header or pass a client-supplied extension to the internal media location.
pub(in crate::http) fn abs_format(container: Option<&str>) -> (&'static str, &'static str) {
    match container {
        Some("mp3") => ("audio/mpeg", ".mp3"),
        Some("mp4") => ("audio/mp4", ".m4a"),
        Some("flac") => ("audio/flac", ".flac"),
        Some("ogg") => ("audio/ogg", ".ogg"),
        Some("wav") => ("audio/wav", ".wav"),
        Some("aac") => ("audio/aac", ".aac"),
        Some("matroska") => ("audio/x-matroska", ".mka"),
        Some("aiff") => ("audio/aiff", ".aiff"),
        Some("asf") => ("audio/x-ms-wma", ".wma"),
        Some("caf") => ("audio/x-caf", ".caf"),
        _ => ("application/octet-stream", ".bin"),
    }
}

pub(in crate::http) async fn abs_download(
    State(api): State<Api>,
    Extension(principal): Extension<pg::identity::Principal>,
    method: Method,
    headers: HeaderMap,
    request_id: Option<Extension<RequestId>>,
    Path((item, ino)): Path<(String, String)>,
    route: axum::extract::MatchedPath,
) -> Result<Response, Problem> {
    let item = uuid(&item).map_err(|_| Problem::Missing)?;
    let track = uuid(&ino).map_err(|_| Problem::Missing)?;
    let mut conn = api.runtime.pg().acquire().await?;
    // The public ino must be a track of THIS item's current edition. Never
    // interpret it as a physical path, a derived object ID or a session URL.
    let (version,container,ordinal,label): (Uuid,Option<String>,i32,Option<String>) = sqlx::query_as(
        "SELECT i.version_id,f.container,t.ordinal,t.label FROM catalog_items i JOIN media_tracks t ON t.version_id=i.version_id
         LEFT JOIN media_formats f ON (f.sha256,f.size_bytes,f.stream_index)=(t.sha256,t.size_bytes,t.stream_index)
         JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
         WHERE i.item_id=$2 AND NOT i.hidden AND t.track_id=$3",
    )
    .bind(principal.user_id)
    .bind(item)
    .bind(track)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    if !route.as_str().ends_with("/download") {
        // Some clients construct a file URL instead of using contentUrl. A
        // direct session only covers this device, item and current edition.
        let live:bool=sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM playback_sessions s JOIN abs_playback_logins a USING(session_id)
              WHERE s.user_id=$1 AND s.device_id=$2 AND s.item_id=$3 AND a.family_id=$5
              AND version_id=$4 AND media_channel='audiobookshelf' AND playback_mode='direct'
              AND NOT closed AND active_until>clock_timestamp() AND sync_deadline_at>clock_timestamp())")
            .bind(principal.user_id).bind(principal.device_id).bind(item).bind(version).bind(principal.family_id)
            .fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
        if live {
            Channel::Audiobookshelf.playback(&mut conn).await?;
            let source =
                SourceTrack::lookup(&mut conn, principal.user_id, version, Some(track), None)
                    .await?;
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
    }
    let response = Delivery {
        api,
        headers,
        client: Channel::Audiobookshelf,
        principal,
        method,
        request_id,
    }
    .send(
        conn,
        version,
        track,
        Some(abs_format(container.as_deref()).0),
    )
    .await?;
    let name = playback::names::filename(
        label.as_deref(),
        ordinal,
        abs_format(container.as_deref()).1,
    );
    named(response, &name)
}

fn named(mut response: Response, name: &str) -> Result<Response, Problem> {
    if response.status().is_success() {
        // The private edge redirect needs the same header as a pinned original.
        let value = url::form_urlencoded::byte_serialize(name.as_bytes())
            .collect::<String>()
            .replace('+', "%20");
        let headers = response.headers_mut();
        if let Some(redirect) = headers.get("x-accel-redirect") {
            let path = redirect.to_str().map_err(|_| Problem::Invalid)?;
            headers.insert(
                "x-accel-redirect",
                format!("{path}&filename={value}")
                    .parse()
                    .map_err(|_| Problem::Invalid)?,
            );
        } else {
            headers.insert(
                header::CONTENT_DISPOSITION,
                format!("attachment; filename*=UTF-8''{value}")
                    .parse()
                    .map_err(|_| Problem::Invalid)?,
            );
        }
    }
    Ok(response)
}

pub(super) struct Delivery {
    pub api: Api,
    pub headers: HeaderMap,
    pub client: Channel,
    pub principal: pg::identity::Principal,
    pub method: Method,
    pub request_id: Option<Extension<RequestId>>,
}

impl Delivery {
    pub async fn send(
        self,
        mut conn: PoolConnection<Postgres>,
        version: Uuid,
        id: Uuid,
        attachment_type: Option<&'static str>,
    ) -> Result<Response, Problem> {
        self.client.download(&mut conn).await?;
        let (media, source) = resource(
            &mut conn,
            self.principal.user_id,
            version,
            id,
            attachment_type,
        )
        .await?;
        drop(conn);
        let reading = self.method == Method::GET;
        let result = media
            .respond(&self.api, &self.headers, self.method, true, false)
            .await;
        if matches!(result, Err(Problem::Gone))
            && let Some((hash, size)) = source
        {
            track_health::report_unavailable(
                self.api.runtime.pg(),
                version,
                &hash,
                size,
                self.request_id.map(|Extension(id)| id.0),
                "MEDIA_GONE",
            )
            .await;
        }
        let (response, full_bytes) = result?;
        if reading && response.status().is_success() {
            admit(
                &self.api,
                &self.headers,
                &self.principal,
                self.client,
                &[version],
                full_bytes,
            )
            .await?;
        }
        Ok(response)
    }
}

async fn resource(
    conn: &mut PgConnection,
    user: Uuid,
    version: Uuid,
    id: Uuid,
    attachment_type: Option<&str>,
) -> Result<(Representation, Option<(Vec<u8>, i64)>), Problem> {
    authorize(conn, user, version, None, None).await?;
    let file: Option<Download> = sqlx::query_as(
        "SELECT t.track_id AS resource_id,t.track_id,t.sha256,t.size_bytes,COALESCE($3::text,f.content_type) AS mime,
           NULL::uuid AS job_id,NULL::bigint AS generation,
           t.snapshot_cache_key,t.snapshot_unavailable,t.source_key
         FROM media_track_access t
         LEFT JOIN media_formats f USING(sha256,size_bytes,stream_index)
         WHERE t.version_id=$1 AND t.track_id=$2 AND ($3 IS NOT NULL OR f.content_type IS NOT NULL)
         UNION ALL
         SELECT f.file_id,f.track_id,f.sha256,f.size_bytes,'audio/mp4',j.job_id,j.generation,NULL::uuid,false,NULL::uuid
         FROM scan_jobs j JOIN derived_outputs o USING(job_id) JOIN derived_files f USING(job_id)
         JOIN media_tracks t ON t.track_id=f.track_id AND t.version_id=j.version_id AND t.offset_ms=f.origin_ms
         WHERE j.version_id=$1 AND j.state='succeeded' AND o.retired_at IS NULL
           AND j.mode='mp4' AND j.generation_spec->'output'->>'format'='mp4'
           AND $3 IS NULL AND f.file_id=$2 AND f.kind='artifacts' AND f.generation=j.generation AND f.file_id=ANY(j.result_artifact_ids)",
    ).bind(version).bind(id).bind(attachment_type).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
    if let Some(file) = file {
        if file.snapshot_unavailable {
            return Err(Problem::Gone);
        }
        let media = file.representation(&media_dir())?;
        let source = (file.job_id.is_none() && file.source_key.is_none())
            .then_some((file.sha256, file.size_bytes));
        return Ok((media, source));
    }
    let retired: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM scan_jobs WHERE version_id=$1 AND mode='mp4' AND generation_spec->'output'->>'format'='mp4'
           AND state='succeeded' AND $2=ANY(result_artifact_ids))",
    )
    .bind(version)
    .bind(id)
    .fetch_one(conn)
    .await
    .map_err(pg::Error::from)?;
    Err(if retired {
        Problem::Gone
    } else {
        Problem::Missing
    })
}

async fn admit(
    api: &Api,
    headers: &HeaderMap,
    principal: &pg::identity::Principal,
    client: Channel,
    versions: &[Uuid],
    full_bytes: Option<i64>,
) -> Result<(), Problem> {
    let journal_error = Problem::Unavailable("download_edge");
    let edge = api.runtime.download_edge().ok_or(journal_error)?;
    let edge_request = |name| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .ok_or(journal_error)
    };
    let id =
        Uuid::parse_str(edge_request("x-audiobook-edge-request")?).map_err(|_| journal_error)?;
    let pid = edge_request("x-audiobook-edge-worker")?
        .parse()
        .map_err(|_| journal_error)?;
    let transfer = edge.transfer(id, pid).await.map_err(|_| journal_error)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    if client == Channel::Audiobookshelf {
        // Serialize with plugin disable and account changes before handing
        // any bytes to the edge. Native cookie downloads remain GET requests.
        api.lock_write(&mut tx, headers, principal).await?;
    } else {
        let credential = api.credential(headers, false, false)?;
        pg::accounts::lock_user(&mut tx, principal.user_id).await?;
        api.authenticate_credential(&mut tx, &credential).await?;
    }
    media_access::lock(&mut tx).await?;
    client.download(&mut tx).await?;
    let family = if client == Channel::Audiobookshelf {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT $2::uuid FROM devices WHERE device_id=$1 AND plugin_id='audiobookshelf'
               AND abs_installation IS NULL",
        )
        .bind(principal.device_id)
        .bind(principal.family_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(pg::Error::from)?
    } else {
        None
    };
    // Every book in a ZIP consumes exactly the same reservation as a
    // single-book download. No bytes are handed off on partial admission.
    let (limit, seconds, maintenance, occupied, existing): (i32,i32,bool,i64,i64) = sqlx::query_as(
        "SELECT download_limit,download_seconds,maintenance,
            (SELECT count(*) FROM active_account_downloads WHERE user_id=$1),
            (SELECT count(*) FROM active_account_downloads WHERE user_id=$1 AND device_id=$2 AND version_id=ANY($3)
               AND abs_family_id IS NOT DISTINCT FROM $4)
         FROM account_limits($1) CROSS JOIN site_rules",
    ).bind(principal.user_id).bind(principal.device_id).bind(versions).bind(family)
        .fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
    for version in versions {
        authorize(&mut tx, principal.user_id, *version, None, Some(client)).await?;
    }
    let additional = versions.len() as i64 - existing;
    if additional > 0 {
        if maintenance {
            return Err(pg::Error::Maintenance.into());
        }
        if occupied + additional > i64::from(limit) {
            return Err(pg::Error::Quota("active_downloads", limit.into(), seconds as u32).into());
        }
    }
    sqlx::query(
        "INSERT INTO download_leases(user_id,device_id,version_id,expires_at,media_channel,abs_family_id)
        SELECT $1,$2,v,statement_timestamp()+make_interval(secs=>$4),$5,$6 FROM unnest($3::uuid[]) v
        ON CONFLICT(user_id,device_id,version_id,abs_family_id) DO UPDATE SET
            expires_at=excluded.expires_at,media_channel=excluded.media_channel",
    )
    .bind(principal.user_id)
    .bind(principal.device_id)
    .bind(versions)
    .bind(f64::from(seconds))
    .bind(client.name())
    .bind(family)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    sqlx::query(
        "INSERT INTO download_transfers(request_id,edge_id,boot_id,worker_pid,worker_start,user_id,device_id,version_id,full_bytes,abs_family_id)
         SELECT $1,$2,$3,$4,$5,$6,$7,v,$9,$10 FROM unnest($8::uuid[]) v",
    ).bind(transfer.id).bind(transfer.edge).bind(transfer.boot).bind(transfer.pid).bind(transfer.start)
        .bind(principal.user_id).bind(principal.device_id).bind(versions).bind(full_bytes).bind(family)
        .execute(&mut *tx).await.map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(())
}
