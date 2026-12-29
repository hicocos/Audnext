use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequest, Request, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Deserializer};
use serde_json::json;
use sqlx::{Postgres, pool::PoolConnection};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::{Problem, Runtime, abs, accounts, books, catalog, listening, playback};
use crate::pg::identity::{self, Credential, CredentialKind, Issued, Principal, Transport};
use crate::pg::{self, plugins};

const ACCESS_COOKIE: &str = "__Secure-audiobook-access";
const REFRESH_COOKIE: &str = "__Secure-audiobook-refresh";
const ACCESS_PATH: &str = "/api/v1";
const REFRESH_PATH: &str = "/api/v1/auth/refresh";

#[derive(Clone)]
pub(super) struct Api {
    pub runtime: Runtime,
    origin: Arc<str>,
    pub(super) web_setup: bool,
    dynamic_origin: bool,
    pub(super) invite_key: Arc<ring::hmac::Key>,
    abs_key: Option<Arc<ring::hmac::Key>>,
    pub(super) geetest: Arc<super::geetest::Service>,
    pub(super) reporting_zones: Arc<pg::operations::ReportingZones>,
    passwords: Arc<Semaphore>,
    dummy_hash: Arc<str>,
    audiobookshelf: bool,
}

pub(super) fn routes(runtime: Runtime, origin: String) -> anyhow::Result<Router> {
    let config = runtime.config();
    let invite_secret = crate::config::secret_key("AB_INVITE_KEY_FILE")?;
    let geetest = super::geetest::Service::new(invite_secret.as_ref())?;
    let persistent_keys = invite_secret.is_some();
    let invite_key = match invite_secret {
        Some(bytes) => ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &bytes),
        None => {
            tracing::warn!(
                "AB_INVITE_KEY_FILE unset. Issued codes still work after restart but cannot be copied again."
            );
            ring::hmac::Key::generate(ring::hmac::HMAC_SHA256, &ring::rand::SystemRandom::new())
                .map_err(|_| anyhow::anyhow!("could not generate invitation signing key"))?
        }
    };
    let api = Api {
        geetest,
        reporting_zones: Arc::default(),
        // Without a persistent key, keep issuing the pre-existing opaque
        // credentials so that restarting the API does not log out readers.
        abs_key: persistent_keys.then(|| Arc::new(identity::abs_token::signing_key(&invite_key))),
        invite_key: Arc::new(invite_key),
        dynamic_origin: crate::config::http_listener()? && origin.starts_with("http://"),
        origin: origin.into(),
        web_setup: crate::config::number("AB_WEB_SETUP", 0, 0, 1)? == 1,
        passwords: Arc::new(Semaphore::new(config.password_jobs)),
        dummy_hash: identity::hash_password(b"unused dummy account")?.into(),
        audiobookshelf: false,
        runtime: runtime.clone(),
    };
    Ok(Router::new()
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/refresh", post(refresh))
        .route("/api/v1/auth/logout", post(logout))
        .route(
            "/api/v1/devices",
            get(catalog::devices).delete(catalog::clear_devices),
        )
        .route(
            "/api/v1/devices/{device_id}",
            axum::routing::delete(catalog::remove_device),
        )
        .route("/api/v1/devices/{device_id}/revoke", post(catalog::revoke))
        .route("/api/v1/libraries", get(catalog::libraries))
        .route("/api/v1/libraries/{library_id}", get(catalog::library))
        .route("/api/v1/ops/maintenance", get(maintenance))
        .route("/metrics", get(metrics))
        .merge(accounts::routes())
        .merge(super::releases::routes())
        .merge(super::geetest::routes())
        .merge(books::routes(crate::scan::max_queue()?))
        .merge(playback::routes())
        .merge(listening::routes())
        .merge(super::plugin_packages::routes())
        .merge(super::telegram::routes())
        .method_not_allowed_fallback(|| async { Problem::Invalid })
        .merge(abs::routes(api.clone()))
        .layer(axum::Extension(super::input::BodyBudget(config.body_limit)))
        .layer(DefaultBodyLimit::max(config.body_limit))
        .with_state(api))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    telegram: Option<super::telegram::Proof>,
    geetest: Option<crate::http::geetest::Proof>,
    username: String,
    password: String,
    transport: Transport,
    device_name: String,
    #[serde(default, deserialize_with = "present_string")]
    device_id: Option<String>,
}

