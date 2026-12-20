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
const FULL_EDITION: u32 = 1;
const SINGLE_TRACK_WINDOW: u32 = 2;
const SINGLE_TRACK_MP4: u32 = 3;

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Spec {
    pub(crate) version: Uuid,
    pub(crate) item: Uuid,
    pub(crate) source_version: String,
    pub(crate) tracks: Vec<Source>,
    pub(crate) output: Output,
    pub(crate) toolchain: String,
    policy: u32,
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
    TrackMp4 {
        track: Uuid,
    },
    Transport {
        track: Uuid,
        #[serde(flatten)]
        window: Window,
    },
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
    // ABS players address a complete VOD playlist. Keep each independently
    // seekable TS file within both the native window and a 12s startup span.
    pub(crate) fn transport(settings: &Settings, track_ms: i64, duration_ms: i64) -> Self {
        Self::at(
            track_ms,
            duration_ms,
            settings.window_ms.min(12_000),
            settings.segment_seconds,
        )
    }

    fn at(track_ms: i64, duration_ms: i64, window_ms: i64, segment_seconds: u32) -> Self {
        let start = track_ms.min(duration_ms - 1);
        let mut window = Self {
            origin: start / window_ms * window_ms,
            segment_seconds,
            window_ms,
        };
        // The reported duration can include encoder padding with no samples
        // to decode. Within the HLS validator's 120 ms tolerance, keep that
        // tail in the last full window for both playback and direct seeks.
        let tail = duration_ms % window_ms;
        if (1..=120).contains(&tail) && duration_ms > window_ms {
            let last_full = duration_ms - tail - window_ms;
            if window.origin >= last_full {
                window.origin = last_full;
                window.window_ms += tail;
            }
        }
        window
    }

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
        Ok(Self::for_output(
            item,
            timeline,
            cover::path_hash(&signature),
            toolchain,
            output,
        ))
    }

    fn for_output(
        item: Uuid,
        timeline: &Timeline,
        source_version: String,
        toolchain: String,
        output: Output,
    ) -> Self {
        Self {
            version: timeline.media_version_id,
            item,
            source_version,
            tracks: timeline
                .tracks
                .iter()
                .filter(|t| match &output {
                    Output::Mp4 => true,
                    Output::TrackMp4 { track }
                    | Output::Hls { track, .. }
                    | Output::Transport { track, .. } => t.track_id == *track,
                })
                .map(|track| Source {
                    track: track.track_id,
                    digest: track.sha256.clone(),
                    size: track.size_bytes,
                    stream: track.stream_index,
                    offset: track.offset_ms,
                    duration: track.duration_ms,
                    copy: track.codec.as_deref() == Some("aac")
                        && matches!(output, Output::Mp4 | Output::TrackMp4 { .. }),
                    label: track.label.clone(),
                })
                .collect(),
            policy: match output {
                Output::Mp4 => FULL_EDITION,
                Output::TrackMp4 { .. } => SINGLE_TRACK_MP4,
                Output::Hls { .. } | Output::Transport { .. } => SINGLE_TRACK_WINDOW,
            },
            output,
            toolchain,
        }
    }

    // Version 1 jobs (including queued HLS jobs from older installations)
    // contain the full edition. Version 2 windows bind only their source
    // track, plus the same immutable version ID and full timeline signature.
    pub(super) fn supported(&self) -> bool {
        (self.policy == FULL_EDITION && !matches!(self.output, Output::TrackMp4 { .. }))
            || (self.policy == SINGLE_TRACK_MP4 && matches!(self.output, Output::TrackMp4 { .. }))
            || (self.policy == SINGLE_TRACK_WINDOW
                && matches!(self.output, Output::Hls { .. } | Output::Transport { .. }))
    }

    pub(super) fn matches(&self, timeline: &Timeline) -> bool {
        let matches = |track: &crate::pg::playback::Track, input: &Source| {
            track.track_id == input.track
                && track.stream_index == input.stream
                && track.sha256 == input.digest
                && track.size_bytes == input.size
                && track.offset_ms == input.offset
                && track.duration_ms == input.duration
                && track.label == input.label
        };
        if self.policy == SINGLE_TRACK_MP4 {
            let (Output::TrackMp4 { track }, [input]) = (&self.output, self.tracks.as_slice())
            else {
                return false;
            };
            return input.track == *track
                && timeline.tracks.iter().any(|t| {
                    matches(t, input) && input.copy == (t.codec.as_deref() == Some("aac"))
                });
        }
        if self.policy == SINGLE_TRACK_WINDOW {
            let (Output::Hls { track, .. } | Output::Transport { track, .. }, [input]) =
                (&self.output, self.tracks.as_slice())
            else {
                return false;
            };
            return input.track == *track
                && !input.copy
                && timeline.tracks.iter().any(|t| matches(t, input));
        }
        timeline.tracks.len() == self.tracks.len()
            && timeline
                .tracks
                .iter()
                .zip(&self.tracks)
                .all(|(track, input)| matches(track, input))
    }

    fn key(&self) -> Vec<u8> {
        // Both policies specify AAC-LC, 64 kb/s, 48 kHz mono for encoding;
        // remux retains AAC stream parameters. Chapters/labels are embedded
        // in complete tracks. Covers and mutable catalog fields are omitted.
        let container = match self.output {
            Output::Mp4 => "mp4-faststart",
            Output::TrackMp4 { .. } => "track-mp4-faststart",
            Output::Hls { .. } => "hls-fmp4-event",
            Output::Transport { .. } => "hls-mpegts-vod",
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
            Output::Mp4 | Output::TrackMp4 { .. } => "mp4",
            Output::Hls { .. } | Output::Transport { .. } => "hls",
        }
    }
}

