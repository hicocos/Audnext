use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use rand::{TryRngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::{Error, accounts, plugins};
use serde_json::json;

pub(crate) mod abs_token;

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "credential_transport", rename_all = "lowercase")]
pub enum Transport {
    Web,
    Bearer,
}

#[derive(Clone, Copy)]
pub(crate) enum CredentialKind {
    Standard(Transport),
    Audiobookshelf,
}

pub(crate) const ABS_TOKEN_PREFIX: &str = "abs.";

impl CredentialKind {
    pub fn transport(self) -> Transport {
        match self {
            Self::Standard(transport) => transport,
            Self::Audiobookshelf => Transport::Bearer,
        }
    }

    fn plugin(self) -> Option<&'static str> {
        match self {
            Self::Audiobookshelf => Some(plugins::AUDIOBOOKSHELF),
            _ => None,
        }
    }

    fn allows(self, operator: bool) -> bool {
        !operator || !matches!(self, Self::Audiobookshelf)
    }

    fn token(self) -> Result<String, Error> {
        let value = token()?;
        match self {
            Self::Standard(_) => Ok(value),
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
    pub is_operator: bool,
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
        "{statement} ON CONFLICT DO NOTHING RETURNING user_id"
    ))
    .bind(username)
    .bind(hash)
    .fetch_optional(conn)
    .await?
    .ok_or(Error::Conflict)
}

pub async fn account(conn: &mut PgConnection, username: &str) -> Result<Option<Account>, Error> {
    Ok(
        sqlx::query_as(
            "SELECT user_id,password_hash,active,is_operator FROM (
                 SELECT user_id,username,password_hash,is_operator,disabled_at IS NULL AND erased_at IS NULL AS active,
                        count(*) OVER () AS matches
                 FROM users WHERE username COLLATE library_name_order=$1
             ) candidates WHERE matches=1 OR username=$1"
        )
            .bind(username)
            .fetch_optional(conn)
            .await?,
    )
}

pub(crate) async fn authenticate(
    conn: &mut PgConnection,
    access: &Credential,
) -> Result<Principal, Error> {
    sqlx::query_as::<_, Principal>(
        "SELECT u.user_id, f.family_id, d.device_id, u.is_operator, u.membership_expires_at
         FROM credentials c JOIN credential_families f USING (family_id)
         JOIN devices d USING (device_id) JOIN users u USING (user_id)
         WHERE c.access_hash = $1 AND c.consumed_at IS NULL
           AND c.access_expires_at > statement_timestamp() AND f.expires_at > statement_timestamp()
           AND f.transport = $2 AND f.revoked_at IS NULL AND d.revoked_at IS NULL
           AND d.plugin_id IS NOT DISTINCT FROM $3
           AND ($3 IS NULL OR EXISTS (SELECT FROM builtin_plugins WHERE id=$3 AND enabled))
           AND u.disabled_at IS NULL AND u.erased_at IS NULL
           AND (u.is_operator OR telegram_access_allowed(u.user_id))
           AND (u.is_operator OR u.membership_expires_at IS NULL OR u.membership_expires_at>clock_timestamp())",
    )
    .bind(access.hash.as_slice())
    .bind(access.kind.transport())
    .bind(access.kind.plugin())
    .fetch_optional(conn)
    .await?
    .filter(|principal| access.kind.allows(principal.is_operator))
    .ok_or(Error::Credentials)
}

/// Resolve a player's short-lived ticket only for the device that
/// opened this ABS session. Audio still goes through the same playback,
/// library grant, policy and source checks as a bearer-authenticated track.
pub(crate) async fn abs_player(
    conn: &mut PgConnection,
    session: Uuid,
    family: Option<Uuid>,
) -> Result<Principal, Error> {
    sqlx::query_as(
        "SELECT u.user_id, f.family_id, d.device_id, u.is_operator, u.membership_expires_at
         FROM playback_sessions s
         JOIN devices d ON d.device_id=s.device_id AND d.user_id=s.user_id
         JOIN abs_playback_logins a ON a.session_id=s.session_id
         JOIN credential_families f ON f.family_id=a.family_id AND f.device_id=d.device_id
         JOIN users u ON u.user_id=d.user_id
         JOIN builtin_plugins b ON b.id=d.plugin_id AND b.enabled
         WHERE s.session_id=$1 AND s.media_channel=$2 AND ($3::uuid IS NULL OR f.family_id=$3)
           AND (s.playback_mode='direct' OR (s.playback_mode='transcode' AND s.playback_hls))
           AND NOT s.closed AND s.active_until>statement_timestamp() AND s.sync_deadline_at>statement_timestamp()
           AND d.plugin_id=$2 AND d.revoked_at IS NULL AND d.removed_at IS NULL
           AND f.transport='bearer' AND f.revoked_at IS NULL AND f.expires_at>statement_timestamp()
           AND NOT u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL
           AND telegram_access_allowed(u.user_id)
           AND (u.membership_expires_at IS NULL OR u.membership_expires_at>clock_timestamp())",
    )
    .bind(session)
    .bind(plugins::AUDIOBOOKSHELF)
    .bind(family)
    .fetch_optional(conn)
    .await?
    .ok_or(Error::Missing)
}