fn present_string<'de, D: Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    String::deserialize(de).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Refresh {
    refresh_token: String,
}

async fn login(State(api): State<Api>, request: Request) -> Result<Response, Problem> {
    check_encoding(request.headers())?;
    let origin_matches = api.check_origin(request.headers());
    let cookies = api.cookies(request.headers());
    let Json(input) = Json::<Login>::from_request(request, &())
        .await
        .map_err(json_problem)?;
    if input.transport == Transport::Web {
        origin_matches?;
    }
    if !length(&input.username, 128)
        || !length(&input.password, 1024)
        || !length(&input.device_name, 128)
    {
        return Err(Problem::InvalidFields);
    }
    let device_id = input
        .device_id
        .as_deref()
        .map(uuid)
        .transpose()
        .map_err(|_| Problem::InvalidFields)?;
    let account = api
        .guarded_password("login", &input.username, input.password, input.geetest)
        .await?;
    if account.is_operator && input.telegram.is_some() {
        return Err(pg::Error::TelegramBound.into());
    }
    let telegram =
        super::telegram::verify_for(&api.runtime, input.telegram, Some(account.user_id)).await?;
    issue_session(
        &api,
        &account,
        device_id,
        &input.device_name,
        input.transport,
        telegram,
        cookies,
    )
    .await
}

pub(super) async fn issue_session(
    api: &Api,
    account: &identity::Account,
    device_id: Option<Uuid>,
    device_name: &str,
    transport: Transport,
    telegram: Option<pg::telegram::Proof>,
    cookies: Cookies,
) -> Result<Response, Problem> {
    let pg = api.runtime.pg();
    let ttl = api.runtime.config();
    let mut conn = pg.acquire().await?;
    let issued = pg
        .measure(
            "login",
            identity::login(
                &mut conn,
                identity::SignIn {
                    account,
                    device_id,
                    device_name,
                    channel: identity::SignInChannel::Native(transport),
                    telegram,
                    access: api.access_tokens(),
                    family_ttl: ttl.refresh_ttl,
                },
            ),
        )
        .await?;
    Ok(auth_response(issued, ttl.access_ttl, cookies))
}

async fn refresh(State(api): State<Api>, request: Request) -> Result<Response, Problem> {
    let (parts, body) = request.into_parts();
    let headers = &parts.headers;
    check_encoding(headers)?;
    let cookies = api.cookies(headers);
    let cookie = cookies.read(headers, REFRESH_COOKIE)?;
    let origin_matches = api.check_origin(headers);
    let bytes = super::input::bytes(body, api.runtime.config().body_limit).await?;
    if headers.contains_key(header::AUTHORIZATION) || (cookie.is_some() && !bytes.is_empty()) {
        return Err(Problem::Invalid);
    }
    let (transport, value) = match cookie {
        Some(value) => {
            origin_matches?;
            (Transport::Web, value.to_owned())
        }
        None if bytes.is_empty() => return Err(Problem::Unauthorized),
        None => {
            let Json(input) =
                Json::<Refresh>::from_request(Request::from_parts(parts, bytes.into()), &())
                    .await
                    .map_err(json_problem)?;
            if !length(&input.refresh_token, 1024) {
                return Err(Problem::InvalidFields);
            }
            (Transport::Bearer, input.refresh_token)
        }
    };
    let credential = session_credential(transport, &value)?;
    let pg = api.runtime.pg();
    let ttl = api.runtime.config().access_ttl;
    let mut conn = pg.acquire().await?;
    let issued = pg
        .measure(
            "refresh",
            identity::refresh(&mut conn, &credential, api.access_tokens()),
        )
        .await?;
    Ok(auth_response(issued, ttl, cookies))
}

