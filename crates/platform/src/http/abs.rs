mod account;
mod bookmarks;
mod catalog;
mod detail;
mod device;
mod history;
mod hls;
mod local;
mod lookup;
mod media;
mod playlists;

use axum::{
    Json, Router,
    extract::{Extension, FromRequest, Request, State},
    http::{HeaderMap, HeaderValue, Method, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::{
    Problem,
    auth::{
        Api, Cookies, audiobookshelf_credential, check_encoding, json_problem, length,
        single_header,
    },
};
use crate::pg::{
    self,
    identity::{self, Credential, Issued, Principal, SignIn, SignInChannel},
    plugins::{self, AUDIOBOOKSHELF},
};

const VERSION: &str = "2.39.0";
const REFRESH_COOKIE: &str = "refresh_token";
const REFRESH_HEADER: header::HeaderName = header::HeaderName::from_static("x-refresh-token");
const RETURN_TOKENS: header::HeaderName = header::HeaderName::from_static("x-return-tokens");

// A media framework may make its own requests. Keep only recognized product
// names in diagnostics, never the raw agent, version, model or credentials.
pub(super) fn client_name(headers: &HeaderMap) -> Option<&'static str> {
    let product = headers
        .get(header::USER_AGENT)?
        .to_str()
        .ok()?
        .split(['/', ' '])
        .next()?;
    [
        "Absorb",
        "AudioBooth",
        "Audiobookshelf",
        "DenPlayer",
        "Lomic",
        "plappa",
        "Tonspur",
        "AppleCoreMedia",
    ]
    .into_iter()
    .find(|name| product.eq_ignore_ascii_case(name))
}

#[test]
fn client_labels_do_not_copy_untrusted_headers() {
    let mut headers = HeaderMap::new();
    assert_eq!(client_name(&headers), None);
    headers.insert(
        header::USER_AGENT,
        HeaderValue::from_static("Plappa/1.0 CFNetwork"),
    );
    assert_eq!(client_name(&headers), Some("plappa"));
    headers.insert(
        header::USER_AGENT,
        HeaderValue::from_static("plappa-private/1.0"),
    );
    assert_eq!(client_name(&headers), None);
}

pub(super) fn routes(api: Api) -> Router<Api> {
    let api = api.for_audiobookshelf();
    let protected = Router::new()
        .route("/api/authorize", post(authorize))
        .route("/api/me", get(me))
        .merge(account::routes())
        .merge(catalog::routes())
        .merge(lookup::routes())
        .merge(local::routes())
        .merge(history::routes())
        .merge(media::routes())
        .merge(bookmarks::routes())
        .merge(playlists::routes())
        .route_layer(middleware::from_fn_with_state(api.clone(), require_access));
    let endpoints = Router::new()
        .route("/healthcheck", get(|| async { "OK" }))
        .route("/status", get(status))
        .route("/ping", get(|| async { Json(json!({"success": true})) }))
        .route("/login", post(login))
        .route("/auth/refresh", post(refresh))
        .route("/logout", post(logout))
        .merge(protected)
        .merge(media::player_routes(api.clone()));
    Router::new()
        .route("/abs", get(connection))
        .route("/abs/", get(connection))
        .nest("/abs", endpoints)
        .method_not_allowed_fallback(|| async { Problem::Missing })
        .layer(middleware::from_fn_with_state(api.clone(), require_enabled))
        .with_state(api)
}

async fn connection(headers: HeaderMap) -> Response {
    // Browser visitors get setup help. Clients probing the base URL get the
    // same JSON as /status. Neither response contains private library data.
    let html = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|t| t.split(';').next().unwrap_or("").trim() == "text/html")
        });
    let mut response = if html {
        let nonce = Uuid::new_v4().simple().to_string();
        let policy = format!(
            "default-src 'none'; style-src 'nonce-{nonce}'; script-src 'nonce-{nonce}'; img-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"
        );
        (
            [(header::CONTENT_SECURITY_POLICY, policy)],
            Html(include_str!("abs/connect.html").replace("{{nonce}}", &nonce)),
        )
            .into_response()
    } else {
        status().await.into_response()
    };
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Accept"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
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
            api.abs_access(&token)?;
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
    #[serde(rename = "deviceId", alias = "device_id")]
    device_id: Option<String>,
    #[serde(rename = "deviceInfo")]
    device_info: Option<device::DeviceInfo>,
}

async fn login(State(api): State<Api>, request: Request) -> Result<Response, Problem> {
    check_encoding(request.headers())?;
    let return_tokens = single_header(request.headers(), RETURN_TOKENS)? == Some("true");
    // Reject a cross-origin browser login that would otherwise set a cookie.
    let allow_cookie = !request.headers().contains_key(header::ORIGIN)
        || api.check_origin(request.headers()).is_ok();
    if !return_tokens && !allow_cookie {
        return Err(Problem::Forbidden);
    }
    let headers = request.headers().clone();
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
    let hint = device::identify(
        &api,
        account.user_id,
        &headers,
        input.device_id.as_deref(),
        input.device_info,
        allow_cookie,
    )?;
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
                    channel: SignInChannel::Audiobookshelf(hint),
                    telegram: None,
                    access: api.access_tokens(),
                    family_ttl: ttl.refresh_ttl,
                },
            ),
        )
        .await?;
    let response = session_response(
        &mut tx,
        issued,
        return_tokens,
        allow_cookie,
        api.cookies(&headers),
    )
    .await?;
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
    if let Some(value) = api.cookies(headers).read(headers, REFRESH_COOKIE)? {
        api.check_origin(headers)?;
        return Ok(Some((audiobookshelf_credential(value)?, false)));
    }
    Ok(None)
}