/// These hints are only considered after password verification, while holding
/// the account lock. None is a replacement for a credential.
#[derive(Clone, Copy)]
pub(crate) enum AbsDevice {
    Installation([u8; 32]),
    Remembered(Uuid),
    Refresh([u8; 32]),
    Access([u8; 32]),
    Shared,
}

impl AbsDevice {
    async fn resolve(self, conn: &mut PgConnection, user: Uuid) -> Result<Option<Uuid>, Error> {
        let query = match self {
            Self::Installation(key) => sqlx::query_scalar(
                "SELECT device_id FROM devices WHERE user_id=$1 AND plugin_id='audiobookshelf'
                   AND revoked_at IS NULL AND removed_at IS NULL AND abs_installation=$2",
            )
            .bind(user)
            .bind(key.to_vec()),
            Self::Remembered(id) => sqlx::query_scalar(
                "SELECT device_id FROM devices WHERE user_id=$1 AND plugin_id='audiobookshelf'
                   AND revoked_at IS NULL AND removed_at IS NULL AND device_id=$2",
            )
            .bind(user)
            .bind(id),
            Self::Refresh(hash) | Self::Access(hash) => sqlx::query_scalar(
                "SELECT d.device_id FROM credentials c JOIN credential_families f USING(family_id)
                 JOIN devices d USING(device_id)
                 WHERE d.user_id=$1 AND d.plugin_id='audiobookshelf' AND d.revoked_at IS NULL
                   AND d.removed_at IS NULL AND c.consumed_at IS NULL AND f.revoked_at IS NULL
                   AND f.expires_at>statement_timestamp() AND f.transport='bearer'
                   AND (($3 AND c.refresh_hash=$2) OR (NOT $3 AND c.access_hash=$2))",
            )
            .bind(user)
            .bind(hash.to_vec())
            .bind(matches!(self, Self::Refresh(_))),
            Self::Shared => sqlx::query_scalar(
                "SELECT device_id FROM devices WHERE user_id=$1 AND plugin_id='audiobookshelf'
                   AND revoked_at IS NULL AND removed_at IS NULL AND abs_installation IS NULL",
            )
            .bind(user),
        };
        Ok(query.fetch_optional(conn).await?)
    }
}

pub(crate) enum SignInChannel {
    Native(Transport),
    Audiobookshelf(AbsDevice),
}

pub(crate) struct SignIn<'a> {
    pub account: &'a Account,
    pub device_id: Option<Uuid>,
    pub device_name: &'a str,
    pub channel: SignInChannel,
    pub telegram: Option<super::telegram::Proof>,
    pub access: Access<'a>,
    pub family_ttl: u32,
}

pub(crate) struct Access<'a> {
    pub ttl: u32,
    pub abs_key: Option<&'a ring::hmac::Key>,
}