async fn logout(State(api): State<Api>, headers: HeaderMap) -> Result<Response, Problem> {
    let (mut conn, principal, transport) = api.authenticate(&headers, true, false).await?;
    api.runtime
        .pg()
        .measure("logout", identity::logout(&mut conn, &principal))
        .await?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    if transport == Transport::Web {
        set_cookies(&mut response, api.cookies(&headers), "", 0, "", 0);
    }
    Ok(response)
}

async fn maintenance(
    State(api): State<Api>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, Problem> {
    let (conn, principal, _) = api.authenticate(&headers, false, false).await?;
    drop(conn);
    if !principal.is_operator {
        return Err(Problem::Forbidden);
    }
    let ready = api.runtime.pg().ready().await.is_ok();
    let (worker_claiming, site_maintenance) = if ready {
        let mut conn = api.runtime.pg().acquire().await?;
        let maintenance: bool = sqlx::query_scalar("SELECT maintenance FROM site_rules")
            .fetch_one(&mut *conn)
            .await
            .map_err(pg::Error::from)?;
        (pg::jobs::worker_claiming(&mut conn).await?, maintenance)
    } else {
        (false, false)
    };
    let state = if api.runtime.is_draining() {
        "draining"
    } else if ready && !site_maintenance {
        "serving"
    } else {
        "maintenance"
    };
    Ok(Json(json!({
        "state": state,
        "migration_ready": ready,
        "worker_claiming": worker_claiming,
        "request_body_limit_bytes": api.runtime.config().body_limit,
    })))
}

async fn metrics(State(api): State<Api>, headers: HeaderMap) -> Result<Response, Problem> {
    let credential = api.credential(&headers, false, true)?;
    let mut conn = api.runtime.pg().acquire().await?;
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM metrics_credentials WHERE token_hash=$1 AND expires_at>statement_timestamp())",
    ).bind(credential.hash.as_slice()).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
    if !allowed {
        return Err(Problem::Unauthorized);
    }
    drop(conn);
    api.runtime.pg().report_pool();
    let text = api
        .runtime
        .0
        .metrics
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

impl Api {
    pub(super) fn is_audiobookshelf(&self) -> bool {
        self.audiobookshelf
    }

