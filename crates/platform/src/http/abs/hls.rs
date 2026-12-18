//! ABS VOD playlists never contain a login credential or a storage URL.
//! The ticket is scoped to one live session. Recheck grants after waiting
//! for the ordinary on-demand worker and before serving the requested TS.
use super::media::session_key;
use crate::{
    derived::store::{self, Output, Spec, Window},
    http::{
        Problem,
        auth::{Api, uuid},
        media,
        media_access::{self, Channel},
        playback,
    },
    pg::{
        self,
        identity::{self, Principal},
        playback::{self as timeline, Session},
        plugins,
    },
};
use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, Method, header},
    response::{IntoResponse, Response},
};
use sqlx::{Connection, PgConnection};
use std::{fmt::Write, time::Duration};
use uuid::Uuid;

async fn authorize(
    conn: &mut PgConnection,
    p: &Principal,
    id: Uuid,
    lock: bool,
) -> Result<Session, Problem> {
    let active = identity::abs_player(conn, id, Some(p.family_id)).await?;
    if p.device_id != active.device_id
        || p.user_id != active.user_id
        || p.family_id != active.family_id
    {
        return Err(Problem::Missing);
    }
    Channel::Audiobookshelf.playback(conn).await?;
    let s = playback::load(conn, p, id, lock).await?;
    playback::active(&s)?;
    if !s.playback_hls || s.playback_mode != "transcode" {
        return Err(Problem::Missing);
    }
    Ok(s)
}

// Build a single VOD timeline across all tracks. Only segment boundaries
// generated here may start an encoder, including after a seek.
async fn playlist(
    api: &Api,
    conn: &mut PgConnection,
    session: &Session,
) -> Result<Response, Problem> {
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT offset_ms,duration_ms FROM media_tracks WHERE version_id=$1 ORDER BY ordinal",
    )
    .bind(session.version_id)
    .fetch_all(conn)
    .await
    .map_err(pg::Error::from)?;
    let mut out = String::from(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-TARGETDURATION:13\n#EXT-X-MEDIA-SEQUENCE:0\n",
    );
    for (offset, duration) in rows {
        let mut pos = 0;
        while pos < duration {
            let w = Window::transport(api.runtime.derived(), pos, duration);
            let ms = w.window_ms.min(duration - pos);
            if out.len() > 32 * 1024 * 1024 {
                return Err(Problem::TooLarge);
            }
            writeln!(
                &mut out,
                "#EXTINF:{}.{:03},\noutput-{}.ts",
                ms / 1000,
                ms % 1000,
                offset + pos
            )
            .unwrap();
            pos += ms;
        }
    }
    out.push_str("#EXT-X-ENDLIST\n");
    Ok((
        [
            (header::CONTENT_TYPE, "application/vnd.apple.mpegurl"),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        out,
    )
        .into_response())
}

pub(super) async fn prepare(
    api: &Api,
    conn: &mut PgConnection,
    s: &Session,
    at: i64,
    exact: bool,
) -> Result<Uuid, Problem> {
    let position = timeline::position_at(conn, s.item_id, s.version_id, at)
        .await?
        .ok_or(Problem::Missing)?;
    let track: timeline::Track = sqlx::query_as(
        "SELECT t.*,f.container,f.codec,f.content_type FROM media_track_access t
         LEFT JOIN media_formats f USING(sha256,size_bytes,stream_index)
         WHERE t.version_id=$1 AND t.track_id=$2",
    )
    .bind(s.version_id)
    .bind(position.track_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    if track.snapshot_unavailable {
        return Err(Problem::Gone);
    }
    let settings = api.runtime.derived();
    let window = Window::transport(settings, position.track_ms, track.duration_ms);
    if exact && position.track_ms != window.origin {
        return Err(Problem::Missing);
    }
    let output = Output::Transport {
        track: position.track_id,
        window,
    };
    let layout = timeline::Timeline {
        media_version_id: s.version_id,
        duration_ms: timeline::duration(conn, s.item_id, s.version_id).await?,
        tracks: vec![track],
        chapters: Vec::new(),
    };
    let spec = Spec::new(conn, settings, s.item_id, &layout, output).await?;
    let job = store::enqueue(conn, settings, s.user_id, spec, "on_demand", None).await?;
    sqlx::query(
        "UPDATE playback_sessions SET target_job_id=$2,target_position=$3 WHERE session_id=$1",
    )
    .bind(s.session_id)
    .bind(job.job_id)
    .bind(sqlx::types::Json(position))
    .execute(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    Ok(job.job_id)
}

pub(super) async fn serve(
    State(api): State<Api>,
    Extension(p): Extension<Principal>,
    Path((ticket, file)): Path<(String, String)>,
    headers: HeaderMap,
    method: Method,
) -> Result<Response, Problem> {
    let id = session_key(uuid(&ticket).map_err(|_| Problem::Missing)?);
    let pg = api.runtime.pg();
    let mut conn = pg.acquire().await?;
    if file == "output.m3u8" {
        let s = authorize(&mut conn, &p, id, false).await?;
        return playlist(&api, &mut conn, &s).await;
    }
    let at = file
        .strip_prefix("output-")
        .and_then(|f| f.strip_suffix(".ts"))
        .and_then(|f| f.parse::<i64>().ok())
        .filter(|&v| v >= 0 && format!("output-{v}.ts") == file)
        .ok_or(Problem::Missing)?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    plugins::lock_enabled(&mut tx, plugins::AUDIOBOOKSHELF).await?;
    pg::accounts::lock_user(&mut tx, p.user_id).await?;
    media_access::lock(&mut tx).await?;
    let s = authorize(&mut tx, &p, id, true).await?;
    let job = prepare(&api, &mut tx, &s, at, true).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    drop(conn);
    let since = tokio::time::Instant::now();
    loop {
        let state: String = sqlx::query_scalar("SELECT state FROM scan_jobs WHERE job_id=$1")
            .bind(job)
            .fetch_one(&mut *pg.acquire().await?)
            .await
            .map_err(pg::Error::from)?;
        match state.as_str() {
            "succeeded" => break,
            "queued" | "running" | "retry_wait" if since.elapsed() < Duration::from_secs(11) => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            _ => return Err(Problem::Unavailable("transcode")),
        }
    }
    authorize(&mut *pg.acquire().await?, &p, id, false).await?;
    media::abs_segment(&api, &headers, method, job, s.version_id, at).await
}