pub(crate) async fn login(conn: &mut PgConnection, input: SignIn<'_>) -> Result<Issued, Error> {
    let SignIn {
        account,
        mut device_id,
        device_name,
        channel,
        telegram,
        access,
        family_ttl,
    } = input;
    let user = account.user_id;
    let mut tx = conn.begin().await?;
    let (kind, abs_device) = match channel {
        SignInChannel::Native(transport) => (CredentialKind::Standard(transport), None),
        SignInChannel::Audiobookshelf(hint) => (CredentialKind::Audiobookshelf, Some(hint)),
    };
    let transport = kind.transport();
    let plugin = kind.plugin();
    if let Some(plugin) = plugin {
        plugins::lock_enabled(&mut tx, plugin).await?;
    }
    let bot = if account.is_operator {
        None
    } else if telegram.is_some() {
        super::telegram::running_bot(&mut tx, true).await?
    } else {
        let bot = super::telegram::policy(&mut tx, true).await?;
        if bot.is_some() && !super::telegram::required(&mut tx, user).await? {
            None
        } else {
            bot
        }
    };
    accounts::lock_user(&mut tx, user).await?;
    let (operator, expired): (bool, bool) = sqlx::query_as(
        "SELECT is_operator,
                NOT is_operator AND COALESCE(membership_expires_at<=clock_timestamp(),false)
         FROM users WHERE user_id=$1 AND password_hash=$2 AND disabled_at IS NULL AND erased_at IS NULL",
    )
    .bind(user)
    .bind(&account.password_hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error::Credentials)?;
    if operator != account.is_operator || !kind.allows(operator) {
        return Err(Error::Credentials);
    }
    if operator && telegram.is_some() {
        return Err(Error::TelegramBound);
    }
    let linked = super::telegram::bind_login(&mut tx, bot, user, telegram).await?;
    if expired {
        // A reader may still need the site's existing grace-period renewal.
        if linked {
            tx.commit().await?;
        }
        return Err(Error::MembershipExpired);
    }
    if device_id.is_none()
        && let Some(hint) = abs_device
    {
        device_id = hint.resolve(&mut tx, user).await?;
        // An invalidated cookie or token can no longer select its old device.
        // The verified password login uses the account's shared ABS slot.
        if device_id.is_none()
            && matches!(
                hint,
                AbsDevice::Remembered(_) | AbsDevice::Access(_) | AbsDevice::Refresh(_)
            )
        {
            device_id = AbsDevice::Shared.resolve(&mut tx, user).await?;
        }
    }
    let device: Device = if let Some(id) = device_id {
        let mut existing: Device = sqlx::query_as(
            "SELECT device_id, name, created_at, revoked_at FROM devices
             WHERE device_id = $1 AND user_id = $2 AND revoked_at IS NULL
                AND plugin_id IS NOT DISTINCT FROM $3 FOR UPDATE",
        )
        .bind(id)
        .bind(user)
        .bind(plugin)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::Conflict)?;
        // Upgrade the old web placeholder in-place. Keep any custom label
        // and the device ID shared by sessions, receipts and playback.
        if transport == Transport::Web
            && existing.name == "网页浏览器"
            && existing.name != device_name
        {
            sqlx::query("UPDATE devices SET name=$2 WHERE device_id=$1")
                .bind(id)
                .bind(device_name)
                .execute(&mut *tx)
                .await?;
            existing.name = device_name.to_owned();
        }
        existing
    } else {
        // ABS registrations cannot be resumed once all their refresh
        // families are dead. Do not mistake a 15-minute access expiry for
        // the end of a session, or disturb a live stream or transfer.
        if plugin.is_some() {
            sqlx::query(
                "WITH expired AS (
                   UPDATE devices d SET revoked_at=clock_timestamp()
                   WHERE d.user_id=$1 AND d.plugin_id=$2 AND d.revoked_at IS NULL
                     AND NOT EXISTS (SELECT FROM credential_families f WHERE f.device_id=d.device_id
                       AND f.revoked_at IS NULL AND f.expires_at>statement_timestamp())
                     AND NOT EXISTS (SELECT FROM playback_sessions s WHERE s.device_id=d.device_id
                       AND NOT s.closed AND s.active_until>statement_timestamp())
                     AND NOT EXISTS (SELECT FROM download_leases l WHERE l.device_id=d.device_id
                       AND l.expires_at>statement_timestamp())
                     AND NOT EXISTS (SELECT FROM download_transfers t WHERE t.device_id=d.device_id)
                   RETURNING d.device_id
                 )
                 INSERT INTO account_events(subject,action,details)
                 SELECT $1,'device_revoked',jsonb_build_object('device_id',device_id,'reason','expired')
                 FROM expired",
            )
            .bind(user)
            .bind(plugin)
            .execute(&mut *tx)
            .await?;
        }
        let (count, limit): (i64, i32) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM devices WHERE user_id=$1 AND revoked_at IS NULL), device_limit FROM account_limits($1)",
        ).bind(user).fetch_one(&mut *tx).await?;
        if count >= i64::from(limit) {
            // Repeating a password login every second cannot release a slot
            // and can exhaust the reader's separate login budget.
            return Err(Error::Quota(
                "devices",
                limit.into(),
                if plugin.is_some() { 60 } else { 1 },
            ));
        }
        let (device_name, installation) = match abs_device {
            Some(AbsDevice::Installation(key)) => (device_name, Some(key)),
            Some(_) => ("Audiobookshelf（共享名额）", None),
            None => (device_name, None),
        };
        sqlx::query_as(
            "INSERT INTO devices (user_id, name, plugin_id, abs_installation)
             VALUES ($1, $2, $3, $4)
             RETURNING device_id, name, created_at, revoked_at",
        )
        .bind(user)
        .bind(device_name)
        .bind(plugin)
        .bind(installation.as_ref().map(|key| key.as_slice()))
        .fetch_one(&mut *tx)
        .await?
    };
    let (family, expiry): (Uuid, DateTime<Utc>) = sqlx::query_as(
        "INSERT INTO credential_families (device_id, transport, expires_at)
         VALUES ($1, $2, now() + make_interval(secs => $3)) RETURNING family_id, expires_at",
    )
    .bind(device.device_id)
    .bind(transport)
    .bind(f64::from(family_ttl))
    .fetch_one(&mut *tx)
    .await?;
    let issued = issue(&mut tx, family, expiry, user, device, kind, access).await?;
    accounts::audit(
        &mut tx,
        Some(user),
        Some(user),
        "signed_in",
        json!({"device_id": issued.auth.device.device_id, "transport": transport}),
    )
    .await?;
    tx.commit().await?;
    Ok(issued)
}