    pub(super) fn access_tokens(&self) -> identity::Access<'_> {
        identity::Access {
            ttl: self.runtime.config().access_ttl,
            abs_key: self.abs_key.as_deref().filter(|_| self.audiobookshelf),
        }
    }

    pub(super) fn abs_access(&self, value: &str) -> Result<Credential, Problem> {
        if value.starts_with(identity::ABS_TOKEN_PREFIX) {
            // Access tokens issued before the JWT transition.
            return audiobookshelf_credential(value);
        }
        let key = self.abs_key.as_deref().ok_or(Problem::Unauthorized)?;
        if !identity::abs_token::signed_by(key, value) {
            return Err(Problem::Unauthorized);
        }
        Ok(Credential {
            kind: CredentialKind::Audiobookshelf,
            hash: identity::digest(value),
        })
    }

    pub(super) fn for_audiobookshelf(mut self) -> Self {
        self.audiobookshelf = true;
        self
    }

    // A login must not reveal operator names. When a challenge is required,
    // a wrong operator password, a reader and an unknown name all get the
    // same challenge. Only a verified, active operator can skip it.
    pub(super) async fn guarded_password(
        &self,
        lane: &str,
        username: &str,
        password: String,
        proof: Option<super::geetest::Proof>,
    ) -> Result<identity::Account, Problem> {
        match self
            .guard(super::geetest::Scene::Login, lane, username, proof)
            .await
        {
            Err(challenge @ Problem::Domain(_, "GEETEST_REQUIRED", _)) => {
                match self.verify_account(username, password, true).await {
                    Err(Problem::Unauthorized) => Err(challenge),
                    result => result,
                }
            }
            result => {
                result?;
                self.verify(username, password).await
            }
        }
    }

    pub(super) async fn verify(
        &self,
        username: &str,
        password: String,
    ) -> Result<identity::Account, Problem> {
        self.verify_account(username, password, false).await
    }

    async fn verify_account(
        &self,
        username: &str,
        password: String,
        operator_only: bool,
    ) -> Result<identity::Account, Problem> {
        let permit = self
            .passwords
            .clone()
            .try_acquire_owned()
            .map_err(|_| Problem::Unavailable("password_capacity"))?;
        let pg = self.runtime.pg();
        let account = {
            let mut conn = pg.acquire().await?;
            pg.measure("account", identity::account(&mut conn, username))
                .await?
        };
        let account = account.filter(|a| !operator_only || a.is_operator);
        let hash: Arc<str> = account.as_ref().map_or_else(
            || self.dummy_hash.clone(),
            |account| account.password_hash.as_str().into(),
        );
        let verified = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            identity::verify_password(&hash, &password)
        })
        .await
        .map_err(|_| Problem::Unavailable("password_job"))?;
        account
            .filter(|account| account.active && verified)
            .ok_or(Problem::Unauthorized)
    }

    pub(super) async fn hash(&self, password: String) -> Result<String, Problem> {
        let permit = self
            .passwords
            .clone()
            .try_acquire_owned()
            .map_err(|_| Problem::Unavailable("password_capacity"))?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            identity::hash_password(password.as_bytes())
        })
        .await
        .map_err(|_| Problem::Unavailable("password_job"))?
        .map_err(|_| Problem::Unavailable("entropy"))
    }

    pub(super) fn cookies(&self, headers: &HeaderMap) -> Cookies {
        if self.dynamic_origin
            && headers
                .get("x-forwarded-proto")
                .is_none_or(|v| v != "https")
        {
            Cookies::Plain
        } else {
            Cookies::Secure
        }
    }

    pub(super) fn check_origin(&self, headers: &HeaderMap) -> Result<(), Problem> {
        let origin = single_header(headers, header::ORIGIN)?.ok_or(Problem::Forbidden)?;
        if self.dynamic_origin {
            let host = single_header(headers, header::HOST)?.ok_or(Problem::Forbidden)?;
            return self.cookies(headers).check_origin(origin, host);
        }
        if origin == &*self.origin {
            Ok(())
        } else {
            Err(Problem::Forbidden)
        }
    }

    pub(super) async fn authenticate(
        &self,
        headers: &HeaderMap,
        write: bool,
        bearer_only: bool,
    ) -> Result<(PoolConnection<Postgres>, Principal, Transport), Problem> {
        let credential = self.credential(headers, write, bearer_only)?;
        let mut conn = self.runtime.pg().acquire().await?;
        let principal = self.authenticate_credential(&mut conn, &credential).await?;
        Ok((conn, principal, credential.kind.transport()))
    }

    pub(super) fn credential(
        &self,
        headers: &HeaderMap,
        write: bool,
        bearer_only: bool,
    ) -> Result<Credential, Problem> {
        let (transport, value) = if let Some(auth) = single_header(headers, header::AUTHORIZATION)?
        {
            let (scheme, value) = auth.split_once(' ').ok_or(Problem::Unauthorized)?;
            if !scheme.eq_ignore_ascii_case("Bearer") {
                return Err(Problem::Unauthorized);
            }
            (Transport::Bearer, value)
        } else if !bearer_only && !self.audiobookshelf {
            let access = self
                .cookies(headers)
                .read(headers, ACCESS_COOKIE)?
                .ok_or(Problem::Unauthorized)?;
            if write {
                self.check_origin(headers)?;
            }
            (Transport::Web, access)
        } else {
            return Err(Problem::Unauthorized);
        };
        if self.audiobookshelf {
            self.abs_access(value)
        } else {
            session_credential(transport, value)
        }
    }

    pub(super) async fn lock_write(
        &self,
        conn: &mut sqlx::PgConnection,
        headers: &HeaderMap,
        principal: &Principal,
    ) -> Result<Principal, Problem> {
        let credential = self.credential(headers, true, false)?;
        if self.audiobookshelf {
            plugins::lock_enabled(conn, plugins::AUDIOBOOKSHELF).await?;
        }
        pg::accounts::lock_user(conn, principal.user_id).await?;
        let current = self.authenticate_credential(conn, &credential).await?;
        if current.user_id != principal.user_id
            || current.device_id != principal.device_id
            || current.family_id != principal.family_id
        {
            return Err(Problem::Unauthorized);
        }
        Ok(current)
    }

    pub(super) async fn authenticate_credential(
        &self,
        conn: &mut sqlx::PgConnection,
        credential: &Credential,
    ) -> Result<Principal, Problem> {
        Ok(self
            .runtime
            .pg()
            .measure("authenticate", identity::authenticate(conn, credential))
            .await?)
    }
}

