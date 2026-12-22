//! Web-only operator actions. A broadcast must be previewed by the same
//! operator and confirmed against the current audience and revision.
use super::*;

use crate::http::{
    accounts::{admin, lock_admin_write},
    auth::Api,
    input::typed_input,
};
use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
};
use pg::accounts;
use sqlx::{Connection, PgConnection};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Issue { days: i32, valid_days: i32 },
    Revoke { voucher_id: Uuid },
    Preview { audience: String, body: String },
    Confirm { broadcast_id: Uuid, recipients: i64 },
    Retry { delivery_id: Uuid },
}

const AUDIENCE: &str = "
    SELECT b.flow_id FROM telegram_registrations b JOIN users u USING(user_id)
    JOIN telegram_settings t USING(bot_id)
    WHERE t.running AND b.announcements AND b.community_frozen_at IS NULL AND b.community_grace_until IS NULL AND NOT u.is_operator
      AND u.disabled_at IS NULL AND u.erased_at IS NULL
      AND (u.membership_expires_at IS NULL OR u.membership_expires_at>now())
      AND CASE $1::text
        WHEN 'active' THEN true
        WHEN 'permanent' THEN u.membership_expires_at IS NULL
        WHEN 'expiring' THEN u.membership_expires_at<=now()+interval '7 days'
        ELSE false END";

// A count alone would accept a different audience of the same size.
// Only a digest of the ordered binding UUIDs is persisted during preview.
const AUDIENCE_DIGEST: &str =
    "sha256(coalesce(string_agg(uuid_send(flow_id),''::bytea ORDER BY flow_id),''::bytea))";

const CHANGED: Problem = Problem::Domain(
    StatusCode::CONFLICT,
    "TELEGRAM_PREVIEW_CHANGED",
    "预览已过期、收件人已变更或已发送，请重新预览",
);

pub(super) async fn read(
    State(api): State<Api>,
    headers: HeaderMap,
) -> Result<Json<Value>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let data:Value=sqlx::query_scalar(
        "SELECT jsonb_build_object(
          'operators',(SELECT count(*) FROM telegram_operators o JOIN telegram_registrations b USING(flow_id)
                       JOIN users u USING(user_id) WHERE u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL),
          'open_requests',(SELECT count(*) FROM feedback WHERE category='request' AND status<>'resolved' AND admin_hidden_revision IS DISTINCT FROM revision),
          'subscribers',(SELECT count(*) FROM telegram_registrations WHERE announcements),
          'auto_renewals',(SELECT count(*) FROM telegram_registrations WHERE auto_renew_limit IS NOT NULL),
          'vouchers',coalesce((SELECT jsonb_agg(to_jsonb(v)) FROM (
             SELECT voucher_id,days,created_at,expires_at,redeemed_at,revoked_at FROM renewal_codes
             WHERE removed_at IS NULL AND days IS NOT NULL AND expires_at IS NOT NULL AND max_uses=1 AND disabled_at IS NULL
             ORDER BY created_at DESC LIMIT 20) v),'[]'),
          'broadcasts',coalesce((SELECT jsonb_agg(to_jsonb(c)) FROM (
             SELECT b.broadcast_id,b.audience,b.recipients,b.confirmed_at,left(b.body,120) AS message,
               count(*) FILTER(WHERE q.state='sent') AS sent, count(*) FILTER(WHERE q.state='failed') AS failed,
               count(*) FILTER(WHERE q.state='skipped') AS skipped
             FROM telegram_broadcasts b LEFT JOIN telegram_outbox q USING(broadcast_id)
             WHERE b.confirmed_at IS NOT NULL GROUP BY b.broadcast_id ORDER BY b.confirmed_at DESC LIMIT 10) c),'[]'),
          'queue',(SELECT jsonb_build_object('pending',count(*) FILTER(WHERE state IN ('queued','sending')),
                   'sent',count(*) FILTER(WHERE state='sent'),'failed',count(*) FILTER(WHERE state='failed'),
                   'skipped',count(*) FILTER(WHERE state='skipped')) FROM telegram_outbox),
          'failures',coalesce((SELECT jsonb_agg(to_jsonb(f)) FROM (
             SELECT delivery_id,kind,error_code,attempts,created_at FROM telegram_outbox
             WHERE state='failed' ORDER BY created_at DESC LIMIT 15) f),'[]')
        )"
    ).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(data))
}

pub(super) async fn issue(
    conn: &mut PgConnection,
    user: Uuid,
    days: i32,
    valid: i32,
    key: &hmac::Key,
) -> Result<Value, Problem> {
    if !(1..=3650).contains(&days) || !(1..=365).contains(&valid) {
        return Err(Problem::InvalidFields);
    }
    // Compatibility for older admin pages. New clients manage codes from
    // /admin/codes, independently of the bot and its private-chat switch.
    let id = Uuid::new_v4();
    let code = pg::identity::renewal_code(key, id);
    let hash = pg::identity::renewal_digest(&code).ok_or(pg::Error::Schema)?;
    let data:Value=sqlx::query_scalar(
        "WITH batch AS (
             INSERT INTO invite_batches(batch_id,created_by,note,quantity,generated,membership_days,kind,redeem_until)
             VALUES($1,$2,'Telegram 续期码',1,1,$4,'renewal',now()+make_interval(days=>$5))
             RETURNING redeem_until
         ) INSERT INTO renewal_codes(voucher_id,batch_id,created_by,token_hash,days,expires_at)
         SELECT $1,$1,$2,$3,$4,redeem_until FROM batch
         RETURNING jsonb_build_object('voucher_id',voucher_id,'days',days,'expires_at',expires_at)"
    ).bind(id).bind(user).bind(hash.as_slice()).bind(days).bind(valid).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
    accounts::audit(
        conn,
        None,
        Some(user),
        "telegram_voucher_created",
        data.clone(),
    )
    .await?;
    Ok(json!({"voucher":data,"code":code}))
}

