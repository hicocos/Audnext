use std::collections::BTreeSet;

use axum::{
    Json, Router,
    extract::{
        Extension, Path, Query, Request, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Connection, Postgres, Transaction, types::Json as SqlJson};
use uuid::Uuid;

use super::{
    Problem, RequestId, RequestTimings,
    auth::Api,
    books::{Receipt, input, path_id},
    media,
};
use crate::{
    derived::store as derived,
    pg::{
        self, catalog,
        identity::Principal,
        playback::{self as store, Position, Session, Timeline},
    },
    scan::{media_dir, objects, track_health},
};

pub(super) const INVALID_POSITION: Problem = Problem::Domain(
    StatusCode::UNPROCESSABLE_ENTITY,
    "INVALID_POSITION",
    "位置与媒体时间轴不一致",
);
pub(super) const RESUME_REQUIRED: Problem = Problem::Domain(
    StatusCode::CONFLICT,
    "RESUME_POSITION_REQUIRED",
    "请在当前版本选择明确的起播位置",
);
pub(super) const MEDIA_UNAVAILABLE: Problem = Problem::Domain(
    StatusCode::CONFLICT,
    "MEDIA_UNAVAILABLE",
    "整本书缺少可信的可播放媒体，请重新扫描",
);
const SESSION_CLOSED: Problem = Problem::Domain(
    StatusCode::CONFLICT,
    "SESSION_CLOSED",
    "控制会话已结束，请新建会话",
);

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/playback/sessions", post(create))
        .route(
            "/api/v1/playback/sessions/cancel-creation",
            post(cancel_creation),
        )
        .route("/api/v1/playback/sessions/{session_id}", get(read))
        .route(
            "/api/v1/playback/sessions/{session_id}/playback",
            get(description).post(target),
        )
        .route("/api/v1/playback/sessions/{session_id}/renew", post(renew))
        .route("/api/v1/playback/sessions/{session_id}/close", post(close))
        .route_layer(axum::middleware::from_fn(require_playback_channel))
}

pub(super) const APP_PLAYBACK_REQUIRED: Problem = Problem::Domain(
    StatusCode::FORBIDDEN,
    "APP_PLAYBACK_REQUIRED",
    "使用 App 令牌播放需要已登记的 App 连接",
);

pub(super) fn app_access(channel: Option<&super::AppChannel>, headers: &HeaderMap) -> bool {
    // The listener supplies AppChannel. The handler validates the Bearer token.
    channel.is_some() && headers.contains_key(axum::http::header::AUTHORIZATION)
}

// Cookie requests are authenticated by the native handlers, including the
// existing same-origin requirement on writes. Device tokens use the App listener.
pub(super) fn playback_channel(channel: Option<&super::AppChannel>, headers: &HeaderMap) -> bool {
    match channel {
        Some(_) => app_access(channel, headers),
        None => !headers.contains_key(axum::http::header::AUTHORIZATION),
    }
}

async fn require_playback_channel(
    request: Request,
    next: axum::middleware::Next,
) -> Result<axum::response::Response, Problem> {
    if !playback_channel(request.extensions().get(), request.headers()) {
        return Err(APP_PLAYBACK_REQUIRED);
    }
    Ok(next.run(request).await)
}

pub(super) fn check_app(
    channel: Option<&super::AppChannel>,
    headers: &HeaderMap,
) -> Result<(), Problem> {
    if app_access(channel, headers) {
        Ok(())
    } else {
        Err(APP_PLAYBACK_REQUIRED)
    }
}