pub(crate) async fn refresh(
    conn: &mut PgConnection,
    refresh: &Credential,
    access: Access<'_>,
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
    let (expiry, operator): (DateTime<Utc>, bool) = sqlx::query_as(
        "SELECT f.expires_at, u.is_operator
         FROM credential_families f JOIN devices d USING(device_id) JOIN users u USING(user_id)
         WHERE family_id=$1 AND f.revoked_at IS NULL AND f.expires_at>clock_timestamp()
           AND d.revoked_at IS NULL AND u.disabled_at IS NULL AND u.erased_at IS NULL
           AND (u.is_operator OR telegram_access_allowed(u.user_id))
           AND (u.is_operator OR u.membership_expires_at IS NULL OR u.membership_expires_at>clock_timestamp())",
    )
    .bind(family)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error::Credentials)?;
    if !refresh.kind.allows(operator) {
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
    let issued = issue(&mut tx, family, expiry, user, device, refresh.kind, access).await?;
    tx.commit().await?;
    Ok(issued)
}

pub(crate) async fn abs_refresh_login(
    conn: &mut PgConnection,
    refresh: &Credential,
) -> Result<(Uuid, Uuid, Uuid), Error> {
    sqlx::query_as(
        "SELECT u.user_id, d.device_id, f.family_id
         FROM credentials c JOIN credential_families f USING (family_id)
         JOIN devices d USING (device_id) JOIN users u USING (user_id)
         JOIN builtin_plugins p ON p.id=d.plugin_id
         WHERE c.refresh_hash=$1 AND c.consumed_at IS NULL
           AND f.transport='bearer' AND f.revoked_at IS NULL
           AND f.expires_at>statement_timestamp() AND d.revoked_at IS NULL
           AND p.id=$2 AND p.enabled AND NOT u.is_operator
           AND u.disabled_at IS NULL AND u.erased_at IS NULL
           AND telegram_access_allowed(u.user_id)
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
    options: Access<'_>,
) -> Result<Issued, Error> {
    let (access, signed_expiry) = match (kind, options.abs_key) {
        (CredentialKind::Audiobookshelf, Some(key)) => {
            let now: DateTime<Utc> = sqlx::query_scalar("SELECT statement_timestamp()")
                .fetch_one(&mut *conn)
                .await?;
            let until = expiry.min(now + chrono::TimeDelta::seconds(i64::from(options.ttl)));
            (abs_token::issue(key, user, now, until), Some(until))
        }
        (_, None) => (kind.token()?, None),
        _ => return Err(Error::Credentials),
    };
    let refresh = kind.token()?;
    let transport = kind.transport();
    // Use the database clock and clamp the access lifetime to the family's absolute deadline.
    let (access_expires_at, refresh_max_age): (DateTime<Utc>, i64) = sqlx::query_as(
        "INSERT INTO credentials (access_hash, refresh_hash, family_id, access_expires_at)
         SELECT $1, $2, $3, COALESCE($6,LEAST($4, statement_timestamp() + make_interval(secs => $5)))
         WHERE $4 > statement_timestamp()
         RETURNING access_expires_at,
                   ceil(EXTRACT(epoch FROM ($4 - statement_timestamp())))::bigint",
    )
    .bind(digest(&access).as_slice())
    .bind(digest(&refresh).as_slice())
    .bind(family)
    .bind(expiry)
    .bind(f64::from(options.ttl))
    .bind(signed_expiry)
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

/// The caller holds the plugin and account locks. On the shared ABS slot a
/// refresh family is one login. Only its last logout releases the slot.
pub(crate) async fn revoke_abs_login(
    conn: &mut PgConnection,
    user: Uuid,
    family: Uuid,
) -> Result<(), Error> {
    let (device, shared): (Uuid, bool) = sqlx::query_as(
        "SELECT d.device_id,d.abs_installation IS NULL FROM credential_families f JOIN devices d USING(device_id)
         WHERE f.family_id=$1 AND d.user_id=$2 AND d.plugin_id='audiobookshelf' AND f.transport='bearer'
           AND f.revoked_at IS NULL AND f.expires_at>statement_timestamp()
           AND d.revoked_at IS NULL AND d.removed_at IS NULL",
    )
    .bind(family)
    .bind(user)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::Missing)?;
    if !shared {
        revoke(conn, user, device).await?;
        return Ok(());
    }
    sqlx::query("UPDATE credential_families SET revoked_at=clock_timestamp() WHERE family_id=$1")
        .bind(family)
        .execute(&mut *conn)
        .await?;
    let another: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM credential_families WHERE device_id=$1
                       AND revoked_at IS NULL AND expires_at>statement_timestamp())",
    )
    .bind(device)
    .fetch_one(&mut *conn)
    .await?;
    if !another {
        revoke(conn, user, device).await?;
        return Ok(());
    }
    sqlx::query("DELETE FROM download_leases WHERE device_id=$1 AND abs_family_id=$2")
        .bind(device)
        .bind(family)
        .execute(&mut *conn)
        .await?;
    // A player opened before the upgrade may have multiple existing owners.
    sqlx::query(
        "UPDATE playback_sessions s SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
         WHERE s.device_id=$1 AND NOT s.closed AND s.media_channel='audiobookshelf'
           AND EXISTS (SELECT FROM abs_playback_logins a WHERE a.session_id=s.session_id AND a.family_id=$2)
           AND NOT EXISTS (SELECT FROM abs_playback_logins a JOIN credential_families f USING(family_id)
               WHERE a.session_id=s.session_id AND f.device_id=$1 AND f.revoked_at IS NULL
                 AND f.expires_at>statement_timestamp())",
    )
    .bind(device)
    .bind(family)
    .execute(&mut *conn)
    .await?;
    accounts::audit(
        conn,
        Some(user),
        Some(user),
        "signed_out",
        json!({"device_id":device}),
    )
    .await
}

