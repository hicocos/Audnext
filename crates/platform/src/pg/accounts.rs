use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::{
    Error,
    identity::{self, Account},
    mfa, reader_email,
};

pub(crate) mod membership;

#[derive(Deserialize, Serialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub version: i64,
    pub name: String,
    pub announcement: String,
    pub help: String,
    pub contact: String,
    pub registration: String,
    pub maintenance: bool,
    pub default_library: Option<Uuid>,
    #[serde(default)]
    pub default_download: bool,
    pub device_limit: i32,
    pub playback_limit: i32,
    pub download_limit: i32,
    pub download_seconds: i32,
    pub scan_queue: i32,
    pub transcode_queue: i32,
    pub sync_batch: i32,
    pub admin_batch: i32,
}

impl Rules {
    pub fn valid(&self) -> bool {
        self.version > 0
            && (1..=100).contains(&self.name.trim().chars().count())
            && !self.name.contains('\0')
            && [
                (&self.announcement, 500),
                (&self.help, 300),
                (&self.contact, 200),
            ]
            .into_iter()
            .all(|(value, max)| value.chars().count() <= max && !value.contains('\0'))
            && matches!(self.registration.as_str(), "closed" | "invite" | "open")
            && !self.default_download
            && (1..=100).contains(&self.device_limit)
            && (1..=100).contains(&self.playback_limit)
            && (1..=20).contains(&self.download_limit)
            && (10..=1800).contains(&self.download_seconds)
            && (1..=1000).contains(&self.scan_queue)
            && (1..=1000).contains(&self.transcode_queue)
            && (1..=100).contains(&self.sync_batch)
            && (1..=50).contains(&self.admin_batch)
    }

    pub fn public(&self) -> Value {
        json!({"version": self.version, "name": self.name, "announcement": self.announcement,
            "help": self.help, "contact": self.contact, "registration": self.registration,
            "maintenance": self.maintenance, "web_playback": false})
    }
}

pub async fn rules(conn: &mut PgConnection) -> Result<Rules, Error> {
    Ok(sqlx::query_as("SELECT * FROM site_rules")
        .fetch_one(conn)
        .await?)
}

pub async fn update_rules(
    conn: &mut PgConnection,
    actor: Uuid,
    input: Rules,
    request_id: Option<Uuid>,
) -> Result<Rules, Error> {
    let mut tx = conn.begin().await?;
    if let Some(id) = input.default_library {
        require_library(&mut tx, id).await?;
    }
    let previous: Value =
        sqlx::query_scalar("SELECT to_jsonb(s)-'singleton' FROM site_rules s FOR NO KEY UPDATE")
            .fetch_one(&mut *tx)
            .await?;
    let result: Rules = sqlx::query_as(
        "UPDATE site_rules SET version=version+1,name=$2,announcement=$3,help=$4,contact=$5,registration=$6,
           maintenance=$7,default_library=$8,device_limit=$9,playback_limit=$10,
           download_limit=$11,download_seconds=$12,scan_queue=$13,transcode_queue=$14,sync_batch=$15,
           admin_batch=$16 WHERE version=$1 RETURNING *",
    ).bind(input.version).bind(input.name).bind(input.announcement).bind(input.help).bind(input.contact)
        .bind(input.registration).bind(input.maintenance).bind(input.default_library)
        .bind(input.device_limit).bind(input.playback_limit).bind(input.download_limit).bind(input.download_seconds)
        .bind(input.scan_queue).bind(input.transcode_queue).bind(input.sync_batch).bind(input.admin_batch)
        .fetch_optional(&mut *tx).await?.ok_or(Error::Conflict)?;
    audit(
        &mut tx,
        None,
        Some(actor),
        "site_rules_updated",
        json!({"before": previous, "after": result, "request_id":request_id}),
    )
    .await?;
    tx.commit().await?;
    Ok(result)
}

