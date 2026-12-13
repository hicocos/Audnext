use chrono::{DateTime, Utc};
use rand::Rng;
use ring::hmac;
use serde::Serialize;
use sqlx::PgConnection;
use uuid::Uuid;

use super::Error;

mod delivery;
mod filter;
pub(crate) use delivery::run;
pub(crate) use filter::{EmailFilter, Policy};

const RESEND_SECONDS: u32 = 60;
const MAX_GUESSES: i32 = 5;

#[derive(Serialize, sqlx::FromRow)]
pub(crate) struct Status {
    email: Option<String>,
    pending_email: Option<String>,
    enabled: bool,
    delivery_available: bool,
}

pub(crate) async fn status(conn: &mut PgConnection, user: Uuid) -> Result<Status, Error> {
    Ok(sqlx::query_as(
        "SELECT e.email,e.pending_email,coalesce(e.enabled,false) AS enabled,
                coalesce(s.enabled,false) AS delivery_available
           FROM (VALUES ($1::uuid)) u(user_id)
           LEFT JOIN reader_email e USING (user_id)
           LEFT JOIN smtp_settings s ON s.singleton",
    )
    .bind(user)
    .fetch_one(conn)
    .await?)
}

pub(crate) async fn register(
    conn: &mut PgConnection,
    user: Uuid,
    address: &str,
    verified: bool,
) -> Result<(), Error> {
    if verified {
        sqlx::query(
            "INSERT INTO reader_email(user_id,enabled,email,binding_id,welcome_until)
             VALUES($1,true,$2,gen_random_uuid(),statement_timestamp()+interval '24 hours')",
        )
        .bind(user)
        .bind(address)
        .execute(&mut *conn)
        .await?;
        return enqueue_welcome(conn, user).await;
    }
    sqlx::query(
        "INSERT INTO reader_email(user_id,enabled,welcome_until)
         VALUES($1,true,statement_timestamp()+interval '24 hours')",
    )
    .bind(user)
    .execute(&mut *conn)
    .await?;
    issue(conn, user, address).await
}

// All self-service mutations hold the existing account row lock.
pub(crate) async fn update(
    conn: &mut PgConnection,
    user: Uuid,
    address: Option<&str>,
    enabled: bool,
) -> Result<Status, Error> {
    let before = status(conn, user).await?;
    sqlx::query(
        "INSERT INTO reader_email(user_id,enabled) VALUES($1,$2)
         ON CONFLICT (user_id) DO UPDATE SET enabled=excluded.enabled,
            binding_id=CASE WHEN reader_email.enabled AND NOT excluded.enabled AND reader_email.binding_id IS NOT NULL
                       THEN gen_random_uuid() ELSE reader_email.binding_id END",
    )
    .bind(user)
    .bind(enabled)
    .execute(&mut *conn)
    .await?;

    match address {
        None => {
            sqlx::query("UPDATE reader_email SET email=NULL,binding_id=NULL WHERE user_id=$1")
                .bind(user)
                .execute(&mut *conn)
                .await?;
            clear_challenge(conn, user).await?;
        }
        Some(address) if Some(address) == before.email.as_deref() => {
            clear_challenge(conn, user).await?;
        }
        Some(address) if Some(address) != before.pending_email.as_deref() => {
            Policy::lock(conn).await?.email_filter.check(address)?;
            issue(conn, user, address).await?;
        }
        Some(_) => (),
    }

    if !enabled || address.is_none() {
        cancel_membership_mail(conn, user).await?;
    } else {
        enqueue_welcome(conn, user).await?;
    }
    status(conn, user).await
}

pub(crate) async fn resend(conn: &mut PgConnection, user: Uuid) -> Result<(), Error> {
    let address: Option<String> =
        sqlx::query_scalar("SELECT pending_email FROM reader_email WHERE user_id=$1")
            .bind(user)
            .fetch_optional(&mut *conn)
            .await?
            .flatten();
    let address = address.ok_or(Error::Conflict)?;
    Policy::lock(conn).await?.email_filter.check(&address)?;
    issue(conn, user, &address).await
}

fn challenge_key(challenge: Uuid) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, challenge.as_bytes())
}

async fn issue(conn: &mut PgConnection, user: Uuid, address: &str) -> Result<(), Error> {
    let code = format!("{:06}", rand::rng().random_range(0..1_000_000));
    let challenge = Uuid::new_v4();
    let hash = hmac::sign(&challenge_key(challenge), code.as_bytes());
    let expiry: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE reader_email SET pending_email=$2,challenge_id=$3,challenge_hash=$4,
                challenge_expires_at=statement_timestamp()+interval '15 minutes',guesses=0,
                resend_after=statement_timestamp()+make_interval(secs=>$5)
         WHERE user_id=$1 AND resend_after<=statement_timestamp() RETURNING challenge_expires_at",
    )
    .bind(user)
    .bind(address)
    .bind(challenge)
    .bind(hash.as_ref())
    .bind(f64::from(RESEND_SECONDS))
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::Quota("email_verification_resend", 1, RESEND_SECONDS))?;
    discard_verification_mail(conn, user).await?;
    sqlx::query(
        "INSERT INTO reader_email_outbox(user_id,kind,event_key,binding_id,code,discard_at)
         VALUES($1,'verify',$2,$3,$4,$5)",
    )
    .bind(user)
    .bind(challenge.to_string())
    .bind(challenge)
    .bind(code)
    .bind(expiry)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Challenge {
    pending_email: String,
    challenge_id: Uuid,
    challenge_hash: Vec<u8>,
    guesses: i32,
}