async fn refresh(State(api): State<Api>, headers: HeaderMap) -> Result<Response, Problem> {
    let (credential, return_tokens) =
        refresh_credential(&api, &headers)?.ok_or(Problem::Unauthorized)?;
    let pg = api.runtime.pg();
    let mut conn = pg.acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    let issued = pg
        .measure(
            "abs_refresh",
            identity::refresh(&mut tx, &credential, api.access_tokens()),
        )
        .await?;
    let allow_cookie = !headers.contains_key(header::ORIGIN) || api.check_origin(&headers).is_ok();
    let response = session_response(
        &mut tx,
        issued,
        return_tokens,
        allow_cookie,
        api.cookies(&headers),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(response)
}

async fn logout(State(api): State<Api>, headers: HeaderMap) -> Result<Response, Problem> {
    let pg = api.runtime.pg();
    let mut conn = pg.acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    plugins::lock_enabled(&mut tx, AUDIOBOOKSHELF).await?;
    let (user, family) = if let Some((credential, _)) = refresh_credential(&api, &headers)? {
        let login = identity::abs_refresh_login(&mut tx, &credential).await?;
        pg::accounts::lock_user(&mut tx, login.0).await?;
        if identity::abs_refresh_login(&mut tx, &credential).await? != login {
            return Err(Problem::Unauthorized);
        }
        (login.0, login.2)
    } else {
        let credential = api.credential(&headers, true, true)?;
        let principal = api.authenticate_credential(&mut tx, &credential).await?;
        let p = api.lock_write(&mut tx, &headers, &principal).await?;
        (p.user_id, p.family_id)
    };
    pg.measure(
        "abs_logout",
        identity::revoke_abs_login(&mut tx, user, family),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    let mut response = Json(json!({"redirect_url": null})).into_response();
    let cookies = api.cookies(&headers);
    cookies.append(&mut response, REFRESH_COOKIE, "", "/abs", 0);
    device::set_cookie(cookies, &mut response, None, 0);
    Ok(response)
}

async fn session_response(
    conn: &mut PgConnection,
    issued: Issued,
    return_tokens: bool,
    allow_cookie: bool,
    cookies: Cookies,
) -> Result<Response, Problem> {
    let mut user = user_payload(conn, issued.auth.user_id).await?;
    user["accessToken"] = json!(issued.access);
    // Older clients only read user.token. It is the same short-lived access
    // token, never a permanent API key or a refresh credential.
    user["token"] = json!(issued.access);
    user["refreshToken"] = json!(return_tokens.then_some(&issued.refresh));
    let mut response = Json(login_payload(user)).into_response();
    if !return_tokens {
        cookies.append(
            &mut response,
            REFRESH_COOKIE,
            &issued.refresh,
            "/abs",
            issued.refresh_max_age,
        );
    }
    // A refresh also lets installations from earlier releases remember
    // their current registration without requiring another password login.
    if allow_cookie {
        device::set_cookie(
            cookies,
            &mut response,
            Some(issued.auth.device.device_id),
            issued.refresh_max_age,
        );
    }
    Ok(response)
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
            "id": "server-settings",
            "version": VERSION,
            "sortingIgnorePrefix": false,
            "sortingPrefixes": [],
            "dateFormat": "MM/dd/yyyy",
            "timeFormat": "HH:mm",
            "language": "en-us",
            "timeZone": "UTC",
            "authLoginCustomMessage": null,
            "authActiveAuthMethods": ["local"]
        },
        "ereaderDevices": [],
        "Source": "audiobook"
    })
}

#[test]
fn ios_authorization_includes_required_server_settings() {
    let library = Uuid::new_v4();
    let login = login_payload(json!({"librariesAccessible":[library]}));
    assert_eq!(login["userDefaultLibraryId"], library.to_string());
    assert_eq!(login["serverSettings"]["id"], "server-settings");
    assert_eq!(login["serverSettings"]["version"], VERSION);
    assert_eq!(login["serverSettings"]["sortingIgnorePrefix"], false);
    assert!(login["ereaderDevices"].is_array());
    assert!(login["serverSettings"].get("tokenSecret").is_none());
}

async fn user_payload(conn: &mut PgConnection, user: Uuid) -> Result<Value, Problem> {
    // Audnext has no registration timestamp on users. The first device is
    // the earliest known sign-in. ABS decoders expect integer milliseconds.
    let (username, created_at, last_seen): (String, i64, i64) = sqlx::query_as(
        "SELECT username,
                COALESCE((SELECT floor(extract(epoch FROM min(created_at))*1000)::bigint
                          FROM devices WHERE user_id=$1),0),
                floor(extract(epoch FROM statement_timestamp())*1000)::bigint
         FROM users WHERE user_id=$1",
    )
    .bind(user)
    .fetch_one(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    let libraries = catalog::libraries_for_user(conn, user).await?;
    let library_ids: Vec<_> = libraries.into_iter().map(|library| library.id).collect();
    // ABS exposes a single user flag. A file request always checks its own
    // library grant again, even if another library enables the control.
    let download = super::media_access::Channel::Audiobookshelf.allows_download(conn).await?
        && sqlx::query_scalar::<_,bool>(
            "SELECT EXISTS(SELECT FROM library_downloaders WHERE user_id=$1 AND library_id=ANY($2))"
        ).bind(user).bind(&library_ids).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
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
        "lastSeen": last_seen,
        "createdAt": created_at,
        "librariesAccessible": library_ids,
        "itemTagsSelected": [],
        "mediaProgress": media::progress_for_user(conn, user).await?,
        "bookmarks": bookmarks::for_user(conn, user, None).await?,
        "seriesHideFromContinueListening": media::hidden_series(conn,user).await?,
        "permissions": {
            "download": download,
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
