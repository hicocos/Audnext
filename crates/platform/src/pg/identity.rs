use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use rand::{TryRngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::{Error, accounts, mfa, plugins};
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "credential_transport", rename_all = "lowercase")]
pub enum Transport {
    Web,
    Bearer,
}

#[derive(Clone, Copy)]
pub(crate) struct WebPasswordOnly {
    pub operator: Uuid,
    pub activation: Uuid,
}

impl WebPasswordOnly {
    pub fn cookie_prefix(self) -> String {
        format!("admin-password.{}.", self.activation)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum CredentialKind {
    Standard(Transport),
    WebPasswordOnly(WebPasswordOnly),
    Audiobookshelf,
}

pub(crate) const ABS_TOKEN_PREFIX: &str = "abs.";

impl CredentialKind {
    pub fn transport(self) -> Transport {
        match self {
            Self::Standard(transport) => transport,
            Self::WebPasswordOnly(_) => Transport::Web,
            Self::Audiobookshelf => Transport::Bearer,
        }
    }

    fn plugin(self) -> Option<&'static str> {
        match self {
            Self::Audiobookshelf => Some(plugins::AUDIOBOOKSHELF),
            _ => None,
        }
    }

    fn allows(self, user: Uuid, operator: bool, second_factor: bool) -> bool {
        match self {
            Self::Standard(_) => !operator || second_factor,
            Self::WebPasswordOnly(policy) => user == policy.operator && operator && !second_factor,
            Self::Audiobookshelf => !operator && !second_factor,
        }
    }

    fn token(self) -> Result<String, Error> {
        let value = token()?;
        match self {
            Self::Standard(_) => Ok(value),
            Self::WebPasswordOnly(policy) => Ok(policy.cookie_prefix() + &value),
            Self::Audiobookshelf => Ok(format!("{ABS_TOKEN_PREFIX}{value}")),
        }
    }
}

pub(crate) struct Credential {
    pub kind: CredentialKind,
    pub hash: [u8; 32],
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Device {
    pub device_id: Uuid,
    pub name: String,
    #[serde(serialize_with = "utc")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "utc_optional")]
    pub revoked_at: Option<DateTime<Utc>>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Library {
    pub library_id: Uuid,
    pub name: String,
    pub availability: String,
}

#[derive(sqlx::FromRow)]
pub struct Account {
    pub user_id: Uuid,
    pub active: bool,
    pub password_hash: String,
}

#[derive(Clone, sqlx::FromRow)]
pub struct Principal {
    pub user_id: Uuid,
    pub family_id: Uuid,
    pub device_id: Uuid,
    pub is_operator: bool,
    pub membership_expires_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct AccessSession {
    #[sqlx(flatten)]
    principal: Principal,
    second_factor: bool,
}

#[derive(Serialize)]
pub struct Auth {
    pub device: Device,
    pub user_id: Uuid,
    #[serde(serialize_with = "utc")]
    pub access_expires_at: DateTime<Utc>,
    #[serde(serialize_with = "utc")]
    pub refresh_expires_at: DateTime<Utc>,
    pub transport: Transport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
}

pub struct Issued {
    pub auth: Auth,
    pub access: String,
    pub refresh: String,
    pub refresh_max_age: i64,
}

pub fn hash_password(password: &[u8]) -> anyhow::Result<String> {
    let mut salt = [0; 16];
    OsRng
        .try_fill_bytes(&mut salt)
        .map_err(|_| anyhow::anyhow!("password salt unavailable"))?;
    let salt = SaltString::encode_b64(&salt)?;
    Ok(Argon2::default()
        .hash_password(password, &salt)?
        .to_string())
}

pub fn verify_password(hash: &str, password: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|hash| {
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok()
    })
}

pub async fn create_account(
    conn: &mut PgConnection,
    username: &str,
    hash: &str,
    operator: bool,
) -> Result<Uuid, Error> {
    if !operator {
        return create_user(conn, username, hash, false).await;
    }
    let mut tx = conn.begin().await?;
    let inserted = sqlx::query(
        "INSERT INTO administrator_initialization DEFAULT VALUES ON CONFLICT DO NOTHING",
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted != 1 {
        return Err(Error::Conflict);
    }
    let user = create_user(&mut tx, username, hash, true).await?;
    accounts::audit(
        &mut tx,
        Some(user),
        None,
        "administrator_initialized",
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(user)
}

pub(crate) async fn create_user(
    conn: &mut PgConnection,
    username: &str,
    hash: &str,
    operator: bool,
) -> Result<Uuid, Error> {
    let statement = if operator {
        "INSERT INTO users (username,password_hash,is_operator) VALUES($1,$2,true)"
    } else {
        "INSERT INTO users (username,password_hash) VALUES($1,$2)"
    };
    sqlx::query_scalar(&format!(
        "{statement} ON CONFLICT (username) DO NOTHING RETURNING user_id"
    ))
    .bind(username)
    .bind(hash)
    .fetch_optional(conn)
    .await?
    .ok_or(Error::Conflict)
}

pub async fn account(conn: &mut PgConnection, username: &str) -> Result<Option<Account>, Error> {
    Ok(
        sqlx::query_as("SELECT user_id, password_hash, disabled_at IS NULL AND erased_at IS NULL AS active FROM users WHERE username = $1")
            .bind(username)
            .fetch_optional(conn)
            .await?,
    )
}

pub(crate) async fn authenticate(
    conn: &mut PgConnection,
    access: &Credential,
) -> Result<Principal, Error> {
    sqlx::query_as::<_, AccessSession>(
        "SELECT u.user_id, f.family_id, d.device_id, u.is_operator, u.membership_expires_at, f.second_factor
         FROM credentials c JOIN credential_families f USING (family_id)
         JOIN devices d USING (device_id) JOIN users u USING (user_id)
         WHERE c.access_hash = $1 AND c.consumed_at IS NULL
           AND c.access_expires_at > statement_timestamp() AND f.expires_at > statement_timestamp()
           AND f.transport = $2 AND f.revoked_at IS NULL AND d.revoked_at IS NULL
           AND d.plugin_id IS NOT DISTINCT FROM $3
           AND ($3 IS NULL OR EXISTS (SELECT FROM builtin_plugins WHERE id=$3 AND enabled))
           AND u.disabled_at IS NULL AND u.erased_at IS NULL
           AND (u.is_operator OR u.membership_expires_at IS NULL OR u.membership_expires_at>clock_timestamp())",
    )
    .bind(access.hash.as_slice())
    .bind(access.kind.transport())
    .bind(access.kind.plugin())
    .fetch_optional(conn)
    .await?
    .filter(|session| {
        access.kind.allows(
            session.principal.user_id,
            session.principal.is_operator,
            session.second_factor,
        )
    })
    .map(|session| session.principal)
    .ok_or(Error::Credentials)
}

pub(crate) enum SignInChannel {
    Native(Transport),
    Audiobookshelf,
}

pub(crate) struct SignIn<'a> {
    pub account: &'a Account,
    pub device_id: Option<Uuid>,
    pub device_name: &'a str,
    pub channel: SignInChannel,
    pub access_ttl: u32,
    pub family_ttl: u32,
    pub second_factor: Option<&'a str>,
    pub mfa: Option<&'a mfa::Key>,
    pub web_password_only: Option<WebPasswordOnly>,
}

pub(crate) async fn login(conn: &mut PgConnection, input: SignIn<'_>) -> Result<Issued, Error> {
    let SignIn {
        account,
        device_id,
        device_name,
        channel,
        access_ttl,
        family_ttl,
        second_factor,
        mfa,
        web_password_only,
    } = input;
    let user = account.user_id;
    let mut tx = conn.begin().await?;
    let (transport, plugin) = match channel {
        SignInChannel::Native(transport) => (transport, None),
        SignInChannel::Audiobookshelf => (Transport::Bearer, Some(plugins::AUDIOBOOKSHELF)),
    };
    if let Some(plugin) = plugin {
        plugins::lock_enabled(&mut tx, plugin).await?;
    }
    accounts::lock_user(&mut tx, user).await?;
    let (operator, sealed, last, now, expired): (bool, Option<Vec<u8>>, i64, i64, bool) = sqlx::query_as(
        "SELECT is_operator,totp_key,totp_step,floor(extract(epoch FROM clock_timestamp()))::bigint,
                NOT is_operator AND COALESCE(membership_expires_at<=clock_timestamp(),false)
         FROM users WHERE user_id=$1 AND password_hash=$2 AND disabled_at IS NULL AND erased_at IS NULL",
    )
    .bind(user)
    .bind(&account.password_hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error::Credentials)?;
    if plugin.is_some() && operator {
        return Err(Error::Credentials);
    }
    if expired {
        return Err(Error::MembershipExpired);
    }
    let password_only = web_password_only.filter(|policy| {
        operator
            && user == policy.operator
            && transport == Transport::Web
            && second_factor.is_none()
    });
    let verified_factor = operator && password_only.is_none();
    if verified_factor {
        let key = mfa.ok_or(Error::MfaKey)?;
        let (sealed, code) = sealed
            .as_deref()
            .zip(second_factor)
            .ok_or(Error::SecondFactor)?;
        let step = key.step(user, sealed, code, now, last)?;
        sqlx::query("UPDATE users SET totp_step=$2 WHERE user_id=$1")
            .bind(user)
            .bind(step)
            .execute(&mut *tx)
            .await?;
    }
    let device: Device = if let Some(id) = device_id {
        sqlx::query_as(
            "SELECT device_id, name, created_at, revoked_at FROM devices
             WHERE device_id = $1 AND user_id = $2 AND revoked_at IS NULL
                AND plugin_id IS NOT DISTINCT FROM $3 FOR UPDATE",
        )
        .bind(id)
        .bind(user)
        .bind(plugin)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::Conflict)?
    } else {
        let (count, limit): (i64, i32) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM devices WHERE user_id=$1 AND revoked_at IS NULL), device_limit FROM site_rules",
        ).bind(user).fetch_one(&mut *tx).await?;
        if count >= i64::from(limit) {
            return Err(Error::Quota("devices", limit.into(), 1));
        }
        sqlx::query_as(
            "INSERT INTO devices (user_id, name, plugin_id) VALUES ($1, $2, $3)
             RETURNING device_id, name, created_at, revoked_at",
        )
        .bind(user)
        .bind(device_name)
        .bind(plugin)
        .fetch_one(&mut *tx)
        .await?
    };
    let (family, expiry): (Uuid, DateTime<Utc>) = sqlx::query_as(
        "INSERT INTO credential_families (device_id, transport, expires_at,second_factor)
         VALUES ($1, $2, now() + make_interval(secs => $3),$4) RETURNING family_id, expires_at",
    )
    .bind(device.device_id)
    .bind(transport)
    .bind(f64::from(family_ttl))
    .bind(verified_factor)
    .fetch_one(&mut *tx)
    .await?;
    let kind = if plugin.is_some() {
        CredentialKind::Audiobookshelf
    } else {
        password_only.map_or(
            CredentialKind::Standard(transport),
            CredentialKind::WebPasswordOnly,
        )
    };
    let issued = issue(&mut tx, family, expiry, user, device, kind, access_ttl).await?;
    accounts::audit(&mut tx, Some(user), Some(user), "signed_in",
        json!({"device_id": issued.auth.device.device_id, "transport": transport, "second_factor": verified_factor})).await?;
    tx.commit().await?;
    Ok(issued)
}

pub(crate) async fn refresh(
    conn: &mut PgConnection,
    refresh: &Credential,
    access_ttl: u32,
) -> Result<Issued, Error> {
    let mut tx = conn.begin().await?;
    if let Some(plugin) = refresh.kind.plugin() {
        plugins::lock_enabled(&mut tx, plugin).await?;
    }
    // Discover the device, then serialize account credential writers and recheck revocation.
    let (family, device_id, user, name, created_at): (Uuid, Uuid, Uuid, String, DateTime<Utc>) = sqlx::query_as(
        "SELECT f.family_id, d.device_id, d.user_id, d.name, d.created_at
         FROM credentials c JOIN credential_families f USING (family_id) JOIN devices d USING (device_id)
         WHERE c.refresh_hash = $1 AND f.transport = $2 AND d.revoked_at IS NULL
           AND d.plugin_id IS NOT DISTINCT FROM $3",
    )
    .bind(refresh.hash.as_slice()).bind(refresh.kind.transport()).bind(refresh.kind.plugin())
    .fetch_optional(&mut *tx).await?.ok_or(Error::Credentials)?;
    accounts::lock_user(&mut tx, user).await?;
    let (expiry, operator, second_factor): (DateTime<Utc>, bool, bool) = sqlx::query_as(
        "SELECT f.expires_at, u.is_operator, f.second_factor
         FROM credential_families f JOIN devices d USING(device_id) JOIN users u USING(user_id)
         WHERE family_id=$1 AND f.revoked_at IS NULL AND f.expires_at>clock_timestamp()
           AND d.revoked_at IS NULL AND u.disabled_at IS NULL AND u.erased_at IS NULL
           AND (u.is_operator OR u.membership_expires_at IS NULL OR u.membership_expires_at>clock_timestamp())",
    )
    .bind(family)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error::Credentials)?;
    if !refresh.kind.allows(user, operator, second_factor) {
        return Err(Error::Credentials);
    }
    let consumed = sqlx::query(
        "UPDATE credentials SET consumed_at = clock_timestamp()
         WHERE refresh_hash = $1 AND consumed_at IS NULL",
    )
    .bind(refresh.hash.as_slice())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if consumed != 1 {
        return Err(Error::Credentials);
    }
    let device = Device {
        device_id,
        name,
        created_at,
        revoked_at: None,
    };
    let issued = issue(
        &mut tx,
        family,
        expiry,
        user,
        device,
        refresh.kind,
        access_ttl,
    )
    .await?;
    tx.commit().await?;
    Ok(issued)
}