// Keep the two cookie namespaces separate. An HTTP deployment must never
// shadow the __Secure- cookies used after moving behind an HTTPS proxy.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Cookies {
    Plain,
    Secure,
}

impl Cookies {
    fn check_origin(self, origin: &str, host: &str) -> Result<(), Problem> {
        let prefix = if self == Self::Secure {
            "https://"
        } else {
            "http://"
        };
        if !host.is_empty() && origin.strip_prefix(prefix) == Some(host) {
            Ok(())
        } else {
            Err(Problem::Forbidden)
        }
    }

    fn name(self, secure_name: &str) -> &str {
        match self {
            Self::Secure => secure_name,
            Self::Plain => secure_name.strip_prefix("__Secure-").unwrap_or(secure_name),
        }
    }

    pub(super) fn read<'a>(
        self,
        headers: &'a HeaderMap,
        name: &str,
    ) -> Result<Option<&'a str>, Problem> {
        cookie(headers, self.name(name))
    }

    pub(super) fn append(
        self,
        response: &mut Response,
        name: &str,
        value: &str,
        path: &str,
        age: i64,
    ) {
        let secure = if self == Self::Secure { "; Secure" } else { "" };
        let mut value = HeaderValue::from_str(&format!(
            "{}={value}; Path={path}; Max-Age={age}{secure}; HttpOnly; SameSite=Strict",
            self.name(name)
        ))
        .expect("generated cookie");
        value.set_sensitive(true);
        response.headers_mut().append(header::SET_COOKIE, value);
    }
}

fn auth_response(issued: Issued, access_ttl: u32, cookies: Cookies) -> Response {
    let web = issued.auth.transport == Transport::Web;
    let mut response = Json(issued.auth).into_response();
    if web {
        set_cookies(
            &mut response,
            cookies,
            &issued.access,
            i64::from(access_ttl).min(issued.refresh_max_age),
            &issued.refresh,
            issued.refresh_max_age,
        );
    }
    response
}

fn set_cookies(
    response: &mut Response,
    cookies: Cookies,
    access: &str,
    access_age: i64,
    refresh: &str,
    refresh_age: i64,
) {
    for (name, value, path, age) in [
        (ACCESS_COOKIE, access, ACCESS_PATH, access_age),
        (REFRESH_COOKIE, refresh, REFRESH_PATH, refresh_age),
    ] {
        cookies.append(response, name, value, path, age);
    }
}

pub(super) fn single_header(
    headers: &HeaderMap,
    name: header::HeaderName,
) -> Result<Option<&str>, Problem> {
    let mut values = headers.get_all(name).into_iter();
    let first = values
        .next()
        .map(|value| value.to_str().map_err(|_| Problem::Unauthorized))
        .transpose()?;
    if values.next().is_some() {
        return Err(Problem::Unauthorized);
    }
    Ok(first)
}

pub(super) fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, Problem> {
    let mut found = None;
    for field in headers.get_all(header::COOKIE) {
        for pair in field
            .to_str()
            .map_err(|_| Problem::Unauthorized)?
            .split(';')
        {
            if let Some((key, value)) = pair.trim().split_once('=')
                && key == name
                && found.replace(value).is_some()
            {
                return Err(Problem::Unauthorized);
            }
        }
    }
    Ok(found)
}

pub(super) fn check_encoding(headers: &HeaderMap) -> Result<(), Problem> {
    match single_header(headers, header::CONTENT_ENCODING) {
        Ok(None | Some("identity")) => Ok(()),
        _ => Err(Problem::Unsupported),
    }
}

