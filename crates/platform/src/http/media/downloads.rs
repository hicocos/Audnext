use axum::{Json, http::StatusCode};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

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
    lock: bool,
) -> Result<Uuid, Problem> {
    let query = "SELECT i.item_id,d.user_id IS NOT NULL
         FROM media_versions v JOIN catalog_items i USING(item_id)
         JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
         LEFT JOIN library_downloaders d ON d.library_id=g.library_id AND d.user_id=g.user_id
         WHERE v.version_id=$2 AND ($3::uuid IS NULL OR v.item_id=$3) AND NOT i.hidden";
    let statement = if lock {
        format!("{query} FOR SHARE OF i")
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
    snapshot_unavailable: bool,
}

impl Download {
    fn source(track: &playback::Track) -> Option<Self> {
        Some(Self {
            resource_id: track.track_id,
            track_id: track.track_id,
            sha256: track.sha256.clone(),
            size_bytes: track.size_bytes,
            mime: track.content_type.clone()?,
            job_id: None,
            generation: None,
            snapshot_cache_key: track.snapshot_cache_key,
            snapshot_unavailable: track.snapshot_unavailable,
        })
    }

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
            internal,
            ranges: true,
            derived,
        })
    }

    fn value(&self, version: Uuid) -> Value {
        let id = self.resource_id;
        json!({
            "resource_id": id, "track_ids": [self.track_id],
            "url": format!("/api/v1/media/{version}/downloads/{id}"),
            "content_type": self.mime, "length_bytes": self.size_bytes,
            "etag": self.etag(), "sha256": cover::path_hash(&self.sha256),
        })
    }
}

async fn source_available(
    pg: &Pg,
    timeline: &playback::Timeline,
    request_id: Option<Uuid>,
) -> bool {
    let dir = media_dir();
    let mut ready = true;
    for track in &timeline.tracks {
        if track.snapshot_unavailable
            || track.content_type.is_none()
            || !(1..=MAX_SAFE).contains(&track.size_bytes)
            || track.sha256.len() != 32
        {
            ready = false;
            continue;
        }
        let path = objects::path(&dir, &track.sha256, track.size_bytes);
        if !objects::available(&path, track.size_bytes).await {
            // Report one newly observed missing object per manifest request.
            track_health::report_unavailable(
                pg,
                timeline.media_version_id,
                &track.sha256,
                track.size_bytes,
                request_id,
                "MEDIA_GONE",
            )
            .await;
            return false;
        }
    }
    ready
}

pub(in crate::http) async fn manifest(
    State(api): State<Api>,
    headers: HeaderMap,
    request_id: Option<Extension<RequestId>>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let Path((item, version)) = path.map_err(|_| Problem::Invalid)?;
    let (item, version) = (uuid(&item)?, uuid(&version)?);
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    authorize(&mut conn, principal.user_id, version, Some(item), false).await?;
    let timeline = playback::timeline(&mut conn, item, version).await?;
    if !timeline.complete() {
        return Err(NOT_READY);
    }
    let source = timeline
        .tracks
        .iter()
        .map(Download::source)
        .collect::<Option<Vec<_>>>();
    drop(conn);
    let available_source = source_available(
        api.runtime.pg(),
        &timeline,
        request_id.map(|Extension(id)| id.0),
    )
    .await;
    let files = if let Some(files) = &source
        && available_source
    {
        files
            .iter()
            .map(|file| file.value(version))
            .collect::<Vec<_>>()
    } else {
        let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
        authorize(&mut conn, principal.user_id, version, Some(item), false).await?;
        let archives: Vec<Download> = sqlx::query_as(
            "WITH archive AS (
                SELECT j.job_id,j.generation,j.result_artifact_ids FROM scan_jobs j JOIN derived_outputs o USING(job_id)
                WHERE j.version_id=$1 AND j.state='succeeded' AND o.retired_at IS NULL
                  AND j.mode='mp4' AND NOT o.detached
                ORDER BY j.ended_at DESC,j.job_id DESC LIMIT 1
             )
             SELECT f.file_id AS resource_id,t.track_id,f.sha256,f.size_bytes,'audio/mp4' AS mime,a.job_id,a.generation,
               NULL::uuid AS snapshot_cache_key,false AS snapshot_unavailable
             FROM archive a JOIN derived_files f USING(job_id)
             JOIN media_tracks t ON t.track_id=f.track_id AND t.version_id=$1 AND t.offset_ms=f.origin_ms
             WHERE f.kind='artifacts' AND f.generation=a.generation AND f.file_id=ANY(a.result_artifact_ids)
             ORDER BY t.ordinal",
        ).bind(version).fetch_all(&mut *conn).await.map_err(pg::Error::from)?;
        let published: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM scan_jobs WHERE version_id=$1 AND state='succeeded'
               AND mode='mp4' AND cardinality(result_artifact_ids)>0)",
        )
        .bind(version)
        .fetch_one(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
        drop(conn);
        if archives.len() != timeline.tracks.len()
            || !archives
                .iter()
                .zip(&timeline.tracks)
                .all(|(f, t)| f.track_id == t.track_id)
        {
            return Err(if source.is_some() || published {
                Problem::Gone
            } else {
                NOT_READY
            });
        }
        let dir = media_dir();
        for file in &archives {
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
        archives.iter().map(|file| file.value(version)).collect()
    };
    // Validate the credential again after checking the files. A manifest is a
    // portable offline authorization, so it must end at the reader's deadline.
    let (conn, principal, _) = api.authenticate(&headers, false, false).await?;
    drop(conn);
    let window = chrono::Utc::now() + chrono::TimeDelta::days(30);
    let offline_valid_until = principal
        .membership_expires_at
        .filter(|_| !principal.is_operator)
        .map_or(window, |expiry| expiry.min(window));
    Ok(Json(json!({
        "item_id": item, "media_version_id": version, "timeline": timeline,
        "offline_valid_until": offline_valid_until,
        "files": files,
    })))
}