pub(crate) async fn verify(conn: &mut PgConnection, user: Uuid, code: &str) -> Result<bool, Error> {
    let challenge: Option<Challenge> = sqlx::query_as(
        "SELECT pending_email,challenge_id,challenge_hash,guesses FROM reader_email
         WHERE user_id=$1 AND challenge_expires_at>statement_timestamp() AND guesses<$2",
    )
    .bind(user)
    .bind(MAX_GUESSES)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(challenge) = challenge else {
        return Ok(false);
    };
    Policy::lock(conn)
        .await?
        .email_filter
        .check(&challenge.pending_email)?;
    if hmac::verify(
        &challenge_key(challenge.challenge_id),
        code.as_bytes(),
        &challenge.challenge_hash,
    )
    .is_err()
    {
        sqlx::query("UPDATE reader_email SET guesses=guesses+1 WHERE user_id=$1")
            .bind(user)
            .execute(&mut *conn)
            .await?;
        if challenge.guesses + 1 == MAX_GUESSES {
            discard_verification_mail(conn, user).await?;
        }
        return Ok(false);
    }
    sqlx::query(
        "UPDATE reader_email SET email=pending_email,binding_id=challenge_id WHERE user_id=$1",
    )
    .bind(user)
    .execute(&mut *conn)
    .await?;
    clear_challenge(conn, user).await?;
    cancel_membership_mail(conn, user).await?;
    enqueue_welcome(conn, user).await?;
    Ok(true)
}

async fn clear_challenge(conn: &mut PgConnection, user: Uuid) -> Result<(), Error> {
    sqlx::query(
        "UPDATE reader_email SET pending_email=NULL,challenge_id=NULL,challenge_hash=NULL,
                challenge_expires_at=NULL,guesses=0 WHERE user_id=$1 AND pending_email IS NOT NULL",
    )
    .bind(user)
    .execute(&mut *conn)
    .await?;
    discard_verification_mail(conn, user).await
}

async fn discard_verification_mail(conn: &mut PgConnection, user: Uuid) -> Result<(), Error> {
    sqlx::query("DELETE FROM reader_email_outbox WHERE user_id=$1 AND kind='verify'")
        .bind(user)
        .execute(conn)
        .await?;
    Ok(())
}

async fn cancel_membership_mail(conn: &mut PgConnection, user: Uuid) -> Result<(), Error> {
    sqlx::query(
        "DELETE FROM reader_email_outbox WHERE user_id=$1 AND kind<>'verify' AND finished_at IS NULL",
    )
    .bind(user)
    .execute(conn)
    .await?;
    Ok(())
}

async fn enqueue_welcome(conn: &mut PgConnection, user: Uuid) -> Result<(), Error> {
    sqlx::query(
        "WITH welcomed AS (
            UPDATE reader_email SET welcome_until=NULL
             WHERE user_id=$1 AND enabled AND binding_id IS NOT NULL
               AND welcome_until>statement_timestamp()
            RETURNING user_id,binding_id
         )
         INSERT INTO reader_email_outbox(user_id,kind,event_key,binding_id,discard_at)
         SELECT user_id,'welcome','signup',binding_id,statement_timestamp()+interval '24 hours'
           FROM welcomed ON CONFLICT (user_id,kind,event_key) DO NOTHING",
    )
    .bind(user)
    .execute(conn)
    .await?;
    Ok(())
}

pub(crate) async fn enqueue_renewal(
    conn: &mut PgConnection,
    user: Uuid,
    expiry: DateTime<Utc>,
    days: i32,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO reader_email_outbox(user_id,kind,event_key,binding_id,membership_expires_at,days,discard_at)
         SELECT user_id,'renewed',extract(epoch FROM $2::timestamptz)::text,binding_id,$2,$3,
                statement_timestamp()+interval '24 hours'
           FROM reader_email WHERE user_id=$1 AND enabled AND binding_id IS NOT NULL
         ON CONFLICT (user_id,kind,event_key) DO NOTHING",
    )
    .bind(user)
    .bind(expiry)
    .bind(days)
    .execute(conn)
    .await?;
    Ok(())
}

pub(crate) async fn enqueue_feedback(
    conn: &mut PgConnection,
    user: Uuid,
    notice: Uuid,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO reader_email_outbox(user_id,kind,event_key,binding_id,discard_at)
         SELECT user_id,'feedback',$2::uuid::text,binding_id,statement_timestamp()+interval '24 hours'
           FROM reader_email JOIN users USING (user_id)
          WHERE user_id=$1 AND enabled AND binding_id IS NOT NULL
            AND NOT is_operator AND disabled_at IS NULL AND erased_at IS NULL
            AND (membership_expires_at IS NULL OR membership_expires_at+interval '168 hours'>statement_timestamp())
         ON CONFLICT (user_id,kind,event_key) DO NOTHING",
    )
    .bind(user)
    .bind(notice)
    .execute(conn)
    .await?;
    Ok(())
}
