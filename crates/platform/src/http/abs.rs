mod catalog;
mod detail;
mod media;

use axum::{
    Json, Router,
    extract::{Extension, FromRequest, Request, State},
    http::{HeaderMap, HeaderValue, Method, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::{
    Problem,
    auth::{
        Api, audiobookshelf_credential, check_encoding, cookie, json_problem, length, single_header,
    },
};
use crate::pg::{
    self,
    identity::{self, Credential, Issued, Principal, SignIn, SignInChannel},
    plugins::{self, AUDIOBOOKSHELF},
};

const VERSION: &str = "2.38.0";
const REFRESH_COOKIE: &str = "refresh_token";
const REFRESH_HEADER: header::HeaderName = header::HeaderName::from_static("x-refresh-token");
const RETURN_TOKENS: header::HeaderName = header::HeaderName::from_static("x-return-tokens");

pub(super) fn routes(api: Api) -> Router<Api> {
    let api = api.for_audiobookshelf();
    let protected = Router::new()
        .route("/api/authorize", post(authorize))
        .route("/api/me", get(me))
        .merge(catalog::routes())
        .merge(media::routes())
        .route_layer(middleware::from_fn_with_state(api.clone(), require_access));
    Router::new()
        .route("/status", get(status))
        .route("/ping", get(|| async { Json(json!({"success": true})) }))
        .route("/login", post(login))
        .route("/auth/refresh", post(refresh))
        .route("/logout", post(logout))
        .merge(protected)
        .method_not_allowed_fallback(|| async { Problem::Missing })
        .layer(middleware::from_fn_with_state(api.clone(), require_enabled))
        .with_state(api)
}

async fn require_enabled(
    State(api): State<Api>,
    request: Request,
    next: Next,
) -> Result<Response, Problem> {
    let pg = api.runtime.pg();
    let mut conn = pg.acquire().await?;
    let enabled = pg
        .measure(
            "plugin_enabled",
            plugins::enabled(&mut conn, AUDIOBOOKSHELF),
        )
        .await?;
    drop(conn);
    if !enabled {
        return Err(Problem::Missing);
    }
    Ok(next.run(request).await)
}

async fn require_access(
    State(api): State<Api>,
    mut request: Request,
    next: Next,
) -> Result<Response, Problem> {
    // The official clients append a token when their image player cannot set
    // a header. Bearer credentials take precedence, as on Audiobookshelf.
    if !request.headers().contains_key(header::AUTHORIZATION)
        && matches!(*request.method(), Method::GET | Method::HEAD)
        && let Some(query) = request.uri().query()
    {
        let mut tokens = url::form_urlencoded::parse(query.as_bytes())
            .filter_map(|(key, value)| (key == "token").then_some(value));
        if let Some(token) = tokens.next() {
            if tokens.next().is_some() {
                return Err(Problem::Unauthorized);
            }
            audiobookshelf_credential(&token)?;
            let mut auth = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| Problem::Unauthorized)?;
            auth.set_sensitive(true);
            request.headers_mut().insert(header::AUTHORIZATION, auth);
        }
    }
    let (conn, principal, _) = api.authenticate(request.headers(), false, true).await?;
    drop(conn);
    request.extensions_mut().insert(principal);
    Ok(next.run(request).await)
}

async fn status() -> Json<Value> {
    Json(json!({
        "app": AUDIOBOOKSHELF,
        "serverVersion": VERSION,
        "isInit": true,
        "language": "en-us",
        "authMethods": ["local"],
        "authFormData": {"authLoginCustomMessage": null}
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    geetest: Option<crate::http::geetest::Proof>,
    username: String,
    password: String,
}

async fn login(State(api): State<Api>, request: Request) -> Result<Response, Problem> {
    check_encoding(request.headers())?;
    let return_tokens = single_header(request.headers(), RETURN_TOKENS)? == Some("true");
    // Reject a cross-origin browser login that would otherwise set a cookie.
    if !return_tokens && request.headers().contains_key(header::ORIGIN) {
        api.check_origin(request.headers())?;
    }
    let Json(input) = Json::<Login>::from_request(request, &())
        .await
        .map_err(json_problem)?;
    if !length(&input.username, 128) || !length(&input.password, 1024) {
        return Err(Problem::InvalidFields);
    }
    api.guard(
        crate::http::geetest::Scene::Login,
        "login",
        &input.username,
        input.geetest,
    )
    .await?;
    let account = api.verify(&input.username, input.password).await?;
    let pg = api.runtime.pg();
    let ttl = api.runtime.config();
    let mut conn = pg.acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    let issued = pg
        .measure(
            "abs_login",
            identity::login(
                &mut tx,
                SignIn {
                    account: &account,
                    device_id: None,
                    device_name: "Audiobookshelf",
                    channel: SignInChannel::Audiobookshelf,
                    access_ttl: ttl.access_ttl,
                    family_ttl: ttl.refresh_ttl,
                },
            ),
        )
        .await?;
    let response = session_response(&mut tx, issued, return_tokens).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(response)
}

fn refresh_credential(
    api: &Api,
    headers: &HeaderMap,
) -> Result<Option<(Credential, bool)>, Problem> {
    if let Some(value) = single_header(headers, REFRESH_HEADER)? {
        return Ok(Some((audiobookshelf_credential(value)?, true)));
    }
    if let Some(value) = cookie(headers, REFRESH_COOKIE)? {
        api.check_origin(headers)?;
        return Ok(Some((audiobookshelf_credential(value)?, false)));
    }
    Ok(None)
}

async fn refresh(State(api): State<Api>, headers: HeaderMap) -> Result<Response, Problem> {
    let (credential, return_tokens) =
        refresh_credential(&api, &headers)?.ok_or(Problem::Unauthorized)?;
    let pg = api.runtime.pg();
    let ttl = api.runtime.config().access_ttl;
    let mut conn = pg.acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    let issued = pg
        .measure("abs_refresh", identity::refresh(&mut tx, &credential, ttl))
        .await?;
    let response = session_response(&mut tx, issued, return_tokens).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(response)
}

async fn logout(State(api): State<Api>, headers: HeaderMap) -> Result<Response, Problem> {
    let pg = api.runtime.pg();
    let (mut conn, user, device) =
        if let Some((credential, _)) = refresh_credential(&api, &headers)? {
            let mut conn = pg.acquire().await?;
            let (user, device) = pg
                .measure(
                    "abs_logout_session",
                    identity::abs_refresh_device(&mut conn, &credential),
                )
                .await?;
            (conn, user, device)
        } else {
            let (conn, principal, _) = api.authenticate(&headers, true, true).await?;
            (conn, principal.user_id, principal.device_id)
        };
    pg.measure("abs_logout", identity::revoke(&mut conn, user, device))
        .await?;
    let mut response = Json(json!({"redirect_url": null})).into_response();
    set_refresh_cookie(&mut response, "", 0);
    Ok(response)
}

async fn session_response(
    conn: &mut PgConnection,
    issued: Issued,
    return_tokens: bool,
) -> Result<Response, Problem> {
    let mut user = user_payload(conn, issued.auth.user_id).await?;
    user["accessToken"] = json!(issued.access);
    user["refreshToken"] = json!(return_tokens.then_some(&issued.refresh));
    let mut response = Json(login_payload(user)).into_response();
    if !return_tokens {
        set_refresh_cookie(&mut response, &issued.refresh, issued.refresh_max_age);
    }
    Ok(response)
}

fn set_refresh_cookie(response: &mut Response, value: &str, max_age: i64) {
    let mut cookie = HeaderValue::from_str(&format!(
        "{REFRESH_COOKIE}={value}; Path=/abs; Max-Age={max_age}; Secure; HttpOnly; SameSite=Strict"
    ))
    .expect("generated refresh cookie");
    cookie.set_sensitive(true);
    response.headers_mut().append(header::SET_COOKIE, cookie);
}

async fn authorize(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
) -> Result<Json<Value>, Problem> {
    let mut conn = api.runtime.pg().acquire().await?;
    Ok(Json(login_payload(
        user_payload(&mut conn, principal.user_id).await?,
    )))
}

async fn me(
    State(api): State<Api>,
    Extension(principal): Extension<Principal>,
) -> Result<Json<Value>, Problem> {
    let mut conn = api.runtime.pg().acquire().await?;
    Ok(Json(user_payload(&mut conn, principal.user_id).await?))
}

fn login_payload(user: Value) -> Value {
    let library = user["librariesAccessible"].get(0);
    json!({
        "userDefaultLibraryId": library,
        "user": user,
        "serverSettings": {
            "version": VERSION,
            "language": "en-us",
            "timeZone": "UTC",
            "authActiveAuthMethods": ["local"]
        },
        "ereaderDevices": [],
        "Source": "audiobook"
    })
}

async fn user_payload(conn: &mut PgConnection, user: Uuid) -> Result<Value, Problem> {
    let username: String = sqlx::query_scalar("SELECT username FROM users WHERE user_id=$1")
        .bind(user)
        .fetch_one(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    let libraries = catalog::libraries_for_user(conn, user).await?;
    let library_ids: Vec<_> = libraries.into_iter().map(|library| library.id).collect();
    Ok(json!({
        "id": user,
        "username": username,
        "type": "user",
        "email": null,
        "token": null,
        "isOldToken": false,
        "isActive": true,
        "isLocked": false,
        "hasOpenIDLink": false,
        "lastSeen": null,
        "createdAt": null,
        "librariesAccessible": library_ids,
        "itemTagsSelected": [],
        "mediaProgress": media::progress_for_user(conn, user).await?,
        "bookmarks": [],
        "seriesHideFromContinueListening": [],
        "permissions": {
            "download": false,
            "update": false,
            "delete": false,
            "upload": false,
            "createEreader": false,
            "accessAllLibraries": false,
            "accessAllTags": true,
            "accessExplicitContent": true,
            "selectedTagsNotAccessible": false
        }
    }))
}
