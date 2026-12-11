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
use crate::pg::identity::{
    self, Credential, CredentialKind, Issued, Principal, Transport, WebPasswordOnly,
};
use crate::pg::{self, mfa, plugins};

const ACCESS_COOKIE: &str = "__Secure-audiobook-access";
const REFRESH_COOKIE: &str = "__Secure-audiobook-refresh";
const ACCESS_PATH: &str = "/api/v1";
const REFRESH_PATH: &str = "/api/v1/auth/refresh";

#[derive(Clone)]
pub(super) struct Api {
    pub runtime: Runtime,
    origin: Arc<str>,
    passwords: Arc<Semaphore>,
    dummy_hash: Arc<str>,
    pub(super) mfa: Option<Arc<mfa::Key>>,
    web_password_only: Option<WebPasswordOnly>,
    audiobookshelf: bool,
}

pub(super) fn routes(runtime: Runtime, origin: String) -> anyhow::Result<Router> {
    let config = runtime.config();
    let api = Api {
        origin: origin.into(),
        passwords: Arc::new(Semaphore::new(config.password_jobs)),
        dummy_hash: identity::hash_password(b"unused dummy account")?.into(),
        mfa: std::env::var_os("AB_MFA_KEY_FILE")
            .map(|file| mfa::Key::from_file(std::path::Path::new(&file)))
            .transpose()?
            .map(Arc::new),
        web_password_only: web_password_only_from_env()?,
        audiobookshelf: false,
        runtime: runtime.clone(),
    };
    Ok(Router::new()
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/refresh", post(refresh))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/devices", get(catalog::devices))
        .route("/api/v1/devices/{device_id}/revoke", post(catalog::revoke))
        .route("/api/v1/libraries", get(catalog::libraries))
        .route("/api/v1/libraries/{library_id}", get(catalog::library))
        .route("/api/v1/ops/maintenance", get(maintenance))
        .route("/metrics", get(metrics))
        .merge(accounts::routes())
        .merge(books::routes(crate::scan::max_queue()?))
        .merge(playback::routes())
        .merge(listening::routes())
        .merge(super::plugin_packages::routes())
        .method_not_allowed_fallback(|| async { Problem::Invalid })
        .nest("/abs", abs::routes(api.clone()))
        .layer(axum::Extension(books::BodyBudget(config.body_limit)))
        .layer(DefaultBodyLimit::max(config.body_limit))
        .with_state(api))
}

fn web_password_only_from_env() -> anyhow::Result<Option<WebPasswordOnly>> {
    const NAME: &str = "AB_WEB_PASSWORD_ONLY_OPERATOR";
    let value = match std::env::var(NAME) {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(None),
        Err(error) => return Err(anyhow::anyhow!("{NAME}: {error}")),
    };
    let policy = value
        .split_once(':')
        .and_then(|(operator, activation)| {
            Some(WebPasswordOnly {
                operator: uuid(operator).ok()?,
                activation: uuid(activation).ok()?,
            })
        })
        .filter(|policy| !policy.operator.is_nil() && !policy.activation.is_nil())
        .ok_or_else(|| anyhow::anyhow!("{NAME} must contain operator UUID:activation UUID"))?;
    Ok(Some(policy))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    username: String,
    password: String,
    transport: Transport,
    device_name: String,
    #[serde(default, deserialize_with = "present_string")]
    device_id: Option<String>,
    second_factor: Option<String>,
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
    if input
        .second_factor
        .as_ref()
        .is_some_and(|code| code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err(Problem::InvalidFields);
    }
    api.budget("login", &input.username).await?;
    let account = api.verify(&input.username, input.password).await?;
    let pg = api.runtime.pg();
    let ttl = api.runtime.config();
    let mut conn = pg.acquire().await?;
    let issued = pg
        .measure(
            "login",
            identity::login(
                &mut conn,
                identity::SignIn {
                    account: &account,
                    device_id,
                    device_name: &input.device_name,
                    channel: identity::SignInChannel::Native(input.transport),
                    access_ttl: ttl.access_ttl,
                    family_ttl: ttl.refresh_ttl,
                    second_factor: input.second_factor.as_deref(),
                    mfa: api.mfa.as_deref(),
                    web_password_only: api.web_password_only,
                },
            ),
        )
        .await?;
    Ok(auth_response(issued, ttl.access_ttl))
}

