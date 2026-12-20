use axum::{
    Json, Router,
    extract::{
        Extension, Path, Query, Request, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderMap, Method, StatusCode},
    middleware::{self, Next},
    response::Response,
    routing::{get, patch, post},
};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::{
    catalog::{book_details, book_for_user},
    detail::{Chapter, Detail},
};
use crate::{
    http::{
        Problem, RequestId,
        auth::{Api, check_encoding, uuid},
        books::path_id,
        input::{self, BodyBudget},
        listening::batches,
        media::{
            SourceTrack,
            downloads::{abs_download, archive::download},
        },
        media_access::{self, Channel},
        playback::{self, INVALID_POSITION, MEDIA_UNAVAILABLE},
    },
    pg::{
        self,
        identity::{self, Principal},
        playback::{self as store, Session, Timeline},
    },
};

const DIRECT_UNSUPPORTED: Problem = Problem::Domain(
    StatusCode::CONFLICT,
    "DIRECT_UNSUPPORTED",
    "设备不支持直接播放此音频",
);

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/items/{id}/play", post(play))
        .route("/api/items/{id}/file/{ino}", get(abs_download))
        .route("/api/items/{item}/download", get(download))
        .route("/api/libraries/{library}/download", get(download))
        .route("/api/items/{id}/file/{ino}/download", get(abs_download))
        .route("/api/session/{id}", get(session))
        .route("/api/session/{id}/sync", post(sync))
        .route("/api/session/{id}/close", post(close))
        .route("/api/session/{id}/track/{index}", get(track))
        .route("/api/me/progress", get(all_progress))
        .route("/api/me/progress/batch/update", patch(batch_progress))
        .route(
            "/api/me/progress/{id}/remove-from-continue-listening",
            get(hide_item),
        )
        .route(
            "/api/me/series/{id}/remove-from-continue-listening",
            get(hide_series),
        )
        .route(
            "/api/me/series/{id}/readd-to-continue-listening",
            get(show_series),
        )
        .route(
            "/api/me/progress/{id}",
            get(progress).patch(update_progress).delete(delete_progress),
        )
        .route("/api/me/items-in-progress", get(items_in_progress))
}

// Current ABS players construct /public/session/<id>/track/<index> without
// authorization headers. Give them a random per-playback capability in the
// UUID format clients expect. Only its digest is used in the database, so
// internal session IDs (including those in history) cannot authorize audio.
pub(super) fn session_key(ticket: Uuid) -> Uuid {
    let hash = identity::digest(&format!("abs-session-v1:{ticket}"));
    Uuid::from_bytes(hash[..16].try_into().unwrap())
}

pub(super) fn player_routes(api: Api) -> Router<Api> {
    Router::new()
        .route("/public/session/{id}/track/{index}", get(track))
        .route("/hls/{id}/{file}", get(super::hls::serve))
        .route_layer(middleware::from_fn_with_state(api, player_access))
}

