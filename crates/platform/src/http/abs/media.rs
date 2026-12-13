use axum::{
    Json, Router,
    extract::{
        Extension, Path, Query, Request, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderMap, Method, StatusCode},
    response::Response,
    routing::{get, post},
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
        media::SourceTrack,
        playback::{self, INVALID_POSITION, MEDIA_UNAVAILABLE},
    },
    pg::{
        self,
        identity::Principal,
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
        .route("/api/session/{id}", get(session))
        .route("/api/session/{id}/sync", post(sync))
        .route("/api/session/{id}/close", post(close))
        .route("/api/session/{id}/track/{index}", get(track))
        .route_layer(axum::middleware::from_fn(playback::require_app))
        .route("/api/me/progress", get(all_progress))
        .route(
            "/api/me/progress/{id}",
            get(progress).patch(update_progress).delete(delete_progress),
        )
        .route("/api/me/items-in-progress", get(items_in_progress))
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
    fn check_direct(&self, layout: &Timeline) -> Result<(), Problem> {
        let direct = self.force_direct_play.enabled()?;
        let transcode = self.force_transcode.enabled()?;
        for track in &layout.tracks {
            let mime = track.content_type.as_ref().ok_or(MEDIA_UNAVAILABLE)?;
            if !direct
                && (transcode
                    || self
                        .supported_mime_types
                        .as_ref()
                        .is_some_and(|supported| !supported.contains(mime)))
            {
                return Err(DIRECT_UNSUPPORTED);
            }
        }
        Ok(())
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
    let version = store::playable_book(&mut conn, principal.user_id, item, false)
        .await?
        .ok_or(MEDIA_UNAVAILABLE)?;
    let layout = store::timeline(&mut conn, item, version).await?;
    drop(conn);
    playback::available(&api, &layout, request_id).await?;
    options.check_direct(&layout)?;

    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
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
    let session = store::create_session(
        &mut tx,
        &principal,
        item,
        progress.revision,
        position,
        store::SessionOptions {
            target: Uuid::new_v4(),
            mode: "direct",
            hls: false,
            mp4: false,
        },
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    drop(conn);
    Ok(Json(session_json(
        &session,
        &layout,
        book,
        position.book_ms,
        options.media_player.as_deref(),
        session_started_at(&session),
        0,
    )))
}

async fn session(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    request_id: Option<Extension<RequestId>>,
) -> Result<Json<SessionReply>, Problem> {
    let mut conn = api.runtime.pg().acquire().await?;
    let session = playback::load(&mut conn, &principal, path_id(path)?, false).await?;
    playback::active(&session)?;
    let layout = store::timeline(&mut conn, session.item_id, session.version_id).await?;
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
        &session,
        &layout,
        book,
        book_ms,
        None,
        updated_at,
        listened_seconds,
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
    session: &Session,
    layout: &Timeline,
    book: Detail,
    book_ms: i64,
    media_player: Option<&str>,
    updated_at: DateTime<Utc>,
    listened_seconds: i64,
) -> SessionReply {
    let id = session.session_id;
    let item = session.item_id;
    let audio_tracks = layout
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
        .collect();
    // Library chapters are zero-based, session chapters are one-based.
    let chapters = layout
        .chapters
        .iter()
        .enumerate()
        .map(|(index, chapter)| Chapter::from_tracklist(index + 1, chapter))
        .collect();
    let metadata = &book.media.fields["metadata"];
    let fields = json!({
        "id": id, "userId": session.user_id, "libraryId": book.fields["libraryId"],
        "libraryItemId": item, "bookId": item, "mediaId": item, "episodeId": null,
        "mediaType": "book", "mediaMetadata": metadata,
        "displayTitle": metadata["title"], "displayAuthor": metadata["authorName"],
        "coverPath": book.media.fields["coverPath"], "duration": seconds(layout.duration_ms),
        "playMethod": 0, "mediaPlayer": media_player,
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
    let session = playback::load(&mut conn, &principal, uuid(&id)?, false).await?;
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

fn book_ms(value: f64, duration_ms: i64) -> Result<i64, Problem> {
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
    report(&api, &principal, path_id(path)?, request, false).await
}

async fn close(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    report(&api, &principal, path_id(path)?, request, true).await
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

async fn set_completed(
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
    updated_at: Option<DateTime<Utc>>,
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
            "hideFromContinueListening": false, "ebookLocation": null, "ebookProgress": null,
            "lastUpdate": last_update, "startedAt": last_update,
            "finishedAt": self.finished.then_some(last_update).filter(|time| *time > 0),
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
            SELECT item_id,p.position,p.last_confirmed_at,COALESCE(c.completed,false) AS completed
            FROM (SELECT item_id,position,last_confirmed_at FROM user_progress
                  WHERE user_id=$1 AND ($2::uuid IS NULL OR item_id=$2)) p
            FULL JOIN (SELECT item_id,completed FROM user_completion
                       WHERE user_id=$1 AND completed AND ($2::uuid IS NULL OR item_id=$2)) c USING(item_id)
            WHERE p.position IS NOT NULL OR c.completed
         ), recorded AS (
            SELECT i.item_id,COALESCE((a.position->>'book_ms')::bigint,0) AS book_ms,
                   COALESCE(m.duration_ms,0) AS duration_ms,a.completed,
                   a.last_confirmed_at AS updated_at,COALESCE(g.can_play,true) AS can_play
            FROM activity a JOIN catalog_items i USING(item_id)
            JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=$1 AND g.can_read
            LEFT JOIN media_versions m ON m.item_id=i.item_id
                AND m.version_id=COALESCE((a.position->>'media_version_id')::uuid,i.version_id)
            WHERE NOT i.hidden
         ), projected AS (
            SELECT *,completed OR (duration_ms>0 AND book_ms>=duration_ms) AS finished FROM recorded
         )
         SELECT item_id,book_ms,duration_ms,finished,updated_at FROM projected
         WHERE ($3::bigint IS NULL OR (can_play AND NOT finished AND book_ms>0))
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
    if input.current_time.is_none() && input.progress.is_none() && input.is_finished.is_none() {
        return Err(Problem::InvalidFields);
    }
    let user = principal.user_id;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let version = store::book(&mut tx, user, item, true)
        .await?
        .ok_or(MEDIA_UNAVAILABLE)?;
    let layout = store::position_layout(&mut tx, item, version).await?;
    if !layout.complete() {
        return Err(MEDIA_UNAVAILABLE);
    }
    let prior = store::progress(&mut tx, user, item).await?;
    let finished = completed(&mut tx, user, item).await?
        || (prior.position.is_some() && prior.position == layout.at(layout.duration_ms));
    let ms = match (input.is_finished, input.current_time, input.progress) {
        (Some(true), _, _) => layout.duration_ms,
        (_, Some(time), _) => book_ms(time, layout.duration_ms)?,
        (_, None, Some(progress)) if (0.0..=1.0).contains(&progress) => {
            (progress * layout.duration_ms as f64).round() as i64
        }
        (_, None, Some(_)) => return Err(Problem::InvalidFields),
        (Some(false), None, None) if finished => 0,
        _ => return Ok(StatusCode::OK),
    };
    let position = layout.at(ms).ok_or(INVALID_POSITION)?;
    if prior.position != Some(position) {
        store::set_progress(&mut tx, user, item, prior.revision + 1, Some(position)).await?;
    }
    set_completed(&mut tx, user, item, ms == layout.duration_ms).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::OK)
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