pub(crate) fn window(settings: &Settings, timeline: &Timeline, position: Position) -> Output {
    let track = timeline
        .tracks
        .iter()
        .find(|t| t.track_id == position.track_id)
        .expect("canonical position");
    Output::Hls {
        track: track.track_id,
        window: Window::at(
            position.track_ms,
            track.duration_ms,
            settings.window_ms,
            settings.segment_seconds,
        ),
    }
}

pub(crate) async fn select(
    conn: &mut PgConnection,
    settings: &Settings,
    session: &Session,
    timeline: &Timeline,
    position: Position,
    force_transcode: bool,
) -> Result<Uuid, Error> {
    let hls = session.playback_hls && session.playback_mode == "transcode";
    let adaptive = session.playback_formats.is_some();
    // A cached full MP4 edition can be reused one track at a time. Do not
    // send a decoder that just failed back to the same AAC bitstream.
    let prefer_archive = !force_transcode
        && (hls || adaptive)
        && session.playback_mp4
        && match session.target_job_id {
            Some(job) => !is_manifest(conn, job).await?,
            None => true,
        }
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM scan_jobs WHERE version_id=$1 AND mode='mp4'
                AND state='succeeded' AND generation_spec->'output'->>'format'='mp4')",
        )
        .bind(timeline.media_version_id)
        .fetch_one(&mut *conn)
        .await?;
    let requested = || {
        if hls {
            window(settings, timeline, position)
        } else if adaptive {
            Output::TrackMp4 {
                track: position.track_id,
            }
        } else {
            Output::Mp4
        }
    };
    let output = if prefer_archive {
        Output::Mp4
    } else {
        requested()
    };
    let mut spec = Spec::new(conn, settings, session.item_id, timeline, output).await?;
    cache::lock(conn).await?;
    if prefer_archive {
        if let Some(job) = existing(conn, &spec.key(), true).await? {
            touch(conn, job.job_id).await?;
            tracing::info!(event="derived_cache_hit", job_id=%job.job_id);
            return Ok(job.job_id);
        }
        spec = Spec::for_output(
            spec.item,
            timeline,
            spec.source_version,
            spec.toolchain,
            requested(),
        );
    }
    let job = enqueue_locked(conn, settings, session.user_id, spec, "on_demand", None).await?;
    Ok(job.job_id)
}