pub(super) async fn preview(
    conn: &mut PgConnection,
    user: Uuid,
    revision: i64,
    audience: &str,
    body: &str,
) -> Result<Value, Problem> {
    if !matches!(audience, "active" | "permanent" | "expiring") || !menu::clean(body, 1500, true) {
        return Err(Problem::InvalidFields);
    }
    let query=format!("WITH audience AS ({AUDIENCE})
        INSERT INTO telegram_broadcasts(actor,audience,body,revision,recipients,audience_digest)
        SELECT $2,$1,$3,$4,count(*),{AUDIENCE_DIGEST} FROM audience
        RETURNING jsonb_build_object('broadcast_id',broadcast_id,'recipients',recipients,'audience',audience,'body',body,
                                    'expires_at',created_at+interval '5 minutes')");
    let data = sqlx::query_scalar(&query)
        .bind(audience)
        .bind(user)
        .bind(body)
        .bind(revision)
        .fetch_one(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    Ok(data)
}

pub(super) async fn confirm(
    conn: &mut PgConnection,
    user: Uuid,
    revision: i64,
    id: Uuid,
    expected: i64,
) -> Result<Value, Problem> {
    if expected < 1 {
        return Err(Problem::InvalidFields);
    }
    let audience:String=sqlx::query_scalar(
        "SELECT audience FROM telegram_broadcasts
         WHERE broadcast_id=$1 AND actor=$2 AND confirmed_at IS NULL AND revision=$3 AND recipients=$4
           AND created_at>clock_timestamp()-interval '5 minutes' FOR UPDATE"
    ).bind(id).bind(user).bind(revision).bind(expected).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?.ok_or(CHANGED)?;
    // Confirm and enqueue from the same snapshot. No partial list can escape
    // if the subscriber set changes between the preview and confirmation.
    let query=format!("WITH audience AS MATERIALIZED ({AUDIENCE}), confirmed AS (
        UPDATE telegram_broadcasts SET confirmed_at=clock_timestamp()
        WHERE broadcast_id=$2 AND confirmed_at IS NULL AND created_at>clock_timestamp()-interval '5 minutes'
          AND audience_digest=(SELECT {AUDIENCE_DIGEST} FROM audience)
        RETURNING broadcast_id
    )
    INSERT INTO telegram_outbox(flow_id,kind,broadcast_id)
    SELECT flow_id,'broadcast',broadcast_id FROM audience CROSS JOIN confirmed");
    let inserted = sqlx::query(&query)
        .bind(&audience)
        .bind(id)
        .execute(&mut *conn)
        .await
        .map_err(pg::Error::from)?
        .rows_affected();
    if inserted != expected as u64 {
        return Err(CHANGED);
    }
    let data = json!({"broadcast_id":id,"audience":audience,"recipients":expected});
    accounts::audit(
        conn,
        None,
        Some(user),
        "telegram_broadcast_queued",
        data.clone(),
    )
    .await?;
    Ok(data)
}

pub(super) async fn change(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let action = typed_input::<Action>(request).await?;
    let (mut conn, actor) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    pg::telegram::running_bot(&mut tx, true).await?;
    lock_admin_write(&api, &mut tx, &headers, &actor).await?;
    let settings = Settings::read(&mut tx).await?;
    let services = &settings.menu().services;
    let send = settings.running && services.announcements;
    let user = actor.user_id;
    let result = match action {
        Action::Issue { days, valid_days } if services.vouchers => {
            issue(&mut tx, user, days, valid_days, &api.invite_key).await?
        }
        Action::Revoke { voucher_id } => {
            let changed = sqlx::query(
                    "UPDATE renewal_codes SET revoked_at=clock_timestamp(), revision=revision+1
                 WHERE voucher_id=$1 AND revoked_at IS NULL AND redeemed_at IS NULL AND max_uses=1 AND days IS NOT NULL AND expires_at IS NOT NULL",
                )
                .bind(voucher_id)
                .execute(&mut *tx)
                .await
                .map_err(pg::Error::from)?;
            if changed.rows_affected() != 1 {
                return Err(pg::Error::Conflict.into());
            }
            accounts::audit(
                &mut tx,
                None,
                Some(user),
                "telegram_voucher_revoked",
                json!({"voucher_id":voucher_id}),
            )
            .await?;
            json!({"revoked":true})
        }
        Action::Preview { audience, body } if send => {
            preview(&mut tx, user, settings.revision, &audience, body.trim()).await?
        }
        Action::Confirm {
            broadcast_id,
            recipients,
        } if send => confirm(&mut tx, user, settings.revision, broadcast_id, recipients).await?,
        Action::Retry { delivery_id } if settings.running => {
            let changed = sqlx::query(
                "UPDATE telegram_outbox SET state='queued',attempts=0,due_at=now(),error_code=NULL
                 WHERE delivery_id=$1 AND state='failed' AND created_at>now()-interval '7 days'",
            )
            .bind(delivery_id)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
            if changed.rows_affected() != 1 {
                return Err(pg::Error::Conflict.into());
            }
            accounts::audit(
                &mut tx,
                None,
                Some(user),
                "telegram_delivery_retry",
                json!({"delivery_id":delivery_id}),
            )
            .await?;
            json!({"queued":true})
        }
        _ => return Err(Problem::Forbidden),
    };
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(result))
}
