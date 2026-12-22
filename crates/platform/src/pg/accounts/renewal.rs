//! A reader can preview and redeem the same R- code on the website or in
//! Telegram. Both channels lock the account first and spend a use in the same
//! transaction as the membership change and its receipt.
use super::{Error, audit, identity, invalidate, lock_user, membership};
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

#[derive(Debug)]
pub(crate) enum Failure {
    Invalid,
    Unavailable,
    Limit,
    Stale,
    Permanent,
    Store(Error),
}
impl From<Error> for Failure {
    fn from(err: Error) -> Self {
        Self::Store(err)
    }
}
impl From<sqlx::Error> for Failure {
    fn from(err: sqlx::Error) -> Self {
        Self::Store(err.into())
    }
}
impl Failure {
    pub(crate) fn message(&self) -> &'static str {
        match self {
            Self::Invalid => "请输入 R- 开头的续期码，注册邀请码不能用于续期",
            Self::Unavailable => "续期码无效、已使用完、已过期或不适用于当前账号",
            Self::Limit => "当前账号已达到这张续期码的使用次数上限",
            Self::Stale => "确认已过期、已使用或会员期限发生变化，请重新预览",
            Self::Permanent => "长期会员无需续期，未使用续期码",
            Self::Store(_) => "暂时无法续期",
        }
    }
}

#[derive(sqlx::FromRow)]
struct Code {
    voucher_id: Uuid,
    revision: i64,
    days: Option<i32>,
    expires_at: Option<DateTime<Utc>>,
    per_user_limit: i32,
    max_uses: i32,
    uses: i32,
}

#[derive(Serialize)]
pub(crate) struct Preview {
    pub preview_id: Uuid,
    pub valid_until: DateTime<Utc>,
    pub days: Option<i32>,
    pub previous_expiry: DateTime<Utc>,
    pub membership_expires_at: Option<DateTime<Utc>>,
}
#[derive(sqlx::FromRow, Serialize)]
pub(crate) struct Receipt {
    pub days: Option<i32>,
    pub previous_expiry: Option<DateTime<Utc>>,
    pub membership_expires_at: Option<DateTime<Utc>>,
    pub redeemed_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct Selection {
    voucher_id: Uuid,
    previous_expiry: DateTime<Utc>,
    revision: i64,
}

#[derive(Clone, Copy)]
pub(crate) enum Channel {
    Website,
    Telegram(Uuid),
}

async fn eligible(
    conn: &mut PgConnection,
    user: Uuid,
    password: Option<&str>,
) -> Result<Option<DateTime<Utc>>, Failure> {
    lock_user(conn, user).await?;
    let (expiry,allowed,maintenance):(Option<DateTime<Utc>>,bool,bool)=sqlx::query_as(
        "SELECT u.membership_expires_at,telegram_access_allowed(u.user_id),s.maintenance
         FROM users u CROSS JOIN site_rules s WHERE u.user_id=$1 AND NOT u.is_operator
           AND u.disabled_at IS NULL AND u.erased_at IS NULL
           AND ($2::text IS NULL OR u.password_hash=$2)
           AND (u.membership_expires_at IS NULL OR u.membership_expires_at+interval '168 hours'>clock_timestamp())
         FOR SHARE OF s"
    ).bind(user).bind(password).fetch_optional(conn).await?.ok_or(Error::Credentials)?;
    if maintenance {
        return Err(Error::Maintenance.into());
    }
    if !allowed {
        return Err(Error::Forbidden.into());
    }
    Ok(expiry)
}

async fn check_limit(conn: &mut PgConnection, user: Uuid, code: &Code) -> Result<(), Failure> {
    if code.uses >= code.max_uses {
        return Err(Failure::Unavailable);
    }
    if code.uses > 0 {
        let prior: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM renewal_redemptions WHERE voucher_id=$1 AND user_id=$2",
        )
        .bind(code.voucher_id)
        .bind(user)
        .fetch_one(conn)
        .await?;
        if prior >= i64::from(code.per_user_limit) {
            return Err(Failure::Limit);
        }
    }
    Ok(())
}