async fn existing(
    conn: &mut PgConnection,
    key: &[u8],
    complete: bool,
) -> Result<Option<Job>, Error> {
    Ok(sqlx::query_as(&format!(
        "SELECT {} FROM derived_outputs o JOIN scan_jobs j USING(job_id)
         WHERE o.cache_key=$1 AND o.retired_at IS NULL AND NOT o.detached
           AND (j.state='succeeded' OR (NOT $2 AND j.state IN ('queued','running','retry_wait')))",
        Job::COLUMNS
    ))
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

pub(crate) async fn enqueue(
    conn: &mut PgConnection,
    settings: &Settings,
    actor: Uuid,
    spec: Spec,
    kind: &str,
    retry: Option<Uuid>,
) -> Result<Job, Error> {
    cache::lock(conn).await?;
    enqueue_locked(conn, settings, actor, spec, kind, retry).await
}

async fn enqueue_locked(
    conn: &mut PgConnection,
    settings: &Settings,
    actor: Uuid,
    spec: Spec,
    kind: &str,
    retry: Option<Uuid>,
) -> Result<Job, Error> {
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
    admit(conn, settings, actor, kind).await?;
    let job: Job = sqlx::query_as(&format!(
        "INSERT INTO scan_jobs AS j(library_id,version_id,kind,mode,generation_spec,priority,retry_of_job_id,requested_by)
         SELECT library_id,$2,$3,$4,$5,CASE WHEN $3='on_demand' THEN 80 ELSE 40 END,$6,$7
         FROM catalog_items WHERE item_id=$1 RETURNING {}", Job::COLUMNS
    )).bind(spec.item).bind(spec.version).bind(kind).bind(spec.mode()).bind(Json(spec))
        .bind(retry).bind(actor).fetch_one(&mut *conn).await?;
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
    actor: Uuid,
    scope: &str,
    retry: Option<Uuid>,
) -> Result<Job, Error> {
    cache::lock(conn).await?;
    admit(conn, settings, actor, "cleanup").await?;
    Ok(sqlx::query_as(
        "INSERT INTO scan_jobs(kind,mode,priority,retry_of_job_id,requested_by) VALUES('cleanup',$1,60,$2,$3) RETURNING *",
    ).bind(scope).bind(retry).bind(actor).fetch_one(conn).await?)
}

async fn admit(
    conn: &mut PgConnection,
    settings: &Settings,
    actor: Uuid,
    kind: &str,
) -> Result<(), Error> {
    let realtime = kind == "on_demand";
    let (count, own, quota): (i64, i64, i32) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE (kind='on_demand')=$1), count(*) FILTER (WHERE requested_by=$2),
            (SELECT transcode_queue FROM account_limits($2))
         FROM scan_jobs WHERE kind IN ('on_demand','prebuild','cleanup') AND state IN ('queued','retry_wait')",
    )
    .bind(realtime)
    .bind(actor)
    .fetch_one(conn)
    .await?;
    let limit = if realtime {
        settings.queue
    } else {
        settings.batch_queue
    };
    if own >= i64::from(quota) {
        return Err(Error::Quota("transcode_queue", quota.into(), 2));
    }
    if count >= limit {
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

#[derive(sqlx::FromRow)]
pub(crate) struct Status {
    pub state: String,
    pub manifest: bool,
    pub window_end_ms: Option<i64>,
}

pub(crate) async fn status(
    conn: &mut PgConnection,
    job: Uuid,
    book_ms: i64,
) -> Result<(Status, Vec<FileRow>), Error> {
    let status: Status = sqlx::query_as(
        "SELECT j.state,j.mode='hls' AS manifest,CASE WHEN j.mode='hls' THEN (
             SELECT t.offset_ms+least(t.duration_ms,
                 (j.generation_spec->'output'->>'origin')::bigint+
                 (j.generation_spec->'output'->>'window_ms')::bigint)
             FROM media_tracks t WHERE t.track_id=(j.generation_spec->'output'->>'track')::uuid
         ) END AS window_end_ms FROM scan_jobs j WHERE j.job_id=$1",
    )
    .bind(job)
    .fetch_one(&mut *conn)
    .await?;
    if status.manifest && status.window_end_ms.is_none() {
        return Err(Error::Schema);
    }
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
    .bind(&status.state)
    .bind(book_ms)
    .fetch_all(conn)
    .await?;
    Ok((status, files))
}

async fn is_manifest(conn: &mut PgConnection, job: Uuid) -> Result<bool, Error> {
    Ok(
        sqlx::query_scalar("SELECT mode='hls' FROM scan_jobs WHERE job_id=$1")
            .bind(job)
            .fetch_one(conn)
            .await?,
    )
}

#[cfg(test)]
mod tests {
    use super::Window;

    #[test]
    fn hls_windows_cover_encoder_padding_once() {
        let bounds = |position, duration| {
            let window = Window::at(position, duration, 30_000, 2);
            (window.origin, window.window_ms)
        };
        assert_eq!(bounds(0, 52), (0, 30_000));
        assert_eq!(bounds(30_000, 30_001), (0, 30_001));
        assert_eq!(bounds(449_999, 480_052), (420_000, 30_000));
        for position in [450_000, 479_999, 480_000, 480_051, 480_052] {
            assert_eq!(bounds(position, 480_052), (450_000, 30_052));
        }
        assert_eq!(bounds(480_000, 480_000), (450_000, 30_000));
        assert_eq!(bounds(480_000, 480_120), (450_000, 30_120));
        assert_eq!(bounds(479_999, 480_121), (450_000, 30_000));
        assert_eq!(bounds(480_000, 480_121), (480_000, 30_000));
    }
}