pub async fn audit(
    conn: &mut PgConnection,
    subject: Option<Uuid>,
    actor: Option<Uuid>,
    event: &str,
    details: Value,
) -> Result<(), Error> {
    sqlx::query("INSERT INTO account_events(subject,actor,action,details) VALUES($1,$2,$3,$4)")
        .bind(subject)
        .bind(actor)
        .bind(event)
        .bind(details)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn lock_user(conn: &mut PgConnection, user: Uuid) -> Result<(), Error> {
    sqlx::query_scalar::<_, Uuid>("SELECT user_id FROM users WHERE user_id=$1 FOR NO KEY UPDATE")
        .bind(user)
        .fetch_optional(conn)
        .await?
        .ok_or(Error::Missing)?;
    Ok(())
}

pub async fn auth_budget(conn: &mut PgConnection, lane: &str, identity: &str) -> Result<(), Error> {
    let digest = identity::digest(&identity.to_lowercase());
    let bucket = i32::from(u16::from_be_bytes([digest[0], digest[1]]));
    let limits = match lane {
        "login" => [20, 600],
        "join" | "recover" | "enroll" => [10, 120],
        _ => return Err(Error::Schema),
    };
    let (index, attempts): (i32, i32) = sqlx::query_as(
        "WITH tick AS (SELECT floor(extract(epoch FROM statement_timestamp())/60)::bigint AS window_start),
         accepted AS (
            INSERT INTO auth_budgets(lane,bucket,window_start,attempts)
            SELECT $1,bucket,window_start,1 FROM tick CROSS JOIN (VALUES ($2),(65536)) b(bucket) ORDER BY bucket
            ON CONFLICT(lane,bucket) DO UPDATE SET window_start=excluded.window_start,
              attempts=CASE WHEN auth_budgets.window_start=excluded.window_start
                         THEN least(auth_budgets.attempts+1, 1000000) ELSE 1 END
            RETURNING bucket,attempts
         ) SELECT bucket,attempts FROM accepted ORDER BY attempts > CASE WHEN bucket=65536 THEN $4 ELSE $3 END DESC,
           bucket LIMIT 1",
    ).bind(lane).bind(bucket).bind(limits[0]).bind(limits[1]).fetch_one(conn).await?;
    let limit = limits[usize::from(index == 65536)];
    if attempts > limit {
        return Err(Error::Quota("authentication_rate", i64::from(limit), 60));
    }
    Ok(())
}

pub async fn join(
    conn: &mut PgConnection,
    username: &str,
    hash: &str,
    invite: Option<&[u8]>,
    email: Option<&str>,
) -> Result<Uuid, Error> {
    let mut tx = conn.begin().await?;
    let site: Rules = sqlx::query_as("SELECT * FROM site_rules FOR SHARE")
        .fetch_one(&mut *tx)
        .await?;
    if site.maintenance {
        return Err(Error::Maintenance);
    }
    if site.registration == "closed" || (site.registration == "invite" && invite.is_none()) {
        return Err(Error::Forbidden);
    }
    let (invite_id, library, membership_days) = if let Some(code) = invite {
        let id: Uuid = sqlx::query_scalar(
            "SELECT invite_id FROM invitations WHERE token_hash=$1 FOR NO KEY UPDATE",
        )
        .bind(code)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::Credentials)?;
        let (library, days): (Option<Uuid>, Option<i32>) = sqlx::query_as(
            "UPDATE invitations SET uses=uses+1 WHERE invite_id=$1 AND revoked_at IS NULL
              AND expires_at>clock_timestamp() AND uses<max_uses RETURNING library_id,membership_days",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::Credentials)?;
        (Some(id), library, days)
    } else {
        (None, site.default_library, None)
    };
    let user = identity::create_user(&mut tx, username, hash, false).await?;
    if let Some(library) = library {
        sqlx::query("INSERT INTO library_grants(user_id,library_id,can_read) VALUES($1,$2,true)")
            .bind(user)
            .bind(library)
            .execute(&mut *tx)
            .await?;
    }
    audit(
        &mut tx,
        Some(user),
        Some(user),
        "account_joined",
        json!({"invite_id": invite_id, "library_id": library, "rules_version": site.version}),
    )
    .await?;
    if let Some(days) = membership_days {
        sqlx::query(
            "UPDATE users SET membership_expires_at=clock_timestamp()+make_interval(hours=>$2*24)
             WHERE user_id=$1",
        )
        .bind(user)
        .bind(days)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(address) = email {
        reader_email::register(&mut tx, user, address).await?;
    }
    tx.commit().await?;
    Ok(user)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invitation {
    pub library_id: Option<Uuid>,
    #[serde(default)]
    pub can_download: bool,
    pub uses: i32,
    pub hours: i32,
    pub quantity: i32,
    pub membership_days: Option<i32>,
}

pub async fn create_invites(
    conn: &mut PgConnection,
    actor: Uuid,
    input: Invitation,
) -> Result<Vec<Value>, Error> {
    let mut tx = conn.begin().await?;
    let cap = rules(&mut tx).await?.admin_batch;
    if input.quantity > cap {
        return Err(Error::Quota("admin_batch", cap.into(), 1));
    }
    if let Some(library) = input.library_id {
        require_library(&mut tx, library).await?;
    }
    let mut rows = Vec::new();
    for _ in 0..input.quantity {
        let code = identity::token()?;
        let (id, expiry): (Uuid, DateTime<Utc>) = sqlx::query_as(
            "INSERT INTO invitations(token_hash,created_by,expires_at,library_id,can_download,max_uses,membership_days)
             VALUES($1,$2,statement_timestamp()+make_interval(hours=>$3),$4,false,$5,$6) RETURNING invite_id,expires_at",
        ).bind(identity::digest(&code).as_slice()).bind(actor).bind(input.hours).bind(input.library_id)
            .bind(input.uses).bind(input.membership_days).fetch_one(&mut *tx).await?;
        audit(
            &mut tx,
            None,
            Some(actor),
            "invite_created",
            json!({"invite_id": id, "library_id": input.library_id, "max_uses": input.uses,
                "expires_at": expiry, "membership_days": input.membership_days}),
        )
        .await?;
        let mut issued = json!({"invite_id": id, "expires_at": expiry, "code": code});
        if let Some(days) = input.membership_days {
            issued["membership_days"] = json!(days);
        }
        rows.push(issued);
    }
    tx.commit().await?;
    Ok(rows)
}

pub async fn require_library(conn: &mut PgConnection, id: Uuid) -> Result<(), Error> {
    sqlx::query_scalar::<_, Uuid>("SELECT library_id FROM libraries WHERE library_id=$1")
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or(Error::Missing)?;
    Ok(())
}

pub async fn invalidate(
    conn: &mut PgConnection,
    user: Uuid,
    keep: Option<Uuid>,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE credential_families f SET revoked_at=clock_timestamp() FROM devices d
         WHERE f.device_id=d.device_id AND d.user_id=$1 AND f.revoked_at IS NULL
           AND ($2::uuid IS NULL OR d.device_id<>$2)",
    )
    .bind(user)
    .bind(keep)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE playback_sessions SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
         WHERE user_id=$1 AND NOT closed AND ($2::uuid IS NULL OR device_id<>$2)",
    ).bind(user).bind(keep).execute(&mut *conn).await?;
    sqlx::query(
        "DELETE FROM download_leases WHERE user_id=$1 AND ($2::uuid IS NULL OR device_id<>$2)",
    )
    .bind(user)
    .bind(keep)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn mint(
    conn: &mut PgConnection,
    user: Uuid,
    actor: Option<Uuid>,
    purpose: &str,
) -> Result<String, Error> {
    let mut tx = conn.begin().await?;
    lock_user(&mut tx, user).await?;
    let (operator, active): (bool, bool) = sqlx::query_as(
        "SELECT is_operator, disabled_at IS NULL AND erased_at IS NULL FROM users WHERE user_id=$1",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    if !active || (actor.is_some() && operator) || (purpose == "enrollment" && !operator) {
        return Err(Error::Forbidden);
    }
    sqlx::query("DELETE FROM account_tokens WHERE user_id=$1 AND purpose=$2")
        .bind(user)
        .bind(purpose)
        .execute(&mut *tx)
        .await?;
    let secret = store_token(
        &mut tx,
        user,
        purpose,
        if purpose == "enrollment" {
            "15 minutes"
        } else {
            "30 minutes"
        },
    )
    .await?;
    if purpose == "enrollment" {
        invalidate(&mut tx, user, None).await?;
        sqlx::query("UPDATE users SET totp_key=NULL,totp_step=-1 WHERE user_id=$1")
            .bind(user)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM account_tokens WHERE user_id=$1 AND purpose='recovery'")
            .bind(user)
            .execute(&mut *tx)
            .await?;
    }
    audit(
        &mut tx,
        Some(user),
        actor,
        if purpose == "enrollment" {
            "enrollment_issued"
        } else {
            "password_reset_issued"
        },
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(secret)
}

async fn store_token(
    conn: &mut PgConnection,
    user: Uuid,
    purpose: &str,
    lifetime: &str,
) -> Result<String, Error> {
    let secret = identity::token()?;
    sqlx::query("INSERT INTO account_tokens(token_hash,user_id,purpose,expires_at) VALUES($1,$2,$3,clock_timestamp()+$4::text::interval)")
        .bind(identity::digest(&secret).as_slice()).bind(user).bind(purpose).bind(lifetime).execute(conn).await?;
    Ok(secret)
}

pub async fn enroll(
    conn: &mut PgConnection,
    account: &Account,
    secret: &[u8],
    key: &mfa::Key,
) -> Result<Value, Error> {
    let mut tx = conn.begin().await?;
    let user = account.user_id;
    lock_user(&mut tx, user).await?;
    let operator: bool = sqlx::query_scalar(
        "SELECT is_operator FROM users WHERE user_id=$1 AND disabled_at IS NULL AND password_hash=$2",
    ).bind(user).bind(&account.password_hash).fetch_optional(&mut *tx).await?.ok_or(Error::Credentials)?;
    if !operator {
        return Err(Error::Credentials);
    }
    let consumed: String = sqlx::query_scalar(
        "DELETE FROM account_tokens WHERE user_id=$1 AND token_hash=$2 AND purpose IN ('enrollment','recovery')
           AND expires_at>clock_timestamp() RETURNING purpose",
    ).bind(user).bind(secret).fetch_optional(&mut *tx).await?.ok_or(Error::Credentials)?;
    let (seed, sealed) = key.enroll(user)?;
    sqlx::query("UPDATE users SET totp_key=$2,totp_step=-1 WHERE user_id=$1")
        .bind(user)
        .bind(sealed)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "DELETE FROM account_tokens WHERE user_id=$1 AND purpose IN ('enrollment','recovery')",
    )
    .bind(user)
    .execute(&mut *tx)
    .await?;
    let mut recovery = Vec::new();
    for _ in 0..8 {
        recovery.push(store_token(&mut tx, user, "recovery", "365 days").await?);
    }
    invalidate(&mut tx, user, None).await?;
    let retired_devices = sqlx::query(
        "UPDATE devices SET revoked_at=clock_timestamp() WHERE user_id=$1 AND revoked_at IS NULL",
    )
    .bind(user)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    audit(
        &mut tx,
        Some(user),
        Some(user),
        "second_factor_enrolled",
        json!({"recovered": consumed == "recovery", "retired_devices": retired_devices}),
    )
    .await?;
    tx.commit().await?;
    Ok(json!({"seed": seed, "recovery_codes": recovery, "period_seconds": 30, "digits": 6}))
}

// The caller holds the account transaction lock and has checked the session or reset subject.
pub async fn change_password(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user: Uuid,
    previous: Option<&str>,
    reset: Option<&[u8]>,
    hash: &str,
) -> Result<(), Error> {
    if let Some(reset) = reset {
        let used = sqlx::query(
            "DELETE FROM account_tokens WHERE user_id=$1 AND token_hash=$2 AND purpose='password'
             AND expires_at>clock_timestamp()",
        )
        .bind(user)
        .bind(reset)
        .execute(&mut **tx)
        .await?
        .rows_affected();
        if used != 1 {
            return Err(Error::Credentials);
        }
    }
    // A one-time reset can change the password during retention. Check the
    // deadline after taking the account lock, just as for code expiry.
    let changed = sqlx::query(
        "UPDATE users SET password_hash=$2 WHERE user_id=$1 AND disabled_at IS NULL AND erased_at IS NULL
           AND (is_operator OR membership_expires_at IS NULL OR
             membership_expires_at+CASE WHEN $4 THEN interval '168 hours' ELSE interval '0' END>clock_timestamp())
           AND ($3::text IS NULL OR password_hash=$3)",
    )
    .bind(user)
    .bind(hash)
    .bind(previous)
    .bind(reset.is_some())
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if changed != 1 {
        return Err(Error::Credentials);
    }
    sqlx::query("DELETE FROM account_tokens WHERE user_id=$1 AND purpose='password'")
        .bind(user)
        .execute(&mut **tx)
        .await?;
    invalidate(tx, user, None).await?;
    audit(
        tx,
        Some(user),
        if reset.is_none() { Some(user) } else { None },
        "password_changed",
        json!({"reset": reset.is_some()}),
    )
    .await?;
    Ok(())
}

pub async fn metrics_token(conn: &mut PgConnection) -> Result<String, Error> {
    let mut tx = conn.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(6064872030)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM metrics_credentials WHERE expires_at<=clock_timestamp()")
        .execute(&mut *tx)
        .await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM metrics_credentials")
        .fetch_one(&mut *tx)
        .await?;
    if count >= 16 {
        return Err(Error::Conflict);
    }
    let value = identity::token()?;
    sqlx::query("INSERT INTO metrics_credentials(token_hash,expires_at) VALUES($1,clock_timestamp()+interval '24 hours')")
        .bind(identity::digest(&value).as_slice()).execute(&mut *tx).await?;
    audit(&mut tx, None, None, "metrics_token_issued", json!({})).await?;
    tx.commit().await?;
    Ok(value)
}

pub async fn revoke_metrics(conn: &mut PgConnection) -> Result<(), Error> {
    let mut tx = conn.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(6064872030)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM metrics_credentials")
        .execute(&mut *tx)
        .await?;
    audit(&mut tx, None, None, "metrics_tokens_revoked", json!({})).await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn exports(
    runtime: crate::http::Runtime,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let mut ticks = tokio::time::interval(std::time::Duration::from_secs(2));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let pg = runtime.pg();
    let mut cleanup = 0;
    loop {
        tokio::select! {
            _ = stop.changed() => return Ok(()),
            _ = ticks.tick() => {}
        }
        let expiry = pg
            .measure("expire_membership", async {
                let mut conn = pg.acquire().await?;
                let erased: bool = sqlx::query_scalar("SELECT expire_membership_account()")
                    .fetch_one(&mut *conn)
                    .await?;
                Ok(erased)
            })
            .await;
        match expiry {
            Ok(true) => tracing::info!(event = "membership_account_erased"),
            Ok(false) => (),
            Err(error) => tracing::warn!(
                event = "membership_cleanup_failed",
                cause = error.category()
            ),
        }
        let result = async {
            let mut conn = pg.acquire().await?;
            sqlx::query("SELECT run_account_export()")
                .execute(&mut *conn)
                .await?;
            if cleanup == 0 {
                sqlx::query("SELECT expire_account_resources()")
                    .execute(&mut *conn)
                    .await?;
                if runtime.config().operations_retention {
                    let counts: Value = sqlx::query_scalar("SELECT expire_operations_resources()")
                        .fetch_one(&mut *conn)
                        .await?;
                    if counts.as_object().is_some_and(|counts| {
                        counts.values().any(|count| count.as_u64().unwrap_or(0) > 0)
                    }) {
                        tracing::info!(event="operations_retention_applied", counts=%counts);
                    }
                }
                sqlx::query("SELECT expire_catalog_batch_previews(),expire_user_presence()")
                    .execute(&mut *conn)
                    .await?;
            }
            Ok::<(), Error>(())
        }
        .await;
        cleanup = (cleanup + 1) % 30;
        if let Err(error) = result {
            tracing::debug!(
                event = "account_export_tick_failed",
                cause = error.category()
            );
        }
    }
}

pub async fn playback_admission(conn: &mut PgConnection, user: Uuid) -> Result<(), Error> {
    let (count, limit, maintenance): (i64, i32, bool) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM playback_sessions WHERE user_id=$1 AND NOT closed
            AND least(active_until,sync_deadline_at)>statement_timestamp()),playback_limit,maintenance FROM site_rules",
    ).bind(user).fetch_one(conn).await?;
    if maintenance {
        return Err(Error::Maintenance);
    }
    if count >= i64::from(limit) {
        return Err(Error::Quota("active_playback", limit.into(), 1));
    }
    Ok(())
}