async fn player_access(
    State(api): State<Api>,
    Path((id, _)): Path<(String, String)>,
    mut request: Request,
    next: Next,
) -> Result<Response, Problem> {
    // Never use the ticket as a fallback for a bad or unrelated login.
    if request
        .headers()
        .contains_key(axum::http::header::AUTHORIZATION)
        || request.uri().query().is_some_and(|q| {
            url::form_urlencoded::parse(q.as_bytes()).any(|(key, _)| key == "token")
        })
    {
        return super::require_access(State(api), request, next).await;
    }
    let mut conn = api.runtime.pg().acquire().await?;
    let principal = identity::abs_player(&mut conn, session_key(uuid(&id)?), None).await?;
    drop(conn);
    request.extensions_mut().insert(principal);
    Ok(next.run(request).await)
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Play {
    #[serde(default)]
    force_direct_play: Flag,
    #[serde(default)]
    force_transcode: Flag,
    supported_mime_types: Option<Vec<String>>,
    media_player: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Flag {
    Bool(bool),
    Text(String),
}

impl Default for Flag {
    fn default() -> Self {
        Self::Bool(false)
    }
}

impl Flag {
    fn enabled(&self) -> Result<bool, Problem> {
        match self {
            Self::Bool(value) => Ok(*value),
            Self::Text(value) => match value.as_str() {
                "1" | "true" => Ok(true),
                "" | "0" | "false" => Ok(false),
                _ => Err(Problem::InvalidFields),
            },
        }
    }
}

impl Play {
    fn direct(&self, layout: &Timeline) -> Result<bool, Problem> {
        let direct = self.force_direct_play.enabled()?;
        let transcode = self.force_transcode.enabled()?;
        // Players may report the filename-based alias for an audio container.
        // Normalize their list once, even for books with thousands of tracks.
        let supported = self.supported_mime_types.as_ref().map(|types| {
            types
                .iter()
                .map(|name| {
                    let name = name.trim().to_ascii_lowercase();
                    match name.as_str() {
                        "audio/mp3" | "audio/x-mp3" => "audio/mpeg".to_owned(),
                        "audio/m4a" | "audio/x-m4a" | "audio/m4b" | "audio/x-m4b" => {
                            "audio/mp4".to_owned()
                        }
                        "audio/x-flac" => "audio/flac".to_owned(),
                        "audio/x-wav" => "audio/wav".to_owned(),
                        _ => name,
                    }
                })
                .collect::<std::collections::HashSet<_>>()
        });
        for track in &layout.tracks {
            let Some(mime) = track.content_type.as_ref() else {
                return if direct {
                    Err(DIRECT_UNSUPPORTED)
                } else {
                    Ok(false)
                };
            };
            if !direct
                && (transcode
                    || supported.as_ref().is_some_and(|types| {
                        !types.contains(mime)
                            && !types.contains("audio/*")
                            && !types.contains("*/*")
                    }))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

async fn optional_body<T: serde::de::DeserializeOwned>(
    request: Request,
) -> Result<Option<T>, Problem> {
    check_encoding(request.headers())?;
    let limit = request
        .extensions()
        .get::<BodyBudget>()
        .map_or(32 * 1024, |budget| budget.0.min(32 * 1024));
    let bytes = input::bytes(request.into_body(), limit).await?;
    if bytes.is_empty() {
        return Ok(None);
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        if error.is_data() {
            Problem::InvalidFields
        } else {
            Problem::Invalid
        }
    })
}

async fn play(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<SessionReply>, Problem> {
    let item = path_id(path)?;
    let request_id = request.extensions().get::<RequestId>().copied();
    let headers = request.headers().clone();
    let options = optional_body::<Play>(request).await?.unwrap_or_default();

    let mut conn = api.runtime.pg().acquire().await?;
    Channel::Audiobookshelf.playback(&mut conn).await?;
    let version = store::playable_book(&mut conn, principal.user_id, item, false)
        .await?
        .ok_or(MEDIA_UNAVAILABLE)?;
    let layout = store::timeline(&mut conn, item, version)
        .await?
        .display_names();
    drop(conn);
    playback::available(&api, &layout, request_id).await?;
    let direct = options.direct(&layout)?;

    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    media_access::lock(&mut tx).await?;
    Channel::Audiobookshelf.playback(&mut tx).await?;
    let current = store::playable_book(&mut tx, principal.user_id, item, true).await?;
    if current != Some(version) {
        return Err(Problem::Related(
            "MEDIA_VERSION_CHANGED",
            "current_media_version_id",
            current,
        ));
    }
    playback::require_snapshot(&mut tx, version).await?;
    pg::accounts::playback_admission(&mut tx, principal.user_id).await?;
    let progress = store::progress(&mut tx, principal.user_id, item).await?;
    let finished = progress_rows(&mut tx, principal.user_id, Some(item), None)
        .await?
        .first()
        .is_some_and(|row| row.finished);
    let start = if finished { None } else { progress.position };
    let position = playback::resume_position(&mut tx, item, &layout, start).await?;
    let book = book_for_user(&mut tx, principal.user_id, item, true, Some(&layout)).await?;
    let ticket = Uuid::new_v4();
    let session = store::create_session(
        &mut tx,
        &principal,
        item,
        progress.revision,
        position,
        store::SessionOptions {
            session_id: session_key(ticket),
            channel: Channel::Audiobookshelf.name(),
            target: Uuid::new_v4(),
            mode: if direct { "direct" } else { "transcode" },
            hls: !direct,
            mp4: false,
            formats: None,
        },
    )
    .await?;
    if !direct {
        super::hls::prepare(&api, &mut tx, &session, position.book_ms, false).await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    drop(conn);
    Ok(Json(session_json(
        ticket,
        &session,
        &layout,
        book,
        (position.book_ms, session_started_at(&session), 0),
        options.media_player.as_deref(),
    )))
}

async fn session(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    request_id: Option<Extension<RequestId>>,
) -> Result<Json<SessionReply>, Problem> {
    let mut conn = api.runtime.pg().acquire().await?;
    Channel::Audiobookshelf.playback(&mut conn).await?;
    let ticket = path_id(path)?;
    let session = playback::load(&mut conn, &principal, session_key(ticket), false).await?;
    playback::active(&session)?;
    let layout = store::timeline(&mut conn, session.item_id, session.version_id)
        .await?
        .display_names();
    let book = book_for_user(
        &mut conn,
        principal.user_id,
        session.item_id,
        true,
        Some(&layout),
    )
    .await?;
    let (book_ms, updated_at, listened_seconds) = sqlx::query_as(
        "SELECT (p.last_position->>'book_ms')::bigint,
                COALESCE(max(e.committed_at),s.sync_deadline_at-interval '30 days'),
                COALESCE(sum(e.listened_ms),0) / 1000
         FROM playback_branch_progress p JOIN playback_sessions s USING(session_id)
         LEFT JOIN playback_events e ON e.session_id=s.session_id AND e.user_id=s.user_id
         WHERE s.session_id=$1 GROUP BY p.last_position,s.sync_deadline_at",
    )
    .bind(session.session_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    drop(conn);
    playback::available(&api, &layout, request_id.map(|Extension(id)| id)).await?;
    Ok(Json(session_json(
        ticket,
        &session,
        &layout,
        book,
        (book_ms, updated_at, listened_seconds),
        None,
    )))
}

pub(super) fn seconds(ms: i64) -> f64 {
    ms as f64 / 1000.0
}

fn session_started_at(session: &Session) -> DateTime<Utc> {
    session.sync_deadline_at - TimeDelta::days(30)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionReply {
    #[serde(flatten)]
    fields: Value,
    audio_tracks: Vec<AudioTrack>,
    chapters: Vec<Chapter>,
    library_item: Detail,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AudioTrack {
    index: i32,
    start_offset: f64,
    duration: f64,
    title: String,
    mime_type: Option<String>,
    content_url: String,
    metadata: (),
    is_local: bool,
}

fn session_json(
    id: Uuid,
    session: &Session,
    layout: &Timeline,
    book: Detail,
    (book_ms, updated_at, listened_seconds): (i64, DateTime<Utc>, i64),
    media_player: Option<&str>,
) -> SessionReply {
    let item = session.item_id;
    let metadata = &book.media.fields["metadata"];
    let audio_tracks = if session.playback_hls {
        vec![AudioTrack {
            index: 1,
            start_offset: 0.,
            duration: seconds(layout.duration_ms),
            title: metadata["title"].as_str().unwrap_or_default().to_owned(),
            mime_type: Some("application/vnd.apple.mpegurl".to_owned()),
            content_url: format!("/hls/{id}/output.m3u8"),
            metadata: (),
            is_local: false,
        }]
    } else {
        layout
            .tracks
            .iter()
            .map(|track| {
                let index = track.ordinal;
                AudioTrack {
                    index,
                    start_offset: seconds(track.offset_ms),
                    duration: seconds(track.duration_ms),
                    title: track
                        .label
                        .clone()
                        .unwrap_or_else(|| format!("Track {index}")),
                    mime_type: track.content_type.clone(),
                    content_url: format!("/api/session/{id}/track/{index}"),
                    metadata: (),
                    is_local: false,
                }
            })
            .collect()
    };
    // Library chapters are zero-based, session chapters are one-based.
    let chapters = layout
        .chapters
        .iter()
        .enumerate()
        .map(|(index, chapter)| Chapter::from_tracklist(index + 1, chapter))
        .collect();
    let fields = json!({
        "id": id, "userId": session.user_id, "libraryId": book.fields["libraryId"],
        "libraryItemId": item, "bookId": item, "mediaId": item, "episodeId": null,
        "mediaType": "book", "mediaMetadata": metadata,
        "displayTitle": metadata["title"], "displayAuthor": metadata["authorName"],
        "coverPath": book.media.fields["coverPath"], "duration": seconds(layout.duration_ms),
        "playMethod": if session.playback_hls {2} else {0}, "mediaPlayer": media_player,
        "deviceInfo": {"deviceId": session.device_id, "manufacturer": "", "model": "", "sdkVersion": 0, "clientVersion": ""},
        "timeListening": listened_seconds, "startTime": seconds(session.start_position.book_ms),
        "currentTime": seconds(book_ms), "startedAt": session_started_at(session).timestamp_millis(),
        "updatedAt": updated_at.timestamp_millis(),
    });
    SessionReply {
        fields,
        chapters,
        audio_tracks,
        library_item: book,
    }
}

async fn track(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<(String, i32)>, PathRejection>,
    headers: HeaderMap,
    method: Method,
    request_id: Option<Extension<RequestId>>,
) -> Result<Response, Problem> {
    let Path((id, index)) = path.map_err(|_| Problem::Invalid)?;
    if index < 1 {
        return Err(Problem::Missing);
    }
    let mut conn = api.runtime.pg().acquire().await?;
    Channel::Audiobookshelf.playback(&mut conn).await?;
    let session = playback::load(&mut conn, &principal, session_key(uuid(&id)?), false).await?;
    playback::active(&session)?;
    if session.playback_mode != "direct" {
        return Err(Problem::Missing);
    }
    let source = SourceTrack::lookup(
        &mut conn,
        principal.user_id,
        session.version_id,
        None,
        Some(index),
    )
    .await?;
    drop(conn);
    source
        .stream(
            &api,
            &headers,
            method,
            session.version_id,
            request_id.map(|Extension(id)| id),
        )
        .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    current_time: Option<f64>,
    time_listened: Option<f64>,
}

pub(super) fn book_ms(value: f64, duration_ms: i64) -> Result<i64, Problem> {
    let value_ms = (value * 1000.0).round();
    if !value_ms.is_finite() || value < 0.0 || value_ms > duration_ms as f64 + 1000.0 {
        return Err(INVALID_POSITION);
    }
    Ok((value_ms as i64).min(duration_ms))
}

impl Report {
    fn listened_ms(&self) -> Result<Option<i32>, Problem> {
        let ms = self.time_listened.unwrap_or(0.0) * 1000.0;
        if !ms.is_finite() || ms < 0.0 {
            return Err(Problem::InvalidFields);
        }
        let ms = ms.round().min(120_000.0) as i32;
        Ok((ms > 0).then_some(ms))
    }
}

async fn sync(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    report(
        &api,
        &principal,
        session_key(path_id(path)?),
        request,
        false,
    )
    .await
}

async fn close(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    report(&api, &principal, session_key(path_id(path)?), request, true).await
}

async fn report(
    api: &Api,
    principal: &Principal,
    id: Uuid,
    request: Request,
    closing: bool,
) -> Result<StatusCode, Problem> {
    let headers = request.headers().clone();
    let input = optional_body::<Report>(request).await?;
    let report = input
        .as_ref()
        .and_then(|input| input.current_time.map(|time| (input, time)));
    if report.is_none() && (!closing || input.as_ref().is_some_and(|r| r.time_listened.is_some())) {
        return Err(Problem::InvalidFields);
    }

    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, principal).await?;
    if !closing {
        media_access::lock(&mut tx).await?;
        Channel::Audiobookshelf.playback(&mut tx).await?;
    }
    let session = playback::load(&mut tx, principal, id, true).await?;
    if session.state == "closed" && !closing {
        playback::active(&session)?;
    }

    let mut conflict = None;
    if let Some((report, time)) = report
        && session.state != "closed"
    {
        let duration_ms = store::duration(&mut tx, session.item_id, session.version_id).await?;
        let ms = book_ms(time, duration_ms)?;
        let position = store::position_at(&mut tx, session.item_id, session.version_id, ms)
            .await?
            .ok_or(INVALID_POSITION)?;
        let cursor = store::lock_branch_progress(&mut tx, id).await?;
        let listened = report
            .listened_ms()?
            .filter(|_| position.book_ms > cursor.last_position.book_ms);

        if let Some(id) = cursor.conflict_id {
            conflict = Some(id);
        } else if position != cursor.last_position.0 {
            let receipt =
                batches::record_report(&mut tx, principal, &session, &cursor, position, listened)
                    .await?;
            conflict = receipt["conflict_id"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok());
            if receipt["outcome"] == "applied" {
                let position: store::Position = serde_json::from_value(receipt["position"].clone())
                    .map_err(|_| Problem::Unavailable("playback_position"))?;
                let duration = if position.media_version_id == session.version_id {
                    duration_ms
                } else {
                    store::duration(&mut tx, session.item_id, position.media_version_id).await?
                };
                set_completed(
                    &mut tx,
                    principal.user_id,
                    session.item_id,
                    position.book_ms == duration,
                )
                .await?;
            }
        }
    }
    if closing {
        playback::release_session(&mut tx, id).await?;
    } else if conflict.is_none() {
        if session.state == "suspended" {
            playback::require_snapshot(&mut tx, session.version_id).await?;
            pg::accounts::playback_admission(&mut tx, principal.user_id).await?;
        }
        sqlx::query(
            "UPDATE playback_sessions SET active_until=LEAST(sync_deadline_at,now()+interval '2 hours')
             WHERE session_id=$1 AND active_until<now()+interval '1 hour'",
        )
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    if let Some(id) = conflict {
        return Err(Problem::Related(
            "CONFLICT_PENDING",
            "conflict_id",
            Some(id),
        ));
    }
    Ok(StatusCode::OK)
}

async fn completed(conn: &mut PgConnection, user: Uuid, item: Uuid) -> Result<bool, Problem> {
    Ok(
        sqlx::query_scalar("SELECT completed FROM user_completion WHERE user_id=$1 AND item_id=$2")
            .bind(user)
            .bind(item)
            .fetch_optional(conn)
            .await
            .map_err(pg::Error::from)?
            .unwrap_or(false),
    )
}

pub(super) async fn set_completed(
    conn: &mut PgConnection,
    user: Uuid,
    item: Uuid,
    finished: bool,
) -> Result<(), Problem> {
    sqlx::query(
        "INSERT INTO user_completion(user_id,item_id,revision,completed)
         SELECT $1,$2,1,$3 WHERE $3 OR EXISTS (
             SELECT 1 FROM user_completion WHERE user_id=$1 AND item_id=$2 AND completed
         )
         ON CONFLICT(user_id,item_id) DO UPDATE
             SET completed=EXCLUDED.completed,revision=user_completion.revision+1
         WHERE user_completion.completed IS DISTINCT FROM EXCLUDED.completed",
    )
    .bind(user)
    .bind(item)
    .bind(finished)
    .execute(conn)
    .await
    .map_err(pg::Error::from)?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Progress {
    item_id: Uuid,
    book_ms: i64,
    duration_ms: i64,
    finished: bool,
    hidden: bool,
    updated_at: Option<DateTime<Utc>>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
}

impl Progress {
    fn value(&self, user: Uuid) -> Value {
        let last_update = self.updated_at.map_or(0, |time| time.timestamp_millis());
        let progress = if self.finished {
            1.0
        } else if self.duration_ms > 0 {
            (self.book_ms as f64 / self.duration_ms as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        json!({
            "id": self.item_id, "userId": user, "libraryItemId": self.item_id,
            "episodeId": null, "mediaItemId": self.item_id, "mediaItemType": "book",
            "duration": seconds(self.duration_ms), "progress": progress,
            "currentTime": seconds(self.book_ms), "isFinished": self.finished,
            "hideFromContinueListening": self.hidden, "ebookLocation": null, "ebookProgress": null,
            "lastUpdate": last_update, "startedAt": self.started_at.map_or(last_update,|t|t.timestamp_millis()),
            "finishedAt": self.finished.then(||self.finished_at.map_or(last_update,|t|t.timestamp_millis())).filter(|time| *time > 0),
        })
    }
}

async fn progress_rows(
    conn: &mut PgConnection,
    user: Uuid,
    item: Option<Uuid>,
    in_progress_limit: Option<i64>,
) -> Result<Vec<Progress>, Problem> {
    // History is usually much smaller than the catalog. Keep completion-only
    // entries, as well as positions which refer to an older edition.
    let rows = sqlx::query_as(
        "WITH activity AS (
            SELECT item_id,p.position,greatest(p.last_confirmed_at,c.finished_at) AS last_confirmed_at,
                   p.started_at,c.finished_at,
                   coalesce(p.hidden_revision=p.revision,c.hidden_revision=c.revision,false) AS hidden,
                   COALESCE(c.completed,false) AS completed
            FROM (SELECT item_id,position,last_confirmed_at,started_at,hidden_revision,revision FROM user_progress
                  WHERE user_id=$1 AND ($2::uuid IS NULL OR item_id=$2)) p
            FULL JOIN (SELECT item_id,completed,hidden_revision,revision,finished_at FROM user_completion
                       WHERE user_id=$1 AND completed AND ($2::uuid IS NULL OR item_id=$2)) c USING(item_id)
            WHERE p.position IS NOT NULL OR c.completed
         ), recorded AS (
            SELECT i.item_id,COALESCE((a.position->>'book_ms')::bigint,0) AS book_ms,
                   COALESCE(m.duration_ms,0) AS duration_ms,a.completed,a.hidden,a.started_at,a.finished_at,
                   a.last_confirmed_at AS updated_at,COALESCE(g.can_play,true) AS can_play
            FROM activity a JOIN catalog_items i USING(item_id)
            JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
            LEFT JOIN media_versions m ON m.item_id=i.item_id
                AND m.version_id=COALESCE((a.position->>'media_version_id')::uuid,i.version_id)
            WHERE NOT i.hidden
         ), projected AS (
            SELECT *,completed OR (duration_ms>0 AND book_ms>=duration_ms) AS finished FROM recorded
         )
         SELECT item_id,book_ms,duration_ms,finished,updated_at,hidden,started_at,finished_at FROM projected
         WHERE ($3::bigint IS NULL OR (can_play AND NOT finished AND book_ms>0 AND NOT hidden
           AND NOT EXISTS (SELECT FROM abs_hidden_series h JOIN item_entities a USING(entity_id)
                          WHERE h.user_id=$1 AND a.item_id=projected.item_id)))
         ORDER BY updated_at DESC NULLS LAST,item_id LIMIT $3",
    )
    .bind(user)
    .bind(item)
    .bind(in_progress_limit)
    .fetch_all(conn)
    .await
    .map_err(pg::Error::from)?;
    Ok(rows)
}

pub(super) async fn progress_for_user(
    conn: &mut PgConnection,
    user: Uuid,
) -> Result<Vec<Value>, Problem> {
    Ok(progress_rows(conn, user, None, None)
        .await?
        .into_iter()
        .map(|row| row.value(user))
        .collect())
}

pub(super) async fn progress_for_item(
    conn: &mut PgConnection,
    user: Uuid,
    item: Uuid,
) -> Result<Option<Value>, Problem> {
    Ok(progress_rows(conn, user, Some(item), None)
        .await?
        .into_iter()
        .next()
        .map(|row| row.value(user)))
}

async fn all_progress(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
) -> Result<Json<Value>, Problem> {
    let mut conn = api.runtime.pg().acquire().await?;
    Ok(Json(json!({
        "mediaProgress": progress_for_user(&mut conn, principal.user_id).await?,
    })))
}

async fn progress(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let mut conn = api.runtime.pg().acquire().await?;
    Ok(Json(
        progress_for_item(&mut conn, principal.user_id, path_id(path)?)
            .await?
            .ok_or(Problem::Missing)?,
    ))
}

#[derive(Deserialize)]
struct ItemsQuery {
    limit: Option<u16>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InProgress {
    library_items: Vec<Detail>,
}

async fn items_in_progress(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    query: Result<Query<ItemsQuery>, QueryRejection>,
) -> Result<Json<InProgress>, Problem> {
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    let limit = query
        .limit
        .filter(|limit| *limit != 0)
        .unwrap_or(25)
        .min(100);
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = pg::catalog::read_snapshot(&mut conn).await?;
    let rows = progress_rows(&mut tx, principal.user_id, None, Some(limit.into())).await?;
    let ids = rows.iter().map(|row| row.item_id).collect::<Vec<_>>();
    let mut books = book_details(&mut tx, principal.user_id, &ids, false, None).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        if let Some(mut book) = books.remove(&row.item_id) {
            book.fields["progressLastUpdate"] =
                json!(row.updated_at.map_or(0, |time| time.timestamp_millis()));
            items.push(book);
        }
    }
    Ok(Json(InProgress {
        library_items: items,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Update {
    hide_from_continue_listening: Option<bool>,
    episode_id: Option<String>,
    current_time: Option<f64>,
    progress: Option<f64>,
    is_finished: Option<bool>,
}

async fn update_progress(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let item = path_id(path)?;
    let headers = request.headers().clone();
    let input = optional_body::<Update>(request)
        .await?
        .ok_or(Problem::InvalidFields)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    apply_progress(&mut tx, principal.user_id, item, input).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::OK)
}

async fn apply_progress(
    conn: &mut PgConnection,
    user: Uuid,
    item: Uuid,
    input: Update,
) -> Result<(), Problem> {
    let has_position =
        input.current_time.is_some() || input.progress.is_some() || input.is_finished.is_some();
    if input.episode_id.is_some() || (!has_position && input.hide_from_continue_listening.is_none())
    {
        return Err(Problem::InvalidFields);
    }
    let version = store::book(conn, user, item, true)
        .await?
        .ok_or(MEDIA_UNAVAILABLE)?;
    let prior = store::progress(conn, user, item).await?;
    let duration = store::duration(conn, item, version).await?;
    let ms = match (input.is_finished, input.current_time, input.progress) {
        (Some(true), _, _) => Some(duration),
        (_, Some(t), _) => Some(book_ms(t, duration)?),
        (_, None, Some(p)) if (0.0..=1.0).contains(&p) => {
            Some((p * duration as f64).round() as i64)
        }
        (_, None, Some(_)) => return Err(Problem::InvalidFields),
        (Some(false), None, None)
            if completed(conn, user, item).await?
                || prior
                    .position
                    .is_some_and(|p| p.media_version_id == version && p.book_ms == duration) =>
        {
            Some(0)
        }
        _ => None,
    };
    if let Some(ms) = ms {
        let position = store::position_at(conn, item, version, ms)
            .await?
            .ok_or(INVALID_POSITION)?;
        if prior.position != Some(position) {
            store::set_progress(conn, user, item, prior.revision + 1, Some(position)).await?;
        }
        set_completed(conn, user, item, ms == duration).await?;
    }
    if let Some(hidden) = input.hide_from_continue_listening {
        set_hidden(conn, user, item, hidden).await?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct BatchProgress {
    #[serde(rename = "libraryItemId")]
    item: Uuid,
    #[serde(flatten)]
    update: Update,
}

async fn batch_progress(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let headers = request.headers().clone();
    let rows: Vec<Value> = crate::http::input::typed_input(request).await?;
    if rows.is_empty() {
        return Err(Problem::Invalid);
    }
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let limit: i32 = sqlx::query_scalar("SELECT sync_batch FROM account_limits($1)")
        .bind(principal.user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    if rows.len() > limit as usize {
        return Err(Problem::TooLarge);
    }
    for raw in rows {
        let Ok(row) = serde_json::from_value::<BatchProgress>(raw) else {
            continue;
        };
        // ABS ignores invalid/removed entries in a batch. Database or
        // credential failures still roll the transaction back.
        match apply_progress(&mut tx, principal.user_id, row.item, row.update).await {
            Ok(())
            | Err(
                Problem::Missing
                | Problem::InvalidFields
                | Problem::Domain(_, "INVALID_POSITION" | "MEDIA_UNAVAILABLE", _),
            ) => {}
            Err(e) => return Err(e),
        }
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::OK)
}

async fn set_hidden(
    conn: &mut PgConnection,
    user: Uuid,
    item: Uuid,
    hidden: bool,
) -> Result<(), Problem> {
    let changed = sqlx::query_scalar::<_, bool>(
        "WITH p AS (UPDATE user_progress SET hidden_revision=CASE WHEN $3 THEN revision END
              WHERE user_id=$1 AND item_id=$2 AND position IS NOT NULL RETURNING 1),
           c AS (UPDATE user_completion SET hidden_revision=CASE WHEN $3 THEN revision END
              WHERE user_id=$1 AND item_id=$2 AND completed RETURNING 1)
         SELECT EXISTS(SELECT FROM p) OR EXISTS(SELECT FROM c)",
    )
    .bind(user)
    .bind(item)
    .bind(hidden)
    .fetch_one(conn)
    .await
    .map_err(pg::Error::from)?;
    if changed {
        Ok(())
    } else {
        Err(Problem::Missing)
    }
}

async fn hide_item(
    State(api): State<Api>,
    Extension(p): Extension<Principal>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Json<Value>, Problem> {
    let item = super::catalog::resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &p).await?;
    store::book(&mut tx, p.user_id, item, true).await?;
    if method != Method::HEAD {
        set_hidden(&mut tx, p.user_id, item, true).await?;
    }
    let user = super::user_payload(&mut tx, p.user_id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(user))
}

async fn hide_series(
    State(api): State<Api>,
    Extension(p): Extension<Principal>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Json<Value>, Problem> {
    series_preference(api, p, id, method, headers, true).await
}
async fn show_series(
    State(api): State<Api>,
    Extension(p): Extension<Principal>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Json<Value>, Problem> {
    series_preference(api, p, id, method, headers, false).await
}

const SERIES_VISIBLE: &str = "SELECT FROM item_entities a JOIN named_entities e USING(entity_id)
    JOIN catalog_items i USING(item_id) JOIN library_grants g USING(library_id)
    WHERE g.user_id=$1 AND g.can_read AND NOT i.hidden AND e.kind='series'";

pub(super) async fn hidden_series(
    conn: &mut PgConnection,
    user: Uuid,
) -> Result<Vec<Uuid>, Problem> {
    Ok(sqlx::query_scalar(&format!("SELECT entity_id FROM abs_hidden_series h
        WHERE h.user_id=$1 AND EXISTS({SERIES_VISIBLE} AND a.entity_id=h.entity_id) ORDER BY entity_id"))
        .bind(user).fetch_all(conn).await.map_err(pg::Error::from)?)
}

async fn series_preference(
    api: Api,
    p: Principal,
    id: String,
    method: Method,
    headers: HeaderMap,
    hide: bool,
) -> Result<Json<Value>, Problem> {
    let id = super::catalog::resource_id(&id)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &p).await?;
    let visible: bool = sqlx::query_scalar(&format!(
        "SELECT EXISTS({SERIES_VISIBLE} AND a.entity_id=$2)"
    ))
    .bind(p.user_id)
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if !visible {
        return Err(Problem::Missing);
    }
    if method != Method::HEAD {
        let query = if hide {
            "INSERT INTO abs_hidden_series(user_id,entity_id) VALUES($1,$2) ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM abs_hidden_series WHERE user_id=$1 AND entity_id=$2"
        };
        sqlx::query(query)
            .bind(p.user_id)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    }
    let user = super::user_payload(&mut tx, p.user_id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(user))
}

async fn delete_progress(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<StatusCode, Problem> {
    let item = path_id(path)?;
    let user = principal.user_id;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    store::book(&mut tx, user, item, true).await?;
    let prior = store::progress(&mut tx, user, item).await?;
    if prior.position.is_none() && !completed(&mut tx, user, item).await? {
        return Err(Problem::Missing);
    }
    store::set_progress(&mut tx, user, item, prior.revision + 1, None).await?;
    set_completed(&mut tx, user, item, false).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::OK)
}
