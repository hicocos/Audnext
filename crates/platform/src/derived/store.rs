use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use crate::{
    pg::{
        Error, catalog,
        jobs::Job,
        playback::{Position, Session, Timeline},
    },
    scan::cover,
};

use super::{Settings, cache};

pub(super) const AAC_ENCODER: &str = "aac";
pub(super) const AAC_PROFILE: &str = "aac_low";
pub(super) const AAC_BITRATE: &str = "64k";
pub(super) const AAC_SAMPLE_RATE: &str = "48000";
pub(super) const AAC_CHANNELS: &str = "1";

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Spec {
    pub(crate) version: Uuid,
    pub(crate) item: Uuid,
    pub(crate) source_version: String,
    pub(crate) tracks: Vec<Source>,
    pub(crate) output: Output,
    pub(crate) toolchain: String,
    pub(crate) policy: u32,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Source {
    pub(crate) track: Uuid,
    pub(crate) digest: Vec<u8>,
    pub(crate) size: i64,
    pub(crate) stream: i32,
    pub(crate) offset: i64,
    pub(crate) duration: i64,
    pub(crate) copy: bool,
    pub(crate) label: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub(crate) enum Output {
    Mp4,
    Hls {
        track: Uuid,
        #[serde(flatten)]
        window: Window,
    },
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(crate) struct Window {
    pub(crate) origin: i64,
    pub(crate) segment_seconds: u32,
    pub(crate) window_ms: i64,
}

impl Window {
    pub(crate) fn duration(self, source: &Source) -> i64 {
        (source.duration - self.origin).min(self.window_ms)
    }
}

impl Spec {
    pub(crate) async fn new(
        conn: &mut PgConnection,
        settings: &Settings,
        item: Uuid,
        timeline: &Timeline,
        output: Output,
    ) -> Result<Self, Error> {
        let toolchain = settings.toolchain.clone().ok_or(Error::MediaStore)?;
        let signature: Vec<u8> = sqlx::query_scalar(
            "SELECT signature FROM media_versions WHERE item_id=$1 AND version_id=$2",
        )
        .bind(item)
        .bind(timeline.media_version_id)
        .fetch_one(conn)
        .await?;
        Ok(Self {
            version: timeline.media_version_id,
            item,
            source_version: cover::path_hash(&signature),
            tracks: timeline
                .tracks
                .iter()
                .map(|track| Source {
                    track: track.track_id,
                    digest: track.sha256.clone(),
                    size: track.size_bytes,
                    stream: track.stream_index,
                    offset: track.offset_ms,
                    duration: track.duration_ms,
                    copy: track.codec.as_deref() == Some("aac") && matches!(output, Output::Mp4),
                    label: track.label.clone(),
                })
                .collect(),
            output,
            toolchain,
            policy: 1,
        })
    }

    fn key(&self) -> Vec<u8> {
        // Policy 1 specifies AAC-LC, 64 kb/s, 48 kHz mono for encoding;
        // remux retains AAC stream parameters. Chapters/labels are embedded
        // in complete tracks. Covers and mutable catalog fields are omitted.
        let container = match self.output {
            Output::Mp4 => "mp4-faststart",
            Output::Hls { .. } => "hls-fmp4-event",
        };
        catalog::digest(&(
            self,
            container,
            AAC_ENCODER,
            AAC_PROFILE,
            AAC_BITRATE,
            AAC_SAMPLE_RATE,
            AAC_CHANNELS,
        ))
    }

    fn mode(&self) -> &'static str {
        match self.output {
            Output::Mp4 => "mp4",
            Output::Hls { .. } => "hls",
        }
    }
}

pub(crate) fn window(settings: &Settings, timeline: &Timeline, position: Position) -> Output {
    let track = timeline
        .tracks
        .iter()
        .find(|t| t.track_id == position.track_id)
        .expect("canonical position");
    let start = position.track_ms.min(track.duration_ms - 1);
    Output::Hls {
        track: track.track_id,
        window: Window {
            origin: start / settings.window_ms * settings.window_ms,
            segment_seconds: settings.segment_seconds,
            window_ms: settings.window_ms,
        },
    }
}

pub(crate) async fn select(
    conn: &mut PgConnection,
    settings: &Settings,
    session: &Session,
    timeline: &Timeline,
    position: Position,
) -> Result<Uuid, Error> {
    cache::lock(conn).await?;
    let mut spec = Spec::new(conn, settings, session.item_id, timeline, Output::Mp4).await?;
    if session.playback_hls && session.playback_mode == "transcode" {
        let follow_hls = if let Some(job) = session.target_job_id {
            is_manifest(conn, job).await?
        } else {
            false
        };
        if session.playback_mp4
            && !follow_hls
            && let Some(job) = existing(conn, &spec.key(), true).await?
        {
            touch(conn, job.job_id).await?;
            tracing::info!(event="derived_cache_hit", job_id=%job.job_id);
            return Ok(job.job_id);
        }
        spec.output = window(settings, timeline, position);
        for track in &mut spec.tracks {
            track.copy = false;
        }
    }
    let job = enqueue(conn, settings, spec, "on_demand", None).await?;
    Ok(job.job_id)
}

async fn existing(
    conn: &mut PgConnection,
    key: &[u8],
    complete: bool,
) -> Result<Option<Job>, Error> {
    Ok(sqlx::query_as(
        "SELECT j.* FROM derived_outputs o JOIN scan_jobs j USING(job_id)
         WHERE o.cache_key=$1 AND o.retired_at IS NULL AND NOT o.detached
           AND (j.state='succeeded' OR (NOT $2 AND j.state IN ('queued','running','retry_wait')))",
    )
    .bind(key)
    .bind(complete)
    .fetch_optional(conn)
    .await?)
}

async fn touch(conn: &mut PgConnection, job: Uuid) -> Result<(), Error> {
    sqlx::query("UPDATE derived_outputs SET used_at=clock_timestamp() WHERE job_id=$1")
        .bind(job)
        .execute(conn)
        .await?;
    Ok(())
}

pub(crate) async fn window_end(conn: &mut PgConnection, job: Uuid) -> Result<i64, Error> {
    Ok(sqlx::query_scalar(
        "SELECT t.offset_ms+least(t.duration_ms,
            (j.generation_spec->'output'->>'origin')::bigint+(j.generation_spec->'output'->>'window_ms')::bigint)
         FROM scan_jobs j JOIN media_tracks t ON t.track_id=(j.generation_spec->'output'->>'track')::uuid
         WHERE j.job_id=$1 AND j.mode='hls'",
    ).bind(job).fetch_one(conn).await?)
}

pub(crate) async fn enqueue(
    conn: &mut PgConnection,
    settings: &Settings,
    spec: Spec,
    kind: &str,
    retry: Option<Uuid>,
) -> Result<Job, Error> {
    cache::lock(conn).await?;
    let key = spec.key();
    if let Some(job) = existing(conn, &key, false).await? {
        touch(conn, job.job_id).await?;
        tracing::info!(event="derived_reused", job_id=%job.job_id, state=%job.state);
        return Ok(job);
    }
    // A terminal partial output retains its selected readers. Give new
    // attempts a fresh identity by detaching the failed key, without evicting.
    sqlx::query(
        "UPDATE derived_outputs o SET detached=true
         FROM scan_jobs j WHERE j.job_id=o.job_id AND o.cache_key=$1 AND o.retired_at IS NULL AND NOT o.detached
           AND j.state IN ('failed','cancelled','cancel_requested')",
    ).bind(&key).execute(&mut *conn).await?;
    admit(conn, settings, kind).await?;
    let job: Job = sqlx::query_as(
        "INSERT INTO scan_jobs(library_id,version_id,kind,mode,generation_spec,priority,retry_of_job_id)
         SELECT library_id,$2,$3,$4,$5,CASE WHEN $3='on_demand' THEN 80 ELSE 40 END,$6
         FROM catalog_items WHERE item_id=$1 RETURNING *",
    ).bind(spec.item).bind(spec.version).bind(kind).bind(spec.mode()).bind(Json(spec))
        .bind(retry).fetch_one(&mut *conn).await?;
    sqlx::query("INSERT INTO derived_outputs(job_id,cache_key) VALUES($1,$2)")
        .bind(job.job_id)
        .bind(key)
        .execute(conn)
        .await?;
    tracing::info!(event="derived_enqueued", job_id=%job.job_id, kind);
    Ok(job)
}

pub(crate) async fn cleanup(
    conn: &mut PgConnection,
    settings: &Settings,
    scope: &str,
    retry: Option<Uuid>,
) -> Result<Job, Error> {
    cache::lock(conn).await?;
    admit(conn, settings, "cleanup").await?;
    Ok(sqlx::query_as(
        "INSERT INTO scan_jobs(kind,mode,priority,retry_of_job_id) VALUES('cleanup',$1,60,$2) RETURNING *",
    ).bind(scope).bind(retry).fetch_one(conn).await?)
}

async fn admit(conn: &mut PgConnection, settings: &Settings, kind: &str) -> Result<(), Error> {
    let realtime = kind == "on_demand";
    let (count, quota): (i64, i32) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM scan_jobs
         WHERE (CASE WHEN $1 THEN kind='on_demand' ELSE kind IN ('prebuild','cleanup') END)
           AND state IN ('queued','retry_wait')),transcode_queue FROM site_rules",
    )
    .bind(realtime)
    .fetch_one(conn)
    .await?;
    let limit = if realtime {
        settings.queue
    } else {
        settings.batch_queue
    };
    if count >= limit.min(i64::from(quota)) {
        tracing::warn!(event = "derived_queue_rejected", kind, count);
        return Err(Error::DerivedCapacity);
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
pub(crate) struct FileRow {
    pub(crate) file_id: Uuid,
    pub(crate) track_id: Option<Uuid>,
    pub(crate) origin_ms: i64,
    pub(crate) sha256: Vec<u8>,
    pub(crate) size_bytes: i64,
}

pub(crate) async fn status(
    conn: &mut PgConnection,
    job: Uuid,
    book_ms: i64,
) -> Result<(String, Vec<FileRow>), Error> {
    let state: String = sqlx::query_scalar("SELECT state FROM scan_jobs WHERE job_id=$1")
        .bind(job)
        .fetch_one(&mut *conn)
        .await?;
    let files = sqlx::query_as(
        "SELECT f.file_id,f.track_id,f.origin_ms,f.sha256,f.size_bytes
         FROM derived_outputs o JOIN derived_files f USING(job_id)
         WHERE o.job_id=$1 AND o.retired_at IS NULL AND
            ((f.kind='artifacts' AND $2='succeeded') OR
             (f.file_id=o.snapshot_id AND $3>=f.origin_ms AND $3<=f.origin_ms+o.coverage_ms
                 AND ($3<f.origin_ms+o.coverage_ms OR $2='succeeded')))
         ORDER BY f.origin_ms",
    )
    .bind(job)
    .bind(&state)
    .bind(book_ms)
    .fetch_all(conn)
    .await?;
    Ok((state, files))
}

pub(crate) async fn is_manifest(conn: &mut PgConnection, job: Uuid) -> Result<bool, Error> {
    Ok(
        sqlx::query_scalar("SELECT mode='hls' FROM scan_jobs WHERE job_id=$1")
            .bind(job)
            .fetch_one(conn)
            .await?,
    )
}