pub(super) async fn require_app(
    request: Request,
    next: axum::middleware::Next,
) -> Result<axum::response::Response, Problem> {
    check_app(request.extensions().get(), request.headers())?;
    Ok(next.run(request).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    device_id: Uuid,
    item_id: Uuid,
    capabilities: Capabilities,
    preference: Preference,
    #[serde(default, deserialize_with = "super::books::present")]
    media_version_id: Option<Uuid>,
    #[serde(default, deserialize_with = "super::books::present")]
    start_position: Option<Position>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Capabilities {
    formats: Vec<Format>,
    hls: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Format {
    container: String,
    codec: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Preference {
    Auto,
    DirectOnly,
}

impl Create {
    fn validate(&self) -> Result<(), Problem> {
        let formats: BTreeSet<_> = self
            .capabilities
            .formats
            .iter()
            .map(|pair| (&pair.container, &pair.codec))
            .collect();
        if formats.len() > 32
            || formats.len() != self.capabilities.formats.len()
            || !formats.iter().all(|(a, b)| {
                catalog::valid_text(a, 32)
                    && !a.is_empty()
                    && catalog::valid_text(b, 32)
                    && !b.is_empty()
            })
        {
            return Err(Problem::InvalidFields);
        }
        Ok(())
    }

    fn supports(&self, track: &store::Track) -> bool {
        self.capabilities.formats.iter().any(|pair| {
            track.container.as_deref() == Some(&pair.container)
                && track.codec.as_deref() == Some(&pair.codec)
        })
    }

    fn mp4(&self) -> bool {
        self.capabilities
            .formats
            .iter()
            .any(|pair| pair.container == "mp4" && pair.codec == "aac")
    }

    fn playback_mode(&self, timeline: &Timeline) -> Result<&'static str, Problem> {
        if timeline
            .tracks
            .iter()
            .all(|track| track.content_type.is_some() && self.supports(track))
        {
            return Ok("direct");
        }
        let mp4 = self.mp4();
        if matches!(self.preference, Preference::DirectOnly) || (!mp4 && !self.capabilities.hls) {
            return Err(Problem::Domain(
                StatusCode::CONFLICT,
                "DIRECT_UNSUPPORTED",
                "设备能力与可用的音频封装和编码不兼容",
            ));
        }
        if mp4
            && timeline
                .tracks
                .iter()
                .all(|track| track.codec.as_deref() == Some("aac"))
        {
            return Ok("remux");
        }
        Ok("transcode")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    position: Position,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetQuery {
    target_id: Uuid,
}

pub(super) fn active(session: &Session) -> Result<(), Problem> {
    match session.state.as_str() {
        "closed" => Err(SESSION_CLOSED),
        "suspended" => Err(Problem::Domain(
            StatusCode::CONFLICT,
            "SESSION_SUSPENDED",
            "请先续期，再选择播放目标",
        )),
        _ => Ok(()),
    }
}

fn describe(session: &Session, timeline: &Timeline, target: Uuid, position: Position) -> Value {
    let version = timeline.media_version_id;
    let resources = timeline
        .tracks
        .iter()
        .map(|track| {
            let id = track.track_id;
            json!({
                "kind": "tracks", "resource_id": id, "track_id": id,
                "url": format!("/api/v1/media/{version}/tracks/{id}"),
                "content_type": track.content_type,
                "time_origin_ms": track.offset_ms, "etag": media::source_etag(id, &track.sha256, track.snapshot_cache_key),
                "length_bytes": track.size_bytes,
            })
        })
        .collect::<Vec<_>>();
    json!({
        "session": session.value(), "target_id": target, "timeline": timeline,
        "position": position, "mode": "direct", "state": "ready", "job_id": null,
        "resources": resources,
    })
}

pub(super) async fn available(
    api: &Api,
    timeline: &Timeline,
    request_id: Option<RequestId>,
) -> Result<(), Problem> {
    if !timeline.complete() || timeline.has_unavailable_snapshot() {
        return Err(MEDIA_UNAVAILABLE);
    }
    let dir = media_dir();
    for track in &timeline.tracks {
        if track.container.is_none() {
            return Err(MEDIA_UNAVAILABLE);
        }
        if !objects::available(
            &objects::path(&dir, &track.sha256, track.size_bytes),
            track.size_bytes,
        )
        .await
        {
            track_health::report_unavailable(
                api.runtime.pg(),
                timeline.media_version_id,
                &track.sha256,
                track.size_bytes,
                request_id.map(|id| id.0),
                "MEDIA_UNAVAILABLE",
            )
            .await;
            return Err(MEDIA_UNAVAILABLE);
        }
    }
    Ok(())
}

pub(super) async fn require_snapshot(
    conn: &mut sqlx::PgConnection,
    version: Uuid,
) -> Result<(), Problem> {
    if store::has_unavailable_snapshot(conn, version).await? {
        return Err(MEDIA_UNAVAILABLE);
    }
    Ok(())
}

pub(super) async fn resume_position(
    conn: &mut sqlx::PgConnection,
    item: Uuid,
    layout: &Timeline,
    position: Option<Position>,
) -> Result<Position, Problem> {
    match position {
        Some(position) if layout.includes(position) => Ok(position),
        Some(position) => {
            let previous = store::timeline(conn, item, position.media_version_id).await?;
            layout.map(&previous, position).ok_or(RESUME_REQUIRED)
        }
        None => layout.at(0).ok_or(MEDIA_UNAVAILABLE),
    }
}

fn receipt_version(value: &Value) -> Result<Uuid, Problem> {
    serde_json::from_value(value["session"]["media_version_id"].clone())
        .map_err(|_| Problem::Unavailable("invalid_creation_receipt"))
}

const PREPARATION_FAILED: Problem = Problem::Domain(
    StatusCode::CONFLICT,
    "PLAYBACK_PREPARATION_FAILED",
    "播放目标的媒体准备未完成",
);

async fn select_derived(
    api: &Api,
    conn: &mut sqlx::PgConnection,
    session: &Session,
    timeline: &Timeline,
    position: Position,
) -> Result<Uuid, Problem> {
    Ok(derived::select(conn, api.runtime.derived(), session, timeline, position).await?)
}

async fn describe_derived(
    conn: &mut sqlx::PgConnection,
    session: &Session,
    timeline: &Timeline,
    target: Uuid,
    position: Position,
    job: Uuid,
) -> Result<Value, Problem> {
    let (state, files) = derived::status(conn, job, position.book_ms).await?;
    let mut response = json!({
        "session": session.value(), "target_id": target, "timeline": timeline,
        "position": position, "mode": session.playback_mode, "job_id": job,
    });
    if files.is_empty() {
        if matches!(
            state.as_str(),
            "succeeded" | "failed" | "cancelled" | "cancel_requested"
        ) {
            return Err(PREPARATION_FAILED);
        }
        response["state"] = json!("preparing");
        response["retry_after_seconds"] = json!(1);
    } else {
        let manifest = derived::is_manifest(conn, job).await?;
        let (kind, content_type) = if manifest {
            ("manifests", "application/vnd.apple.mpegurl")
        } else {
            ("artifacts", "audio/mp4")
        };
        let window_end = if manifest {
            Some(derived::window_end(conn, job).await?)
        } else {
            None
        };
        let version = timeline.media_version_id;
        response["state"] = json!("ready");
        response["resources"] = json!(
            files
                .iter()
                .map(|file| {
                    let id = if manifest { job } else { file.file_id };
                    let mut resource = json!({
                        "kind": kind, "resource_id": id, "track_id": file.track_id,
                        "url": format!("/api/v1/media/{version}/{kind}/{id}"),
                        "content_type": content_type, "time_origin_ms": file.origin_ms,
                        "etag": (!manifest).then(|| media::etag(id, &file.sha256)),
                        "length_bytes": (!manifest).then_some(file.size_bytes),
                    });
                    if let Some(end) = window_end {
                        resource["window_end_ms"] = json!(end);
                    }
                    resource
                })
                .collect::<Vec<_>>()
        );
    }
    Ok(response)
}

struct CreationReceipts<'a> {
    created: Receipt<'a>,
    cancelled: Receipt<'a>,
}

impl<'a> CreationReceipts<'a> {
    fn new(
        headers: &'a HeaderMap,
        principal: &'a Principal,
        digest: Vec<u8>,
    ) -> Result<Self, Problem> {
        let target = "/playback/sessions";
        Ok(Self {
            created: Receipt::new(
                headers,
                principal,
                "createPlaybackSession",
                target.into(),
                digest.clone(),
            )?,
            cancelled: Receipt::new(
                headers,
                principal,
                "cancelPlaybackSessionCreation",
                target.into(),
                digest,
            )?,
        })
    }

    async fn read(&self, conn: &mut sqlx::PgConnection) -> Result<Option<Value>, Problem> {
        // A single snapshot sees both committed outcomes of this command.
        let (created, cancelled) = self.created.read_pair(&self.cancelled, conn).await?;
        if cancelled.is_some() {
            return Err(SESSION_CLOSED);
        }
        Ok(created)
    }

    async fn before_write(&self, conn: &mut sqlx::PgConnection) -> Result<Option<Value>, Problem> {
        // Create and cancel serialize on this key until their transactions finish.
        self.created.lock(conn).await?;
        self.read(conn).await
    }
}

async fn create(
    State(api): State<Api>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let mut trace = RequestTimings::new(&request, "playback_create_timings");
    let request_id = request.extensions().get::<RequestId>().copied();
    let headers = request.headers().clone();
    let (cmd, digest) = input::<Create>(request).await?;
    let credential = api.credential(&headers, true, false)?;
    let pg = api.runtime.pg();
    let mut conn = trace.phase("preflight_acquire", pg.acquire()).await?;
    let principal = trace
        .phase(
            "preflight_authenticate",
            api.authenticate_credential(&mut conn, &credential),
        )
        .await?;
    cmd.validate()?;
    if cmd.device_id != principal.device_id {
        return Err(Problem::Forbidden);
    }
    let receipts = CreationReceipts::new(&headers, &principal, digest)?;
    let current = trace
        .phase(
            "book_read",
            store::playable_book(&mut conn, principal.user_id, cmd.item_id, false),
        )
        .await?;
    let existing = trace
        .phase("preflight_receipts", receipts.read(&mut conn))
        .await?;
    if let Some(value) = existing {
        require_snapshot(&mut conn, receipt_version(&value)?).await?;
        return Ok((StatusCode::CREATED, Json(value)));
    }
    let version = cmd.media_version_id.or(current).ok_or(MEDIA_UNAVAILABLE)?;
    let layout = trace
        .phase("timeline", store::timeline(&mut conn, cmd.item_id, version))
        .await?;
    drop(conn);
    trace
        .phase("track_objects", available(&api, &layout, request_id))
        .await?;

    let mode = cmd.playback_mode(&layout)?;
    let mut conn = trace.phase("write_acquire", pg.acquire()).await?;
    let mut tx = trace
        .phase("write_begin", conn.begin())
        .await
        .map_err(pg::Error::from)?;
    pg::accounts::lock_user(&mut tx, principal.user_id).await?;
    trace
        .phase(
            "write_authenticate",
            api.authenticate_credential(&mut tx, &credential),
        )
        .await?;
    let current = trace
        .phase(
            "book_lock",
            store::playable_book(&mut tx, principal.user_id, cmd.item_id, true),
        )
        .await?;
    if let Some(value) = trace
        .phase("write_receipts", receipts.before_write(&mut tx))
        .await?
    {
        require_snapshot(&mut tx, receipt_version(&value)?).await?;
        return Ok((StatusCode::CREATED, Json(value)));
    }
    pg::accounts::playback_admission(&mut tx, principal.user_id).await?;
    if cmd.media_version_id.is_none() && current != Some(version) {
        return Err(Problem::Related(
            "MEDIA_VERSION_CHANGED",
            "current_media_version_id",
            current,
        ));
    }
    require_snapshot(&mut tx, version).await?;
    let progress = trace
        .phase(
            "progress_read",
            store::progress(&mut tx, principal.user_id, cmd.item_id),
        )
        .await?;
    let position = match cmd.start_position {
        Some(position) if layout.includes(position) => position,
        Some(_) => return Err(INVALID_POSITION),
        None => resume_position(&mut tx, cmd.item_id, &layout, progress.position).await?,
    };
    let target = Uuid::new_v4();
    let session = trace
        .phase(
            "session_insert",
            store::create_session(
                &mut tx,
                &principal,
                cmd.item_id,
                progress.revision,
                position,
                store::SessionOptions {
                    target,
                    mode,
                    hls: cmd.capabilities.hls,
                    mp4: cmd.mp4(),
                },
            ),
        )
        .await?;
    let id = session.session_id;
    let value = if mode == "direct" {
        describe(&session, &layout, target, position)
    } else {
        let job = select_derived(&api, &mut tx, &session, &layout, position).await?;
        sqlx::query("UPDATE playback_sessions SET target_job_id=$2 WHERE session_id=$1")
            .bind(id)
            .bind(job)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
        describe_derived(&mut tx, &session, &layout, target, position, job).await?
    };
    trace
        .phase("receipt_insert", receipts.created.save(&mut tx, &value))
        .await?;
    trace
        .phase("commit", tx.commit())
        .await
        .map_err(pg::Error::from)?;
    Ok((StatusCode::CREATED, Json(value)))
}

async fn cancel_creation(State(api): State<Api>, request: Request) -> Result<StatusCode, Problem> {
    let headers = request.headers().clone();
    let (cmd, digest) = input::<Create>(request).await?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    cmd.validate()?;
    if cmd.device_id != principal.device_id {
        return Err(Problem::Forbidden);
    }

    let receipts = CreationReceipts::new(&headers, &principal, digest)?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    store::playable_book(&mut tx, principal.user_id, cmd.item_id, false).await?;
    receipts.created.lock(&mut tx).await?;
    let (created, cancelled) = receipts
        .created
        .read_pair(&receipts.cancelled, &mut tx)
        .await?;
    if cancelled.is_none() {
        if let Some(value) = created {
            let id = serde_json::from_value(value["session"]["session_id"].clone())
                .map_err(|_| Problem::Unavailable("invalid_creation_receipt"))?;
            load(&mut tx, &principal, id, true).await?;
            release_session(&mut tx, id).await?;
        }
        receipts.cancelled.save(&mut tx, &Value::Null).await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn replay(
    receipt: &Receipt<'_>,
    mut tx: Transaction<'_, Postgres>,
) -> Result<Option<Value>, Problem> {
    let old = receipt.lookup(&mut tx).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(old)
}

pub(super) async fn load(
    conn: &mut sqlx::PgConnection,
    principal: &Principal,
    id: Uuid,
    lock: bool,
) -> Result<Session, Problem> {
    Ok(store::session(
        conn,
        principal.user_id,
        principal.device_id,
        id,
        false,
        lock,
    )
    .await?)
}

async fn read(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Ok(Json(
        load(&mut conn, &principal, path_id(path)?, false)
            .await?
            .value(),
    ))
}

async fn description(
    State(api): State<Api>,
    headers: HeaderMap,
    request_id: Option<Extension<RequestId>>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<TargetQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let target = query.map_err(|_| Problem::Invalid)?.0.target_id;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let session = load(&mut conn, &principal, path_id(path)?, false).await?;
    active(&session)?;
    let position = session
        .target_position
        .filter(|_| session.target_id == Some(target))
        .ok_or(Problem::Related(
            "PLAYBACK_TARGET_CHANGED",
            "current_target_id",
            session.target_id,
        ))?
        .0;
    let layout = store::timeline(&mut conn, session.item_id, session.version_id).await?;
    if layout.has_unavailable_snapshot() {
        return Err(MEDIA_UNAVAILABLE);
    }
    if session.playback_mode != "direct" {
        let job = session.target_job_id.ok_or(PREPARATION_FAILED)?;
        return Ok(Json(
            describe_derived(&mut conn, &session, &layout, target, position, job).await?,
        ));
    }
    drop(conn);
    available(&api, &layout, request_id.map(|Extension(id)| id)).await?;
    Ok(Json(describe(&session, &layout, target, position)))
}

async fn target(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let request_id = request.extensions().get::<RequestId>().copied();
    let headers = request.headers().clone();
    let (cmd, digest) = input::<Target>(request).await?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let receipt = Receipt::new(
        &headers,
        &principal,
        "targetPlaybackPosition",
        id.to_string(),
        digest,
    )?;
    let session = load(&mut conn, &principal, id, false).await?;
    // A committed receipt can be replayed directly. The write transaction
    // still checks for a concurrent command with the same key before updating.
    if let Some(value) = receipt.read(&mut conn).await? {
        require_snapshot(&mut conn, session.version_id).await?;
        return Ok(Json(value));
    }
    active(&session)?;
    let layout = store::timeline(&mut conn, session.item_id, session.version_id).await?;
    drop(conn);
    if !layout.includes(cmd.position) {
        return Err(INVALID_POSITION);
    }
    available(&api, &layout, request_id).await?;

    let (mut conn, _, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    let session = load(&mut tx, &principal, id, true).await?;
    require_snapshot(&mut tx, session.version_id).await?;
    if let Some(value) = receipt.lookup(&mut tx).await? {
        return Ok(Json(value));
    }
    active(&session)?;
    let job = if session.playback_mode == "direct" {
        None
    } else {
        Some(select_derived(&api, &mut tx, &session, &layout, cmd.position).await?)
    };
    let target = match (session.target_id, session.target_position) {
        (Some(id), Some(position))
            if position.0 == cmd.position && session.target_job_id == job =>
        {
            id
        }
        _ => {
            let target = Uuid::new_v4();
            sqlx::query(
                "UPDATE playback_sessions SET target_id=$2,target_position=$3,target_job_id=$4 WHERE session_id=$1",
            )
            .bind(id)
            .bind(target)
            .bind(SqlJson(cmd.position))
            .bind(job)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
            target
        }
    };
    let value = if let Some(job) = job {
        describe_derived(&mut tx, &session, &layout, target, cmd.position, job).await?
    } else {
        describe(&session, &layout, target, cmd.position)
    };
    receipt.save(&mut tx, &value).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(value))
}

async fn renew(
    State(api): State<Api>,
    headers: HeaderMap,
    request_id: Option<Extension<RequestId>>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let receipt = Receipt::new(
        &headers,
        &principal,
        "renewPlaybackSession",
        id.to_string(),
        catalog::digest(&json!({"body": null, "query": {}})),
    )?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    let session = load(&mut tx, &principal, id, false).await?;
    if let Some(value) = replay(&receipt, tx).await? {
        require_snapshot(&mut conn, session.version_id).await?;
        return Ok(Json(value));
    }
    if session.state == "closed" {
        return Err(SESSION_CLOSED);
    }
    let layout = store::timeline(&mut conn, session.item_id, session.version_id).await?;
    drop(conn);
    available(&api, &layout, request_id.map(|Extension(id)| id)).await?;

    let credential = api.credential(&headers, true, false)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    pg::accounts::lock_user(&mut tx, principal.user_id).await?;
    api.authenticate_credential(&mut tx, &credential).await?;
    let session = load(&mut tx, &principal, id, true).await?;
    require_snapshot(&mut tx, session.version_id).await?;
    if let Some(value) = receipt.lookup(&mut tx).await? {
        return Ok(Json(value));
    }
    if session.state == "closed" {
        return Err(SESSION_CLOSED);
    }
    if session.state != "active" {
        pg::accounts::playback_admission(&mut tx, principal.user_id).await?;
    }
    sqlx::query(
        "UPDATE playback_sessions SET active_until=LEAST(sync_deadline_at,now()+interval '2 hours'),
         target_id=CASE WHEN active_until>now() THEN target_id END,
         target_position=CASE WHEN active_until>now() THEN target_position END,
         target_job_id=CASE WHEN active_until>now() THEN target_job_id END WHERE session_id=$1",
    ).bind(id).execute(&mut *tx).await.map_err(pg::Error::from)?;
    let value = load(&mut tx, &principal, id, false).await?.value();
    receipt.save(&mut tx, &value).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(value))
}

async fn close(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    load(&mut tx, &principal, id, true).await?;
    release_session(&mut tx, id).await?;
    let value = load(&mut tx, &principal, id, false).await?.value();
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(value))
}

pub(super) async fn release_session(
    conn: &mut sqlx::PgConnection,
    id: Uuid,
) -> Result<(), pg::Error> {
    sqlx::query("UPDATE playback_sessions SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL WHERE session_id=$1 AND NOT closed")
        .bind(id).execute(conn).await?;
    Ok(())
}