pub(super) async fn resource(
    conn: &mut PgConnection,
    user: Uuid,
    version: Uuid,
    id: Uuid,
) -> Result<(Representation, Option<(Vec<u8>, i64)>), Problem> {
    authorize(conn, user, version, None, false).await?;
    let file: Option<Download> = sqlx::query_as(
        "SELECT t.track_id AS resource_id,t.track_id,t.sha256,t.size_bytes,f.content_type AS mime,
           NULL::uuid AS job_id,NULL::bigint AS generation,
           c.snapshot_cache_key,c.snapshot_unavailable
         FROM media_tracks t JOIN media_snapshot_access c USING(sha256,size_bytes)
         JOIN media_formats f USING(sha256,size_bytes,stream_index)
         WHERE t.version_id=$1 AND t.track_id=$2 AND f.content_type IS NOT NULL
         UNION ALL
         SELECT f.file_id,f.track_id,f.sha256,f.size_bytes,'audio/mp4',j.job_id,j.generation,NULL::uuid,false
         FROM scan_jobs j JOIN derived_outputs o USING(job_id) JOIN derived_files f USING(job_id)
         JOIN media_tracks t ON t.track_id=f.track_id AND t.version_id=j.version_id AND t.offset_ms=f.origin_ms
         WHERE j.version_id=$1 AND j.state='succeeded' AND o.retired_at IS NULL
           AND j.mode='mp4'
           AND f.file_id=$2 AND f.kind='artifacts' AND f.generation=j.generation AND f.file_id=ANY(j.result_artifact_ids)",
    ).bind(version).bind(id).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
    if let Some(file) = file {
        if file.snapshot_unavailable {
            return Err(Problem::Gone);
        }
        let media = file.representation(&media_dir())?;
        let source = file
            .job_id
            .is_none()
            .then_some((file.sha256, file.size_bytes));
        return Ok((media, source));
    }
    let retired: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM scan_jobs WHERE version_id=$1 AND mode='mp4'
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

pub(super) async fn admit(
    api: &Api,
    headers: &HeaderMap,
    principal: &pg::identity::Principal,
    version: Uuid,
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
    let credential = api.credential(headers, false, false)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    pg::accounts::lock_user(&mut tx, principal.user_id).await?;
    api.authenticate_credential(&mut tx, &credential).await?;
    authorize(&mut tx, principal.user_id, version, None, true).await?;
    let (limit, seconds, maintenance, occupied, existing): (i32,i32,bool,i64,bool) = sqlx::query_as(
        "SELECT download_limit,download_seconds,maintenance,
            (SELECT count(*) FROM active_account_downloads WHERE user_id=$1),
            EXISTS(SELECT FROM active_account_downloads WHERE user_id=$1 AND device_id=$2 AND version_id=$3) FROM site_rules",
    ).bind(principal.user_id).bind(principal.device_id).bind(version)
        .fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
    if !existing {
        if maintenance {
            return Err(pg::Error::Maintenance.into());
        }
        if occupied >= i64::from(limit) {
            return Err(pg::Error::Quota("active_downloads", limit.into(), seconds as u32).into());
        }
    }
    sqlx::query(
        "INSERT INTO download_leases(user_id,device_id,version_id,expires_at)
        VALUES($1,$2,$3,statement_timestamp()+make_interval(secs=>$4))
        ON CONFLICT(user_id,device_id,version_id) DO UPDATE SET expires_at=excluded.expires_at",
    )
    .bind(principal.user_id)
    .bind(principal.device_id)
    .bind(version)
    .bind(f64::from(seconds))
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    sqlx::query(
        "INSERT INTO download_transfers(request_id,edge_id,boot_id,worker_pid,worker_start,user_id,device_id,version_id,full_bytes)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)",
    ).bind(transfer.id).bind(transfer.edge).bind(transfer.boot).bind(transfer.pid).bind(transfer.start)
        .bind(principal.user_id).bind(principal.device_id).bind(version).bind(full_bytes)
        .execute(&mut *tx).await.map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(())
}