pub(crate) async fn abs_refresh_device(
    conn: &mut PgConnection,
    refresh: &Credential,
) -> Result<(Uuid, Uuid), Error> {
    sqlx::query_as(
        "SELECT u.user_id, d.device_id
         FROM credentials c JOIN credential_families f USING (family_id)
         JOIN devices d USING (device_id) JOIN users u USING (user_id)
         JOIN builtin_plugins p ON p.id=d.plugin_id
         WHERE c.refresh_hash=$1 AND c.consumed_at IS NULL
           AND f.transport='bearer' AND NOT f.second_factor AND f.revoked_at IS NULL
           AND f.expires_at>statement_timestamp() AND d.revoked_at IS NULL
           AND p.id=$2 AND p.enabled AND NOT u.is_operator
           AND u.disabled_at IS NULL AND u.erased_at IS NULL
           AND (u.membership_expires_at IS NULL OR u.membership_expires_at>clock_timestamp())",
    )
    .bind(refresh.hash.as_slice())
    .bind(plugins::AUDIOBOOKSHELF)
    .fetch_optional(conn)
    .await?
    .ok_or(Error::Credentials)
}

async fn issue(
    conn: &mut PgConnection,
    family: Uuid,
    expiry: DateTime<Utc>,
    user: Uuid,
    device: Device,
    kind: CredentialKind,
    access_ttl: u32,
) -> Result<Issued, Error> {
    let access = kind.token()?;
    let refresh = kind.token()?;
    let transport = kind.transport();
    // Use the database clock and clamp the access lifetime to the family's absolute deadline.
    let (access_expires_at, refresh_max_age): (DateTime<Utc>, i64) = sqlx::query_as(
        "INSERT INTO credentials (access_hash, refresh_hash, family_id, access_expires_at)
         SELECT $1, $2, $3, LEAST($4, statement_timestamp() + make_interval(secs => $5))
         WHERE $4 > statement_timestamp()
         RETURNING access_expires_at,
                   ceil(EXTRACT(epoch FROM ($4 - statement_timestamp())))::bigint",
    )
    .bind(digest(&access).as_slice())
    .bind(digest(&refresh).as_slice())
    .bind(family)
    .bind(expiry)
    .bind(f64::from(access_ttl))
    .fetch_optional(conn)
    .await?
    .ok_or(Error::Credentials)?;
    let auth = Auth {
        device,
        user_id: user,
        access_expires_at,
        refresh_expires_at: expiry,
        transport,
        access_token: (transport == Transport::Bearer).then(|| access.clone()),
        refresh_token: (transport == Transport::Bearer).then(|| refresh.clone()),
    };
    Ok(Issued {
        auth,
        access,
        refresh,
        refresh_max_age,
    })
}