pub(super) fn credential_digest(value: &str) -> Result<[u8; 32], Problem> {
    check_credential_token(value)?;
    Ok(identity::digest(value))
}

fn session_credential(transport: Transport, value: &str) -> Result<Credential, Problem> {
    check_credential_token(value)?;
    Ok(Credential {
        kind: CredentialKind::Standard(transport),
        hash: identity::digest(value),
    })
}

pub(super) fn audiobookshelf_credential(value: &str) -> Result<Credential, Problem> {
    let token = value
        .strip_prefix(identity::ABS_TOKEN_PREFIX)
        .ok_or(Problem::Unauthorized)?;
    check_credential_token(token)?;
    Ok(Credential {
        kind: CredentialKind::Audiobookshelf,
        hash: identity::digest(value),
    })
}

fn check_credential_token(value: &str) -> Result<(), Problem> {
    if value.len() != 43
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(Problem::Unauthorized);
    }
    Ok(())
}

pub(super) fn length(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.chars().count() <= limit && !value.contains('\0')
}

pub(super) fn uuid(value: &str) -> Result<Uuid, Problem> {
    let id = Uuid::parse_str(value).map_err(|_| Problem::Invalid)?;
    if id.hyphenated().encode_lower(&mut Uuid::encode_buffer()) != value {
        return Err(Problem::Invalid);
    }
    Ok(id)
}

pub(super) fn json_problem(rejection: JsonRejection) -> Problem {
    match rejection.status() {
        StatusCode::UNSUPPORTED_MEDIA_TYPE => Problem::Unsupported,
        StatusCode::PAYLOAD_TOO_LARGE => Problem::TooLarge,
        StatusCode::UNPROCESSABLE_ENTITY => Problem::InvalidFields,
        _ => Problem::Invalid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_http_and_forwarded_https_keep_their_own_origin_and_cookie_policy() {
        for (cookies, scheme, name) in [
            (Cookies::Secure, "https", "__Secure-audiobook-access"),
            (Cookies::Plain, "http", "audiobook-access"),
        ] {
            let origin = format!("{scheme}://reader.test:8080");
            cookies.check_origin(&origin, "reader.test:8080").unwrap();
            assert!(cookies.check_origin(&origin, "reader.test").is_err());
            assert!(cookies.check_origin(&origin, "reader.test:8081").is_err());
            assert!(cookies.check_origin("null", "reader.test:8080").is_err());
            assert!(
                cookies
                    .check_origin("http://other.test:8080", "reader.test:8080")
                    .is_err()
            );
            let mut response = Response::new(axum::body::Body::empty());
            set_cookies(&mut response, cookies, "test", 30, "renew", 60);
            let values: Vec<_> = response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .map(|value| value.to_str().unwrap())
                .collect();
            assert_eq!(values.len(), 2);
            assert!(values[0].starts_with(&format!("{name}=test; Path=/api/v1;")));
            for value in values {
                assert_eq!(value.contains("; Secure;"), cookies == Cookies::Secure);
                assert!(value.ends_with("; HttpOnly; SameSite=Strict"));
            }
        }
        assert!(
            Cookies::Plain
                .check_origin("https://reader.test", "reader.test")
                .is_err()
        );
        assert!(
            Cookies::Secure
                .check_origin("http://reader.test", "reader.test")
                .is_err()
        );
    }

    #[test]
    fn ambiguous_cookie_and_malformed_uuid_are_rejected() {
        let mut headers = HeaderMap::new();
        headers.append(
            header::COOKIE,
            HeaderValue::from_static("__Secure-audiobook-access=first"),
        );
        assert_eq!(cookie(&headers, ACCESS_COOKIE).unwrap(), Some("first"));
        headers.append(
            header::COOKIE,
            HeaderValue::from_static("__Secure-audiobook-access=second"),
        );
        assert!(matches!(
            cookie(&headers, ACCESS_COOKIE),
            Err(Problem::Unauthorized)
        ));
        assert!(uuid("10000000-0000-4000-8000-00000000000a").is_ok());
        assert!(uuid("10000000-0000-4000-8000-00000000000A").is_err());
    }
}