async fn refresh(State(api): State<Api>, request: Request) -> Result<Response, Problem> {
    let (parts, body) = request.into_parts();
    let headers = &parts.headers;
    check_encoding(headers)?;
    let cookie = cookie(headers, REFRESH_COOKIE)?;
    let origin_matches = api.check_origin(headers);
    let bytes = axum::body::to_bytes(body, api.runtime.config().body_limit)
        .await
        .map_err(|error| {
            if std::error::Error::source(&error)
                .is_some_and(|source| source.is::<http_body_util::LengthLimitError>())
            {
                Problem::TooLarge
            } else {
                Problem::Invalid
            }
        })?;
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
    let credential = api.session_credential(transport, &value)?;
    let pg = api.runtime.pg();
    let ttl = api.runtime.config().access_ttl;
    let mut conn = pg.acquire().await?;
    let issued = pg
        .measure("refresh", identity::refresh(&mut conn, &credential, ttl))
        .await?;
    Ok(auth_response(issued, ttl))
}

async fn logout(State(api): State<Api>, headers: HeaderMap) -> Result<Response, Problem> {
    let (mut conn, principal, transport) = api.authenticate(&headers, true, false).await?;
    api.runtime
        .pg()
        .measure("logout", identity::logout(&mut conn, &principal))
        .await?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    if transport == Transport::Web {
        set_cookies(&mut response, "", 0, "", 0);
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
    pub(super) fn for_audiobookshelf(mut self) -> Self {
        self.audiobookshelf = true;
        self
    }

    pub(super) async fn budget(&self, lane: &str, identity: &str) -> Result<(), Problem> {
        let mut conn = self.runtime.pg().acquire().await?;
        Ok(pg::accounts::auth_budget(&mut conn, lane, identity).await?)
    }

    pub(super) async fn verify(
        &self,
        username: &str,
        password: String,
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

    pub(super) fn check_origin(&self, headers: &HeaderMap) -> Result<(), Problem> {
        if single_header(headers, header::ORIGIN).ok().flatten() == Some(&*self.origin) {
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
            let access = cookie(headers, ACCESS_COOKIE)?.ok_or(Problem::Unauthorized)?;
            if write {
                self.check_origin(headers)?;
            }
            (Transport::Web, access)
        } else {
            return Err(Problem::Unauthorized);
        };
        if self.audiobookshelf {
            audiobookshelf_credential(value)
        } else {
            self.session_credential(transport, value)
        }
    }

    fn session_credential(&self, transport: Transport, value: &str) -> Result<Credential, Problem> {
        let (kind, token) = if transport == Transport::Web
            && let Some(policy) = self.web_password_only
            && let Some(token) = value.strip_prefix(&policy.cookie_prefix())
        {
            (CredentialKind::WebPasswordOnly(policy), token)
        } else {
            (CredentialKind::Standard(transport), value)
        };
        check_credential_token(token)?;
        // Include the prefix in the digest so stripping it or changing its activation never works.
        Ok(Credential {
            kind,
            hash: identity::digest(value),
        })
    }

    pub(super) async fn lock_write(
        &self,
        conn: &mut sqlx::PgConnection,
        headers: &HeaderMap,
        principal: &Principal,
    ) -> Result<(), Problem> {
        let credential = self.credential(headers, true, false)?;
        if self.audiobookshelf {
            plugins::lock_enabled(conn, plugins::AUDIOBOOKSHELF).await?;
        }
        pg::accounts::lock_user(conn, principal.user_id).await?;
        self.authenticate_credential(conn, &credential).await?;
        Ok(())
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

fn auth_response(issued: Issued, access_ttl: u32) -> Response {
    let web = issued.auth.transport == Transport::Web;
    let mut response = Json(issued.auth).into_response();
    if web {
        set_cookies(
            &mut response,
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
    access: &str,
    access_age: i64,
    refresh: &str,
    refresh_age: i64,
) {
    for (name, value, path, age) in [
        (ACCESS_COOKIE, access, ACCESS_PATH, access_age),
        (REFRESH_COOKIE, refresh, REFRESH_PATH, refresh_age),
    ] {
        let header = format!(
            "{name}={value}; Path={path}; Max-Age={age}; Secure; HttpOnly; SameSite=Strict"
        );
        response
            .headers_mut()
            .append(header::SET_COOKIE, HeaderValue::from_str(&header).unwrap());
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