const CODE:&str="SELECT v.voucher_id,v.days,v.expires_at,v.revision,
        b.per_user_limit,v.uses,v.max_uses FROM renewal_codes v JOIN invite_batches b USING(batch_id)
        WHERE b.kind='renewal' AND (b.target_user_id IS NULL OR b.target_user_id=$1)
          AND v.disabled_at IS NULL AND v.revoked_at IS NULL AND v.removed_at IS NULL
          AND (v.expires_at IS NULL OR v.expires_at>clock_timestamp())";

pub(crate) async fn preview(
    conn: &mut PgConnection,
    user: Uuid,
    password: Option<&str>,
    channel: Channel,
    raw: &str,
) -> Result<Preview, Failure> {
    let hash = identity::renewal_digest(raw).ok_or(Failure::Invalid)?;
    let previous_expiry = eligible(conn, user, password)
        .await?
        .ok_or(Failure::Permanent)?;
    let code: Code = sqlx::query_as(&format!("{CODE} AND v.token_hash=$2"))
        .bind(user)
        .bind(hash.as_slice())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(Failure::Unavailable)?;
    check_limit(conn, user, &code).await?;
    let now = Utc::now();
    let limit = now + Duration::minutes(5);
    let valid_until = code.expires_at.map_or(limit, |end| end.min(limit));
    let preview_id = Uuid::new_v4();
    match channel {
        Channel::Website => {
            sqlx::query("DELETE FROM renewal_previews WHERE user_id=$1")
                .bind(user)
                .execute(&mut *conn)
                .await?;
            sqlx::query("INSERT INTO renewal_previews(user_id,preview_id,voucher_id,previous_expiry,revision,valid_until)
                VALUES($1,$2,$3,$4,$5,$6)")
                .bind(user).bind(preview_id).bind(code.voucher_id).bind(previous_expiry).bind(code.revision)
                .bind(valid_until).execute(conn).await?;
        }
        Channel::Telegram(flow) => {
            sqlx::query("DELETE FROM telegram_inputs WHERE flow_id=$1")
                .bind(flow)
                .execute(&mut *conn)
                .await?;
            sqlx::query("INSERT INTO telegram_inputs(flow_id,prompt_id,kind,voucher_id,previous_expiry,voucher_revision,valid_until)
                VALUES($1,$2,'redeem',$3,$4,$5,$6)")
                .bind(flow).bind(preview_id).bind(code.voucher_id).bind(previous_expiry).bind(code.revision)
                .bind(valid_until).execute(conn).await?;
        }
    }
    Ok(Preview {
        preview_id,
        valid_until,
        previous_expiry,
        days: code.days,
        membership_expires_at: code
            .days
            .map(|days| previous_expiry.max(now) + Duration::days(i64::from(days))),
    })
}

pub(crate) async fn confirm(
    conn: &mut PgConnection,
    user: Uuid,
    password: Option<&str>,
    channel: Channel,
    preview: Uuid,
    request_id: Option<Uuid>,
) -> Result<Receipt, Failure> {
    let current = eligible(conn, user, password).await?;
    let selection:Selection=match channel {
        Channel::Website=>{
            // Return the original receipt when the response was lost. Never
            // let an operation identifier authorize a different account.
            if let Some(receipt)=sqlx::query_as::<_,Receipt>(
                "SELECT v.days,r.previous_expiry,r.membership_expires_at,r.redeemed_at
                 FROM renewal_redemptions r JOIN renewal_codes v USING(voucher_id)
                 WHERE r.redemption_id=$1 AND r.user_id=$2 AND r.source='web'"
            ).bind(preview).bind(user).fetch_optional(&mut *conn).await?{return Ok(receipt)}
            sqlx::query_as("DELETE FROM renewal_previews WHERE user_id=$1 AND preview_id=$2 AND valid_until>clock_timestamp()
                RETURNING voucher_id,previous_expiry,revision")
                .bind(user).bind(preview).fetch_optional(&mut *conn).await?
        }
        Channel::Telegram(flow)=>sqlx::query_as(
            "DELETE FROM telegram_inputs WHERE flow_id=$1 AND prompt_id=$2 AND kind='redeem' AND valid_until>clock_timestamp()
             RETURNING voucher_id,previous_expiry,voucher_revision AS revision"
        ).bind(flow).bind(preview).fetch_optional(&mut *conn).await?,
    }.ok_or(Failure::Stale)?;
    if current != Some(selection.previous_expiry) {
        return Err(Failure::Stale);
    }
    let code: Code = sqlx::query_as(&format!(
        "{CODE} AND v.voucher_id=$2 FOR NO KEY UPDATE OF v"
    ))
    .bind(user)
    .bind(selection.voucher_id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Failure::Unavailable)?;
    if code.revision != selection.revision {
        return Err(Failure::Stale);
    }
    check_limit(conn, user, &code).await?;
    let spent=sqlx::query("UPDATE renewal_codes SET uses=uses+1,
        redeemed_at=CASE WHEN uses+1=max_uses THEN clock_timestamp() END
        WHERE voucher_id=$1 AND uses<max_uses AND (expires_at IS NULL OR expires_at>clock_timestamp())
          AND $2::timestamptz+interval '168 hours'>clock_timestamp()")
        .bind(code.voucher_id).bind(selection.previous_expiry).execute(&mut *conn).await?;
    if spent.rows_affected() != 1 {
        return Err(Failure::Unavailable);
    }
    // After consumption, only storage failures may return. Callers must roll
    // back the whole operation in that case, including the code counter.
    let expiry = if let Some(days) = code.days {
        let op = membership::Operation {
            user,
            actor: user,
            key: preview,
            request_id,
            change: membership::Change::Voucher { days },
        };
        let receipt = membership::apply(conn, op, password)
            .await
            .map_err(|e| match e {
                membership::ApplyError::Store(err) => err,
                _ => Error::Conflict,
            })?;
        Some(receipt.membership_expires_at.ok_or(Error::Schema)?)
    } else {
        let expired:bool=sqlx::query_scalar(
            "UPDATE users SET membership_expires_at=NULL
             WHERE user_id=$1 AND membership_expires_at=$2 AND membership_expires_at+interval '168 hours'>clock_timestamp()
             RETURNING $2::timestamptz<=clock_timestamp()"
        ).bind(user).bind(selection.previous_expiry).fetch_optional(&mut *conn).await?.ok_or(Error::Conflict)?;
        if expired {
            invalidate(conn, user, None).await?
        }
        sqlx::query(
            "UPDATE telegram_registrations SET auto_renew_limit=NULL,auto_renew_after=NULL
                     WHERE user_id=$1 AND auto_renew_limit IS NOT NULL",
        )
        .bind(user)
        .execute(&mut *conn)
        .await?;
        None
    };
    let source = match channel {
        Channel::Website => "web",
        Channel::Telegram(_) => "telegram",
    };
    let redeemed_at = sqlx::query_scalar(
        "INSERT INTO renewal_redemptions
        (redemption_id,voucher_id,user_id,source,previous_expiry,membership_expires_at)
        VALUES($1,$2,$3,$4,$5,$6) RETURNING redeemed_at",
    )
    .bind(preview)
    .bind(code.voucher_id)
    .bind(user)
    .bind(source)
    .bind(selection.previous_expiry)
    .bind(expiry)
    .fetch_one(&mut *conn)
    .await?;
    audit(
        conn,
        Some(user),
        Some(user),
        "renewal_code_redeemed",
        json!({"voucher_id":code.voucher_id,
        "source":source,"days":code.days,"membership_expires_at":expiry,"request_id":request_id}),
    )
    .await?;
    Ok(Receipt {
        previous_expiry: current,
        membership_expires_at: expiry,
        days: code.days,
        redeemed_at,
    })
}

#[cfg(test)]
mod tests;