pub async fn logout(conn: &mut PgConnection, principal: &Principal) -> Result<(), Error> {
    let mut tx = conn.begin().await?;
    accounts::lock_user(&mut tx, principal.user_id).await?;
    sqlx::query(
        "UPDATE credential_families SET revoked_at = clock_timestamp()
         WHERE family_id = $1 AND revoked_at IS NULL",
    )
    .bind(principal.family_id)
    .execute(&mut *tx)
    .await?;
    let other: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM credential_families WHERE device_id=$1 AND revoked_at IS NULL AND expires_at>clock_timestamp())",
    ).bind(principal.device_id).fetch_one(&mut *tx).await?;
    if !other {
        release_device_media(&mut tx, principal.device_id).await?;
    }
    accounts::audit(
        &mut tx,
        Some(principal.user_id),
        Some(principal.user_id),
        "signed_out",
        json!({"device_id": principal.device_id}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn revoke(conn: &mut PgConnection, user: Uuid, id: Uuid) -> Result<Device, Error> {
    let mut tx = conn.begin().await?;
    accounts::lock_user(&mut tx, user).await?;
    let device = sqlx::query_as(
        "UPDATE devices SET revoked_at = COALESCE(revoked_at, clock_timestamp())
         WHERE device_id = $1 AND user_id = $2 RETURNING device_id, name, created_at, revoked_at",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error::Missing)?;
    sqlx::query("UPDATE credential_families SET revoked_at=clock_timestamp() WHERE device_id=$1 AND revoked_at IS NULL")
        .bind(id).execute(&mut *tx).await?;
    release_device_media(&mut tx, id).await?;
    accounts::audit(
        &mut tx,
        Some(user),
        Some(user),
        "device_revoked",
        json!({"device_id": id}),
    )
    .await?;
    tx.commit().await?;
    Ok(device)
}

async fn release_device_media(conn: &mut PgConnection, device: Uuid) -> Result<(), Error> {
    sqlx::query("UPDATE playback_sessions SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
        WHERE device_id=$1 AND NOT closed").bind(device).execute(&mut *conn).await?;
    sqlx::query("DELETE FROM download_leases WHERE device_id=$1")
        .bind(device)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn devices(
    conn: &mut PgConnection,
    user: Uuid,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<Vec<Device>, Error> {
    Ok(sqlx::query_as(
        "SELECT device_id, name, created_at, revoked_at FROM devices
         WHERE user_id = $1 AND ($2::timestamptz IS NULL OR (created_at, device_id) > ($2, $3::uuid))
         ORDER BY created_at, device_id LIMIT $4",
    )
    .bind(user)
    .bind(after.map(|(created_at, _)| created_at))
    .bind(after.map(|(_, id)| id))
    .bind(limit)
    .fetch_all(conn)
    .await?)
}

pub async fn libraries(
    conn: &mut PgConnection,
    user: Uuid,
    after: Option<(&str, Uuid)>,
    limit: i64,
) -> Result<Vec<Library>, Error> {
    Ok(
        sqlx::query_as(include_str!("../../queries/list_libraries.sql"))
            .bind(user)
            .bind(after.map(|(name, _)| name))
            .bind(after.map(|(_, id)| id))
            .bind(limit)
            .fetch_all(conn)
            .await?,
    )
}

pub async fn library(conn: &mut PgConnection, user: Uuid, id: Uuid) -> Result<Library, Error> {
    sqlx::query_as(
        "SELECT l.library_id, l.name, l.availability FROM library_grants g JOIN libraries l USING (library_id)
         WHERE g.user_id = $1 AND g.can_read AND g.library_id = $2",
    )
    .bind(user).bind(id).fetch_optional(conn).await?.ok_or(Error::Missing)
}

pub(crate) fn token() -> Result<String, Error> {
    let mut bytes = [0; 32];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| Error::Entropy)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub fn digest(value: &str) -> [u8; 32] {
    Sha256::digest(value.as_bytes()).into()
}

fn utc<S: serde::Serializer>(stamp: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&stamp.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))
}

fn utc_optional<S: serde::Serializer>(
    stamp: &Option<DateTime<Utc>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match stamp {
        Some(stamp) => utc(stamp, serializer),
        None => serializer.serialize_none(),
    }
}
