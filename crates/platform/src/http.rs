mod abs;
mod accounts;
mod auth;
mod avatar_search;
mod books;
mod catalog;
mod cleanup;
mod geetest;
mod input;
mod listening;
mod media;
mod media_access;
mod playback;
mod plugin_packages;
pub(crate) mod releases;
pub(crate) mod telegram;
pub use plugin_packages::install_package;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::{Body, HttpBody},
    extract::{MatchedPath, Request, State},
    http::{HeaderValue, Method, StatusCode, Version, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::json;
use tokio::{
    sync::{Mutex, Semaphore},
    time::timeout,
};
use uuid::Uuid;

use crate::{
    config::Config,
    metrics::Metrics,
    pg::{self, Pg},
};

#[derive(Clone)]
pub struct Runtime(Arc<Service>);

#[derive(Clone, Copy)]
struct ProbeResult {
    finished: Instant,
    result: Result<(), Problem>,
}

#[derive(Default)]
struct SharedProbe(Mutex<Option<ProbeResult>>);

impl SharedProbe {
    // Docker, the edge and local monitoring can all arrive together. Share
    // only a check that completed during this request. The next independent
    // request must see a fresh grant, storage, or recovery result.
    async fn run(&self, check: impl Future<Output = Result<(), Problem>>) -> Result<(), Problem> {
        let arrived = Instant::now();
        let mut last = self.0.lock().await;
        if let Some(probe) = *last
            && probe.finished > arrived
        {
            return probe.result;
        }
        let result = check.await;
        *last = Some(ProbeResult {
            finished: Instant::now(),
            result,
        });
        result
    }
}

struct Service {
    config: Config,
    derived: crate::derived::Settings,
    derived_integrity: crate::derived::integrity::Verifier,
    pg: Pg,
    metrics: Metrics,
    draining: AtomicBool,
    worker_database_ready: AtomicBool,
    worker_ready: AtomicBool,
    is_worker: bool,
    download_edge: Option<pg::transfers::Edge>,
    notification_relay: Option<pg::notifications::Relay>,
    smtp_key: Option<crate::smtp::Key>,
    telegram: Option<telegram::Service>,
    releases: releases::Checker,
    active: Semaphore,
    waiting: Semaphore,
    readiness: SharedProbe,
    queue_scrape: SharedProbe,
}

impl Runtime {
    pub fn new(config: Config, worker: bool) -> anyhow::Result<Self> {
        let metrics = Metrics::new()?;
        let (role, name, connections) = if worker {
            (
                "WORKER",
                "audiobook-worker",
                config.budget.worker_connections,
            )
        } else {
            ("API", "audiobook-api", config.budget.api_connections)
        };
        let pg = Pg::new(role, name, connections, &config, metrics.clone())?;
        Ok(Self(Arc::new(Service {
            notification_relay: pg::notifications::Relay::from_env()?,
            smtp_key: crate::smtp::Key::from_env()?,
            releases: releases::Checker::default(),
            telegram: if worker {
                None
            } else {
                Some(telegram::Service::new()?)
            },
            active: Semaphore::new(config.inflight),
            waiting: Semaphore::new(config.waiting),
            readiness: SharedProbe::default(),
            queue_scrape: SharedProbe::default(),
            config,
            derived: crate::derived::Settings::from_env()?,
            derived_integrity: crate::derived::integrity::Verifier::default(),
            pg,
            metrics,
            is_worker: worker,
            download_edge: if worker {
                None
            } else {
                pg::transfers::Edge::from_env()?
            },
            draining: AtomicBool::new(false),
            worker_database_ready: AtomicBool::new(false),
            worker_ready: AtomicBool::new(false),
        })))
    }

    pub fn config(&self) -> &Config {
        &self.0.config
    }
    pub fn pg(&self) -> &Pg {
        &self.0.pg
    }

    pub(crate) fn notification_relay(&self) -> Option<&pg::notifications::Relay> {
        self.0.notification_relay.as_ref()
    }

    fn telegram(&self) -> &telegram::Service {
        self.0.telegram.as_ref().expect("Telegram is API-only")
    }

    pub(crate) fn smtp_key(&self) -> Option<&crate::smtp::Key> {
        self.0.smtp_key.as_ref()
    }

    pub(crate) fn download_edge(&self) -> Option<&pg::transfers::Edge> {
        self.0.download_edge.as_ref()
    }

    pub(crate) fn metrics(&self) -> &Metrics {
        &self.0.metrics
    }

    pub fn begin_drain(&self) {
        self.0.draining.store(true, Ordering::Release);
        // Release queued requests immediately. Existing permits remain valid
        // while in-flight requests finish within the drain deadline.
        self.0.active.close();
        self.0.waiting.close();
    }

    pub fn is_draining(&self) -> bool {
        self.0.draining.load(Ordering::Acquire)
    }

    pub(crate) fn derived(&self) -> &crate::derived::Settings {
        &self.0.derived
    }

    pub(crate) fn worker_ready(&self) -> bool {
        !self.is_draining() && self.0.worker_ready.load(Ordering::Acquire)
    }

    // Account maintenance and mail need a compatible, authorized database
    // but do not depend on the availability of the audio volume.
    pub(crate) fn worker_database_ready(&self) -> bool {
        !self.is_draining() && self.0.worker_database_ready.load(Ordering::Acquire)
    }

    pub(crate) async fn probe_worker_database(&self) -> Result<(), pg::Error> {
        let result = self.pg().ready().await;
        self.0
            .worker_database_ready
            .store(result.is_ok(), Ordering::Release);
        result
    }

    pub fn set_worker_ready(&self, ready: bool) {
        self.0.worker_ready.store(ready, Ordering::Release);
    }
}

pub fn router(runtime: Runtime, origin: Option<String>) -> anyhow::Result<Router> {
    let mut routes = Router::new()
        .route(
            "/healthz",
            get(|| async { Json(json!({"status": "alive"})) }),
        )
        .route("/readyz", get(ready));
    if origin.is_none() {
        routes = routes.route("/metrics", get(worker_metrics));
    }
    let mut routes = routes
        .with_state(runtime.clone())
        .method_not_allowed_fallback(|| async { Problem::Invalid });
    if let Some(origin) = origin {
        routes = routes.merge(auth::routes(runtime.clone(), origin)?);
    }
    Ok(routes
        .fallback(|| async { Problem::Missing })
        .layer(middleware::from_fn_with_state(runtime, request_context)))
}

// Only the server bound to the private App socket installs this extension.
#[derive(Clone, Copy)]
pub(crate) struct AppChannel;

async fn worker_metrics(State(runtime): State<Runtime>) -> Result<Response, Problem> {
    // Bound the entire wait, including joining another monitor's query.
    timeout(
        Duration::from_millis(250),
        runtime.0.queue_scrape.run(async {
            crate::scan::execution::report_queue(runtime.pg()).await?;
            crate::derived::cache::metrics(runtime.pg()).await?;
            Ok(())
        }),
    )
    .await
    .map_err(|_| Problem::Unavailable("metrics_queue"))??;
    runtime.pg().report_pool();
    let text = runtime
        .metrics()
        .render()
        .map_err(|_| Problem::Unavailable("metrics"))?;
    Ok((
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        text,
    )
        .into_response())
}

async fn ready(State(runtime): State<Runtime>) -> Result<Json<serde_json::Value>, Problem> {
    if runtime.is_draining() {
        return Err(Problem::Unavailable("draining"));
    }
    if runtime.0.is_worker {
        if !runtime.worker_ready() {
            return Err(Problem::Unavailable("worker_probe"));
        }
    } else {
        runtime
            .0
            .readiness
            .run(async {
                runtime.pg().ready().await?;
                if !crate::scan::track_store_ready(false).await {
                    return Err(Problem::Unavailable("track_store"));
                }
                Ok(())
            })
            .await?;
        if runtime.is_draining() {
            return Err(Problem::Unavailable("draining"));
        }
    }
    Ok(Json(json!({"status": "ready"})))
}

#[derive(Clone, Copy)]
struct RequestId(Uuid);

struct RequestTimings {
    id: Option<RequestId>,
    event: &'static str,
    phases: Vec<(&'static str, f64)>,
}

impl RequestTimings {
    fn new(request: &Request, event: &'static str) -> Self {
        Self {
            id: request.extensions().get::<RequestId>().copied(),
            event,
            phases: Vec::new(),
        }
    }

    async fn phase<T>(&mut self, name: &'static str, work: impl Future<Output = T>) -> T {
        let started = Instant::now();
        let result = work.await;
        self.phases
            .push((name, started.elapsed().as_secs_f64() * 1000.0));
        result
    }
}

impl Drop for RequestTimings {
    fn drop(&mut self) {
        if let Some(RequestId(id)) = self.id {
            tracing::info!(event = self.event, request_id = %id,
                phases_ms = %serde_json::to_string(&self.phases).expect("serializable durations"));
        }
    }
}

async fn request_context(
    State(runtime): State<Runtime>,
    mut request: Request,
    next: Next,
) -> Response {
    let route = request.extensions().get::<MatchedPath>().cloned();
    let route = route.as_ref().map_or("unmatched", MatchedPath::as_str);
    let abs_client = if route.starts_with("/abs/") || route == "/abs" {
        abs::client_name(request.headers())
    } else {
        None
    };
    let request_id = Uuid::new_v4();
    request.extensions_mut().insert(RequestId(request_id));
    let started = Instant::now();
    let head = request.method() == Method::HEAD;
    let http1_body = matches!(request.version(), Version::HTTP_10 | Version::HTTP_11)
        && !request.body().is_end_stream();
    let probe = matches!(route, "/healthz" | "/readyz");

    // Testing a relay includes DNS, TLS, AUTH and the final acknowledgement to DATA.
    let request_budget = if matches!(
        route,
        "/api/v1/admin/smtp/test" | "/api/v1/auth/registration-code"
    ) && request.method() == Method::POST
    {
        runtime.config().request + crate::smtp::SEND_TIMEOUT
    } else if route == "/abs/hls/{id}/{file}" {
        runtime.config().request + std::time::Duration::from_secs(12)
    } else if route.starts_with("/api/v1/admin/telegram")
        && matches!(*request.method(), Method::PUT | Method::POST)
    {
        runtime.config().request + telegram::ADMIN_TIMEOUT
    } else if route == "/api/v1/admin/version/check" && request.method() == Method::POST {
        runtime.config().request + releases::TIMEOUT
    } else if route == "/api/v1/admin/plugin-packages/inspect/link"
        && request.method() == Method::POST
    {
        runtime.config().request + plugin_packages::remote::TIMEOUT
    } else if (route == "/api/v1/admin/entities/{entity_id}/avatar/search"
        && request.method() == Method::POST)
        || (route == "/api/v1/admin/entities/{entity_id}/avatar/previews/{preview_id}"
            && request.method() == Method::GET)
    {
        runtime.config().request + avatar_search::TIMEOUT
    } else {
        runtime.config().request
    };
    let request_budget = if request.method() == Method::POST
        && matches!(
            route,
            "/api/v1/auth/login"
                | "/api/v1/auth/join"
                | "/api/v1/auth/telegram"
                | "/api/v1/auth/registration-code"
        ) {
        request_budget + telegram::COMMUNITY_TIMEOUT
    } else {
        request_budget
    };
    let verify_request = request.method() == Method::POST
        && matches!(
            route,
            "/api/v1/auth/login"
                | "/api/v1/auth/registration-code"
                | "/api/v1/auth/join"
                | "/api/v1/auth/invite"
                | "/api/v1/auth/recover"
                | "/api/v1/auth/membership-points"
                | "/api/v1/auth/renew-membership"
                | "/api/v1/admin/geetest/test"
                | "/api/v1/admin/geetest/credential"
                | "/api/v1/me/avatar/authorize"
                | "/api/v1/me/membership-points/claim"
                | "/abs/login"
        );
    let request_budget = if verify_request {
        request_budget + geetest::TIMEOUT
    } else {
        request_budget
    };
    let outcome = timeout(request_budget, async {
        if probe {
            return Ok(next.run(request).await);
        }
        if runtime.is_draining() {
            return Err(Problem::Unavailable("draining"));
        }
        let _active = match runtime.0.active.try_acquire() {
            Ok(permit) => permit,
            Err(_) => {
                let _wait = runtime
                    .0
                    .waiting
                    .try_acquire()
                    .map_err(|_| Problem::Unavailable("http_capacity"))?;
                let _waiting = GaugeGuard::new(&runtime.0.metrics.waiting);
                timeout(runtime.config().queue, runtime.0.active.acquire())
                    .await
                    .map_err(|_| Problem::Unavailable("queue_timeout"))?
                    .map_err(|_| Problem::Unavailable("draining"))?
            }
        };
        if runtime.is_draining() {
            return Err(Problem::Unavailable("draining"));
        }
        let _inflight = GaugeGuard::new(&runtime.0.metrics.inflight);
        Ok(next.run(request).await)
    })
    .await;
    let mut response = match outcome {
        Ok(Ok(response)) => response,
        Ok(Err(problem)) => problem.into_response(),
        Err(_) => Problem::Unavailable("request_timeout").into_response(),
    };

    let mut cause = None;
    let mut code = None;
    if let Some(problem) = response.extensions_mut().remove::<Problem>() {
        cause = problem.cause();
        code = Some(problem.code());
        response = problem.response(request_id, runtime.config().retry_after);
    }
    response.headers_mut().insert(
        "x-request-id",
        HeaderValue::from_str(&request_id.to_string()).unwrap(),
    );
    if let Some(internal) = response.headers_mut().get_mut("x-accel-redirect") {
        *internal = format!("{}&rid={request_id}", internal.to_str().unwrap())
            .parse()
            .unwrap();
    } else if !response.headers().contains_key(header::CACHE_CONTROL) {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    if head {
        *response.body_mut() = Body::empty();
    }

    let status = response.status();
    // These paths can return before a client has sent the body. Hyper may
    // abandon that connection. Explicitly prevent HTTP/1 clients from sending
    // their next request on a socket that is closing.
    if http1_body
        && (matches!(
            status,
            StatusCode::UNAUTHORIZED
                | StatusCode::FORBIDDEN
                | StatusCode::PAYLOAD_TOO_LARGE
                | StatusCode::UNSUPPORTED_MEDIA_TYPE
        ) || matches!(
            cause,
            Some("http_capacity" | "queue_timeout" | "request_timeout" | "draining")
        ))
    {
        response
            .headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    let elapsed = started.elapsed();
    let result = match status {
        StatusCode::TOO_MANY_REQUESTS => "rejected",
        StatusCode::NOT_MODIFIED => "success",
        status if status.is_success() => "success",
        status if status.is_client_error() => "client_error",
        _ => "error",
    };
    runtime.0.metrics.request(route, result, elapsed);
    if status == StatusCode::SERVICE_UNAVAILABLE {
        runtime
            .metrics()
            .unavailable(cause.or(code).unwrap_or("unknown"));
    }
    if !probe || code.is_some() {
        tracing::info!(
            event = "request", request_id = %request_id, route, status = status.as_u16(),
            elapsed_ms = elapsed.as_secs_f64() * 1_000.0, error_code = code, cause, abs_client,
        );
    }
    response
}

struct GaugeGuard<'a>(&'a prometheus::IntGauge);

impl<'a> GaugeGuard<'a> {
    fn new(gauge: &'a prometheus::IntGauge) -> Self {
        gauge.inc();
        Self(gauge)
    }
}

impl Drop for GaugeGuard<'_> {
    fn drop(&mut self) {
        self.0.dec();
    }
}

#[derive(Clone, Copy, Debug)]
enum Problem {
    Invalid,
    Unauthorized,
    Forbidden,
    Missing,
    Conflict,
    Reused,
    Revision(i64),
    Gone,
    TooLarge,
    Unsupported,
    InvalidFields,
    Domain(StatusCode, &'static str, &'static str),
    Number(&'static str, &'static str, i64),
    Related(&'static str, &'static str, Option<Uuid>),
    Range(i64),
    Unavailable(&'static str),
    Quota(&'static str, i64, u32),
}

impl From<pg::Error> for Problem {
    fn from(error: pg::Error) -> Self {
        match error {
            pg::Error::Credentials => Self::Unauthorized,
            pg::Error::EmailRestricted => Self::Domain(
                StatusCode::UNPROCESSABLE_ENTITY,
                "EMAIL_RESTRICTED",
                "此邮箱不符合本站的邮箱限制，请换一个邮箱",
            ),
            pg::Error::TelegramRequired => Self::Domain(
                StatusCode::FORBIDDEN,
                "TELEGRAM_BINDING_REQUIRED",
                "请先在网站使用 Telegram 绑定码完成绑定，未绑定的读者账号暂时冻结",
            ),
            pg::Error::TelegramCommunity => Self::Domain(
                StatusCode::FORBIDDEN,
                "TELEGRAM_COMMUNITY_REQUIRED",
                "请回到 Telegram 机器人，加入要求的频道或群组并点击「我已加入，重新检查」，再用原账号登录或继续注册。",
            ),
            pg::Error::TelegramExpired => Self::Domain(
                StatusCode::UNPROCESSABLE_ENTITY,
                "TELEGRAM_PROOF_INVALID",
                "绑定码或链接无效、已使用或已过期，请回到机器人重新获取",
            ),
            pg::Error::TelegramBound => Self::Domain(
                StatusCode::CONFLICT,
                "TELEGRAM_ALREADY_BOUND",
                "账号已绑定或无需绑定 Telegram，请清空绑定码，用用户名和密码登录。如需换绑，请联系管理员",
            ),
            pg::Error::MembershipExpired => Self::Domain(
                StatusCode::FORBIDDEN,
                "MEMBERSHIP_EXPIRED",
                "账号服务期已结束，请在到期后 7 天内续费",
            ),
            pg::Error::Quota(reason, limit, seconds) => Self::Quota(reason, limit, seconds),
            pg::Error::Maintenance => Self::Domain(
                StatusCode::SERVICE_UNAVAILABLE,
                "SITE_MAINTENANCE",
                "站点暂停新注册、播放与下载",
            ),
            pg::Error::Conflict => Self::Conflict,
            pg::Error::Forbidden => Self::Forbidden,
            pg::Error::Reused => Self::Reused,
            pg::Error::Revision(current) => Self::Revision(current),
            pg::Error::Missing => Self::Missing,
            pg::Error::Scan("NO_SCAN_ROOT") => Self::Domain(
                StatusCode::CONFLICT,
                "NO_SCAN_ROOT",
                "该书库尚未绑定可扫描的目录",
            ),
            other => Self::Unavailable(other.category()),
        }
    }
}

impl Problem {
    fn fields(self) -> (StatusCode, &'static str, &'static str) {
        use StatusCode as S;
        match self {
            Self::Domain(status, code, message) => (status, code, message),
            Self::Number(code, _, _) | Self::Related(code, _, _) => {
                (S::CONFLICT, code, "当前状态与请求冲突")
            }
            Self::Quota("devices", ..) => (
                S::TOO_MANY_REQUESTS,
                "QUOTA_EXCEEDED",
                "设备名额已满，请在网页端「我的 → 设备安全」撤销不用的设备后重试",
            ),
            Self::Quota(..) => (S::TOO_MANY_REQUESTS, "QUOTA_EXCEEDED", "当前用量已达上限"),
            Self::Range(_) => (
                S::RANGE_NOT_SATISFIABLE,
                "RANGE_NOT_SATISFIABLE",
                "请求范围超出文件",
            ),
            Self::Invalid => (S::BAD_REQUEST, "INVALID_REQUEST", "请求语法无效"),
            Self::Unauthorized => (
                S::UNAUTHORIZED,
                "UNAUTHENTICATED",
                "凭据缺失、无效、过期或已撤销",
            ),
            Self::Forbidden => (S::FORBIDDEN, "FORBIDDEN", "当前身份或来源缺少所需权限"),
            Self::Missing => (S::NOT_FOUND, "NOT_FOUND", "授权范围内找不到资源"),
            Self::Conflict => (S::CONFLICT, "STATE_CONFLICT", "当前状态与请求冲突"),
            Self::Reused => (
                S::CONFLICT,
                "IDEMPOTENCY_KEY_REUSED",
                "同一幂等键已用于不同请求",
            ),
            Self::Revision(_) => (S::CONFLICT, "REVISION_MISMATCH", "内容已更新，请刷新后重试"),
            Self::Gone => (S::GONE, "MEDIA_GONE", "此版本的媒体字节已不可用"),
            Self::TooLarge => (S::PAYLOAD_TOO_LARGE, "BODY_TOO_LARGE", "请求体超过有效上限"),
            Self::Unsupported => (
                S::UNSUPPORTED_MEDIA_TYPE,
                "UNSUPPORTED_MEDIA_TYPE",
                "请求媒体类型或编码不受支持",
            ),
            Self::InvalidFields => (
                S::UNPROCESSABLE_ENTITY,
                "VALIDATION_FAILED",
                "请求字段校验失败",
            ),
            Self::Unavailable(_) => (
                S::SERVICE_UNAVAILABLE,
                "TEMPORARY_UNAVAILABLE",
                "系统容量或依赖暂不可用",
            ),
        }
    }

    fn code(self) -> &'static str {
        self.fields().1
    }

    fn cause(self) -> Option<&'static str> {
        match self {
            Self::Unavailable(cause) | Self::Quota(cause, _, _) => Some(cause),
            _ => None,
        }
    }

    fn response(self, request_id: Uuid, retry_after: u32) -> Response {
        let (status, code, message) = self.fields();
        let mut body = json!({"code": code, "message": message, "request_id": request_id});
        if let Self::Revision(current) = self {
            body["details"] = json!({"current_revision": current});
        }
        match self {
            Self::Number(_, field, value) => body["details"] = json!({field: value}),
            Self::Related(_, field, value) => body["details"] = json!({field: value}),
            Self::Quota(reason, limit, seconds) => {
                body["details"] =
                    json!({"reason": reason, "limit": limit, "retry_after_seconds": seconds});
            }
            _ => {}
        }
        let retry = match self {
            Self::Unavailable(_) => Some(retry_after),
            Self::Quota(_, _, seconds) => Some(seconds),
            _ => None,
        };
        if let Self::Unavailable(cause) = self {
            body["details"] = json!({"retry_after_seconds": retry_after});
            if matches!(cause, "scan_queue" | "transcode_queue") {
                body["details"]["reason"] = json!(cause);
            }
        }
        let mut response = (status, Json(body)).into_response();
        let headers = response.headers_mut();
        headers.insert("x-error-code", HeaderValue::from_static(code));
        if let Self::Range(length) = self {
            headers.insert(
                header::CONTENT_RANGE,
                format!("bytes */{length}").parse().unwrap(),
            );
            headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        }
        if let Some(seconds) = retry {
            headers.insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        if matches!(self, Self::Unauthorized) {
            headers.insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer realm=\"audiobook\""),
            );
        }
        response
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let mut response = self.fields().0.into_response();
        response.extensions_mut().insert(self);
        response
    }
}

pub fn next_backoff(
    interval: Duration,
    max: Duration,
    failed: bool,
    previous: Duration,
) -> Duration {
    if failed {
        (previous * 2).min(max)
    } else {
        interval
    }
}
