use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::{Error, identity};

pub(crate) mod groups;
pub(crate) mod invites;
pub(crate) mod membership;
pub(crate) mod renewal;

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
    // Optional on writes so older clients can edit other settings. The
    // non-null site_rules column always supplies a boolean on reads.
    pub scanner_parse_subtitle: Option<bool>,
    pub default_group_id: Uuid,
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
            && !self.default_group_id.is_nil()
    }

    pub fn public(&self) -> Value {
        json!({"version": self.version, "name": self.name, "announcement": self.announcement,
            "help": self.help, "contact": self.contact, "registration": self.registration,
            "maintenance": self.maintenance, "web_playback": true})
    }
}

pub async fn rules(conn: &mut PgConnection) -> Result<Rules, Error> {
    Ok(sqlx::query_as("SELECT * FROM site_rules")
        .fetch_one(conn)
        .await?)
}

pub async fn update_rules(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    actor: Uuid,
    input: Rules,
    request_id: Option<Uuid>,
) -> Result<Rules, Error> {
    let previous: Value =
        sqlx::query_scalar("SELECT to_jsonb(s)-'singleton' FROM site_rules s FOR NO KEY UPDATE")
            .fetch_one(&mut **tx)
            .await?;
    groups::require_reader_group(
        tx,
        input.default_group_id,
        groups::Enrollment::RegistrationDefault,
    )
    .await?;
    let result: Rules = sqlx::query_as(
        "UPDATE site_rules SET version=version+1,name=$2,announcement=$3,help=$4,contact=$5,registration=$6,
           maintenance=$7,default_group_id=$8,scanner_parse_subtitle=coalesce($9,scanner_parse_subtitle)
           WHERE version=$1 RETURNING *",
    ).bind(input.version).bind(input.name).bind(input.announcement).bind(input.help).bind(input.contact)
        .bind(input.registration).bind(input.maintenance).bind(input.default_group_id).bind(input.scanner_parse_subtitle)
        .fetch_optional(&mut **tx).await?.ok_or(Error::Conflict)?;
    audit(
        tx,
        None,
        Some(actor),
        "site_rules_updated",
        json!({"before": previous, "after": result, "request_id":request_id}),
    )
    .await?;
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

#[derive(sqlx::FromRow)]
pub(crate) struct LockedAccount {
    pub operator: bool,
    pub disabled: bool,
    pub erased: bool,
}

/// Evaluate administrator actions against the row we actually locked.
pub(crate) async fn lock_account(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user: Uuid,
) -> Result<LockedAccount, Error> {
    sqlx::query_as(
        "SELECT is_operator AS operator,disabled_at IS NOT NULL AS disabled,erased_at IS NOT NULL AS erased
         FROM users WHERE user_id=$1 FOR NO KEY UPDATE",
    )
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Missing)
}

pub async fn auth_budget(
    conn: &mut PgConnection,
    lane: &str,
    identity: &str,
) -> Result<i32, Error> {
    let digest = identity::digest(&identity.to_lowercase());
    let bucket = i32::from(u16::from_be_bytes([digest[0], digest[1]]));
    let limits = match lane {
        "login" => [20, 600],
        "invite" => [30, 240],
        "signup_email" => [4, 30],
        "join" | "recover" => [10, 120],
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
    Ok(attempts)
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

pub async fn mint_password_reset(
    conn: &mut PgConnection,
    user: Uuid,
    actor: Option<Uuid>,
) -> Result<String, Error> {
    let mut tx = conn.begin().await?;
    let secret = mint_password_reset_in(&mut tx, user, actor).await?;
    tx.commit().await?;
    Ok(secret)
}

pub(crate) async fn mint_password_reset_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user: Uuid,
    actor: Option<Uuid>,
) -> Result<String, Error> {
    let account = lock_account(tx, user).await?;
    if account.disabled || account.erased || (actor.is_some() && account.operator) {
        return Err(Error::Forbidden);
    }
    sqlx::query("DELETE FROM account_tokens WHERE user_id=$1 AND purpose='password'")
        .bind(user)
        .execute(&mut **tx)
        .await?;
    let secret = identity::token()?;
    sqlx::query(
        "INSERT INTO account_tokens(token_hash,user_id,purpose,expires_at)
         VALUES($1,$2,'password',clock_timestamp()+interval '30 minutes')",
    )
    .bind(identity::digest(&secret).as_slice())
    .bind(user)
    .execute(&mut **tx)
    .await?;
    audit(tx, Some(user), actor, "password_reset_issued", json!({})).await?;
    Ok(secret)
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
        if !runtime.worker_database_ready() {
            continue;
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
                sqlx::query("SELECT expire_account_resources(),expire_routine_events()")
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
            AND least(active_until,sync_deadline_at)>statement_timestamp()),playback_limit,maintenance FROM account_limits($1) CROSS JOIN site_rules",
    ).bind(user).fetch_one(conn).await?;
    if maintenance {
        return Err(Error::Maintenance);
    }
    if count >= i64::from(limit) {
        return Err(Error::Quota("active_playback", limit.into(), 1));
    }
    Ok(())
}
