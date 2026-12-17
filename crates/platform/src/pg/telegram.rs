//! An enabled policy requires a verified private chat. Possession of a chat
//! does not authenticate an existing account. Login still verifies the reader's
//! ordinary password and CAPTCHA before consuming a binding credential.
use super::{Error, accounts};
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(crate) enum Proof {
    Code([u8; 32]),
    Ticket { hash: [u8; 32], peer: Option<i64> },
}

#[derive(sqlx::FromRow)]
pub(crate) struct Draft {
    pub flow_id: Uuid,
    pub chat_id: i64,
    pub stage: String,
    pub invite_hash: Option<Vec<u8>>,
    pub username: Option<String>,
    pub expires_at: DateTime<Utc>,
}

// Take a policy lock before creating a user, binding a reader or issuing a
// session. A concurrent enable/disable cannot slip through a preflight check.
pub(crate) async fn policy(conn: &mut PgConnection, lock: bool) -> Result<Option<i64>, Error> {
    let sql = if lock {
        "SELECT CASE WHEN enabled THEN bot_id END FROM telegram_settings WHERE singleton FOR SHARE"
    } else {
        "SELECT CASE WHEN enabled THEN bot_id END FROM telegram_settings WHERE singleton"
    };
    Ok(sqlx::query_scalar(sql).fetch_one(conn).await?)
}

pub(crate) async fn find(
    conn: &mut PgConnection,
    bot: i64,
    proof: Proof,
    lock: bool,
) -> Result<Draft, Error> {
    let (field, hash, peer) = match proof {
        Proof::Code(hash) => ("code_hash", hash, None),
        Proof::Ticket { hash, peer } => ("ticket_hash", hash, peer),
    };
    let locking = if lock { "FOR UPDATE" } else { "" };
    let row: Draft = sqlx::query_as(&format!(
        "SELECT flow_id,chat_id,stage,invite_hash,username,expires_at FROM telegram_registrations
         WHERE bot_id=$1 AND {field}=$2 AND user_id IS NULL AND expires_at>clock_timestamp() {locking}"
    )).bind(bot).bind(hash.as_slice()).fetch_optional(conn).await?.ok_or(Error::TelegramExpired)?;
    if peer.is_some_and(|id| id != row.chat_id) {
        return Err(Error::TelegramExpired);
    }
    Ok(row)
}

impl Draft {
    pub(crate) fn invitation<'a>(
        &'a self,
        supplied: Option<&'a [u8]>,
    ) -> Result<Option<&'a [u8]>, Error> {
        match (self.invite_hash.as_deref(), supplied) {
            (Some(saved), Some(raw)) if saved != raw => Err(Error::TelegramExpired),
            (saved, raw) => Ok(saved.or(raw)),
        }
    }
}

pub(crate) async fn registration(
    conn: &mut PgConnection,
    proof: Option<Proof>,
    username: Option<&str>,
    lock: bool,
) -> Result<Option<Draft>, Error> {
    let (bot, proof) = match (policy(conn, lock).await?, proof) {
        (None, None) => return Ok(None),
        (None, Some(_)) => return Err(Error::TelegramExpired),
        (Some(_), None) => return Err(Error::TelegramRequired),
        (Some(bot), Some(proof)) => (bot, proof),
    };
    let row = find(conn, bot, proof, lock).await?;
    // A code copied from the bot can be used with the regular registration
    // form. A registration ticket must match the saved username.
    if matches!(proof, Proof::Ticket { .. }) && row.stage != "password"
        || matches!((username,row.username.as_deref()), (Some(wanted),Some(saved)) if wanted != saved)
    {
        return Err(Error::TelegramExpired);
    }
    Ok(Some(row))
}

pub(crate) async fn finish(
    conn: &mut PgConnection,
    draft: &Draft,
    user: Uuid,
    new: bool,
) -> Result<(), Error> {
    // The caller holds both the policy lock and the chat's row lock. Issue a
    // receipt only when the user, invitation and binding all commit together.
    let change = sqlx::query(
        "UPDATE telegram_registrations SET stage='complete', user_id=$1,
            username=NULL, ticket_hash=NULL, code_hash=NULL, invite_hash=NULL,
            registered_at=clock_timestamp(), created_here=$2, notify_after=clock_timestamp(),
            notify_attempts=0, expires_at=clock_timestamp()+interval '15 minutes',
            community_verified_at=CASE WHEN enforce THEN clock_timestamp() END,
            community_checked_at=CASE WHEN enforce THEN clock_timestamp() END,
            community_next_at=CASE WHEN enforce THEN clock_timestamp()+interval '10 minutes' END
         FROM (SELECT enabled AND (community#>>'{channel,enabled}'='true' OR community#>>'{group,enabled}'='true')
             AS enforce FROM telegram_settings WHERE singleton) gate
         WHERE flow_id=$3 AND user_id IS NULL AND expires_at>clock_timestamp()",
    )
    .bind(user)
    .bind(new)
    .bind(draft.flow_id)
    .execute(&mut *conn)
    .await;
    let change = match change {
        Err(sqlx::Error::Database(err)) if err.is_unique_violation() => {
            return Err(Error::TelegramBound);
        }
        other => other?,
    };
    if change.rows_affected() != 1 {
        return Err(Error::TelegramExpired);
    }
    accounts::audit(
        conn,
        Some(user),
        Some(user),
        "telegram_bound",
        json!({"registration":new}),
    )
    .await?;
    Ok(())
}

pub(crate) async fn bind_login(
    conn: &mut PgConnection,
    bot: Option<i64>,
    user: Uuid,
    proof: Option<Proof>,
) -> Result<bool, Error> {
    let Some(bot) = bot else {
        return if proof.is_some() {
            Err(Error::TelegramExpired)
        } else {
            Ok(false)
        };
    };
    let frozen: Option<bool> = sqlx::query_scalar(
        "SELECT community_frozen_at IS NOT NULL FROM telegram_registrations WHERE bot_id=$1 AND user_id=$2",
    )
    .bind(bot)
    .bind(user)
    .fetch_optional(&mut *conn)
    .await?;
    if frozen == Some(true) {
        return Err(Error::TelegramCommunity);
    }
    match (frozen.is_some(), proof) {
        (true, None) => Ok(false),
        (true, Some(_)) => Err(Error::TelegramBound),
        (false, None) => Err(Error::TelegramRequired),
        (false, Some(token)) => {
            let draft = find(conn, bot, token, true).await?;
            if draft.stage != "bind" {
                return Err(Error::TelegramExpired);
            }
            finish(conn, &draft, user, false).await?;
            Ok(true)
        }
    }
}

/// Both entry points lock the account and the active bot policy first.
pub(crate) async fn subscription(
    conn: &mut PgConnection,
    user: Uuid,
    flow: Uuid,
    enabled: bool,
) -> Result<(), Error> {
    let changed = sqlx::query(
        "UPDATE telegram_registrations SET expiry_opt_in=$1
            WHERE flow_id=$2 AND user_id=$3 AND expiry_opt_in<>$1",
    )
    .bind(enabled)
    .bind(flow)
    .bind(user)
    .execute(&mut *conn)
    .await?;
    if changed.rows_affected() > 0 {
        accounts::audit(
            conn,
            Some(user),
            Some(user),
            "telegram_expiry_subscription",
            json!({"enabled":enabled}),
        )
        .await?;
    }
    Ok(())
}