pub async fn revoke(conn: &mut PgConnection, user: Uuid, id: Uuid) -> Result<Device, Error> {
    let mut tx = conn.begin().await?;
    accounts::lock_user(&mut tx, user).await?;
    let device = sqlx::query_as(
        "UPDATE devices SET revoked_at = COALESCE(revoked_at, clock_timestamp())
         WHERE device_id = $1 AND user_id = $2 AND removed_at IS NULL RETURNING device_id, name, created_at, revoked_at",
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

pub(crate) async fn remove_device(
    conn: &mut PgConnection,
    user: Uuid,
    id: Uuid,
) -> Result<(), Error> {
    // Called with the account locked. Keep the opaque FK for progress receipts,
    // but strip the name and revoke every credential for this device.
    let active:bool=sqlx::query_scalar(
        "SELECT revoked_at IS NULL FROM devices WHERE user_id=$1 AND device_id=$2 AND removed_at IS NULL FOR NO KEY UPDATE"
    ).bind(user).bind(id).fetch_optional(&mut *conn).await?.ok_or(Error::Missing)?;
    sqlx::query("UPDATE devices SET name='已删除设备',revoked_at=COALESCE(revoked_at,clock_timestamp()),removed_at=clock_timestamp()
        WHERE user_id=$1 AND device_id=$2").bind(user).bind(id).execute(&mut *conn).await?;
    sqlx::query("UPDATE credential_families SET revoked_at=clock_timestamp() WHERE device_id=$1 AND revoked_at IS NULL")
        .bind(id).execute(&mut *conn).await?;
    release_device_media(conn, id).await?;
    if active {
        accounts::audit(
            conn,
            Some(user),
            Some(user),
            "device_revoked",
            json!({"device_id":id,"removed":true}),
        )
        .await?;
    }
    Ok(())
}

pub async fn devices(
    conn: &mut PgConnection,
    user: Uuid,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
    revoked: Option<bool>,
) -> Result<Vec<Device>, Error> {
    Ok(sqlx::query_as(
        "SELECT device_id, name, created_at, revoked_at FROM devices
         WHERE user_id = $1 AND removed_at IS NULL AND ($2::timestamptz IS NULL OR (created_at, device_id) > ($2, $3::uuid))
          AND ($5::boolean IS NULL OR (revoked_at IS NOT NULL)=$5)
         ORDER BY created_at, device_id LIMIT $4",
    )
    .bind(user)
    .bind(after.map(|(created_at, _)| created_at))
    .bind(after.map(|(_, id)| id))
    .bind(limit)
    .bind(revoked)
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

// A short, manually typed registration credential. This alphabet has exactly
// 32 symbols so each character carries five unbiased bits. Other credentials
// still use the full-length, case-sensitive token format.
const INVITE_ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

// A fresh random ID and a server-only key let administrators re-copy
// active codes. The database, audit log and public links never contain the key.
pub(crate) fn invitation_code(key: &ring::hmac::Key, id: Uuid) -> String {
    short_code(key, id, b"audnext:invitation:v1:")
}

pub(crate) fn renewal_code(key: &ring::hmac::Key, id: Uuid) -> String {
    format!("R-{}", short_code(key, id, b"audnext:renewal:v1:"))
}

pub(crate) fn renewal_digest(raw: &str) -> Option<[u8; 32]> {
    if raw.len() > 64 {
        return None;
    }
    let value = raw.trim().to_ascii_uppercase();
    let code: String = value
        .strip_prefix("R-")?
        .chars()
        .filter(|c| *c != '-' && !c.is_ascii_whitespace())
        .collect();
    if code.len() != 12 || !code.bytes().all(|c| INVITE_ALPHABET.contains(&c)) {
        return None;
    }
    Some(digest(&format!("audnext:renew:v1:{code}")))
}

fn short_code(key: &ring::hmac::Key, id: Uuid, domain: &[u8]) -> String {
    let mut mac = ring::hmac::Context::with_key(key);
    mac.update(domain);
    mac.update(id.as_bytes());
    mac.sign().as_ref()[..12]
        .iter()
        .map(|n| INVITE_ALPHABET[(n & 31) as usize] as char)
        .collect()
}

pub(crate) fn short_invitation_digest(raw: &str) -> Option<[u8; 32]> {
    if raw.len() > 32 {
        return None;
    }
    let code: String = raw
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'-')
        .map(|b| b.to_ascii_uppercase() as char)
        .collect();
    (matches!(code.len(), 10 | 12) && code.bytes().all(|c| INVITE_ALPHABET.contains(&c)))
        .then(|| digest(&code))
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

#[cfg(test)]
mod invitation_tests {
    use super::*;
    #[test]
    fn short_codes_are_human_readable_and_isolated() {
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &[7; 32]);
        let other = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &[8; 32]);
        assert_eq!(
            short_invitation_digest("AJK34-65mbn"),
            Some(digest("AJK3465MBN"))
        );
        for _ in 0..64 {
            let id = Uuid::new_v4();
            let code = invitation_code(&key, id);
            assert_eq!(invitation_code(&key, id), code);
            assert_ne!(invitation_code(&other, id), code);
            assert_eq!(code.len(), 12);
            let display = format!(" {}-{}-{} ", &code[..4], &code[4..8], &code[8..]);
            assert_eq!(
                short_invitation_digest(&display.to_ascii_lowercase()),
                Some(digest(&code))
            );
        }
        for bad in [
            "AAAAAAAAA",
            "0000000000",
            "IIIIIIIIII",
            "O23456ABCD",
            "中文",
            "22222222222",
        ] {
            assert!(short_invitation_digest(bad).is_none());
        }
        assert!(short_invitation_digest(&token().unwrap()).is_none());
    }
}
