// Registration precedes the reader account, so it cannot use the per-user
// change-of-address challenge. Do not persist the submitted address or code.
use rand::Rng;
use ring::hmac;
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::{Error, JoinError, grant, identity, reader_email, registration};

pub(crate) struct Email<'a> {
    pub address: Option<&'a str>,
    pub code: Option<&'a str>,
    pub key: &'a hmac::Key,
}

fn address_key(address: &str) -> [u8; 32] {
    identity::digest(&address.to_lowercase())
}

fn message(id: Uuid, address: &str, code: &str) -> Vec<u8> {
    format!("audnext:signup:v1:{id}:{address}:{code}").into_bytes()
}

pub(crate) async fn prepare(
    conn: &mut PgConnection,
    address: &str,
    invite: Option<&[u8]>,
    key: &hmac::Key,
) -> Result<(Uuid, crate::mail_templates::Rendered), JoinError> {
    let mut tx = conn.begin().await?;
    let site = sqlx::query_as("SELECT * FROM site_rules FOR SHARE")
        .fetch_one(&mut *tx)
        .await?;
    registration(&site, invite.is_some())?;
    let policy = reader_email::Policy::lock(&mut tx).await?;
    if !policy.registration_email_required {
        return Err(JoinError::EmailDisabled);
    }
    if let Some(digest) = invite {
        grant(&mut tx, digest).await?;
    }
    policy.email_filter.check(address)?;
    let id = Uuid::new_v4();
    let code = format!("{:06}", rand::rng().random_range(0..1_000_000));
    let hash = hmac::sign(key, &message(id, address, &code));
    sqlx::query(
        "DELETE FROM registration_codes WHERE address_key IN (
        SELECT address_key FROM registration_codes WHERE valid_until<=statement_timestamp()
        ORDER BY valid_until LIMIT 256 FOR UPDATE SKIP LOCKED)",
    )
    .execute(&mut *tx)
    .await?;
    let changed=sqlx::query(
        "INSERT INTO registration_codes(address_key,challenge_id,code_hash,resend_at,valid_until)
         VALUES($1,$2,$3,statement_timestamp()+interval '60 seconds',statement_timestamp()+interval '15 minutes')
         ON CONFLICT(address_key) DO UPDATE SET challenge_id=excluded.challenge_id,code_hash=excluded.code_hash,
            attempts=0,resend_at=excluded.resend_at,valid_until=excluded.valid_until
         WHERE registration_codes.resend_at<=statement_timestamp()",
    ).bind(address_key(address).as_slice()).bind(id).bind(hash.as_ref())
        .execute(&mut *tx).await?;
    if changed.rows_affected() == 0 {
        let delay: i32 = sqlx::query_scalar(
            "SELECT GREATEST(1,ceil(extract(epoch FROM resend_at-clock_timestamp()))::int)
             FROM registration_codes WHERE address_key=$1",
        )
        .bind(address_key(address).as_slice())
        .fetch_one(&mut *tx)
        .await?;
        return Err(Error::Quota("email_verification_resend", 1, delay as u32).into());
    }
    let mail =
        crate::mail_templates::render(&mut *tx, "signup", &[("code".to_owned(), code)].into())
            .await?;
    tx.commit().await?;
    Ok((id, mail))
}

pub(crate) async fn discard(conn: &mut PgConnection, address: &str, id: Uuid) -> Result<(), Error> {
    sqlx::query("DELETE FROM registration_codes WHERE address_key=$1 AND challenge_id=$2")
        .bind(address_key(address).as_slice())
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

// The caller commits failed attempts alone. On success, deleting the code
// participates in the same transaction as the invite, account and email binding.
pub(super) async fn verify(conn: &mut PgConnection, input: &Email<'_>) -> Result<bool, JoinError> {
    let (Some(address), Some(code)) = (input.address, input.code) else {
        return Err(JoinError::EmailRequired);
    };
    if code.len() != 6 || !code.bytes().all(|n| n.is_ascii_digit()) {
        return Err(JoinError::EmailInvalid);
    }
    let row: Option<(Uuid, Vec<u8>)> = sqlx::query_as(
        "SELECT challenge_id,code_hash FROM registration_codes WHERE address_key=$1
           AND valid_until>clock_timestamp() AND attempts<5 FOR UPDATE",
    )
    .bind(address_key(address).as_slice())
    .fetch_optional(&mut *conn)
    .await?;
    let Some((id, digest)) = row else {
        return Err(JoinError::EmailInvalid);
    };
    if hmac::verify(input.key, &message(id, address, code), &digest).is_err() {
        sqlx::query("UPDATE registration_codes SET attempts=attempts+1 WHERE address_key=$1")
            .bind(address_key(address).as_slice())
            .execute(&mut *conn)
            .await?;
        return Ok(false);
    }
    discard(conn, address, id).await?;
    Ok(true)
}
