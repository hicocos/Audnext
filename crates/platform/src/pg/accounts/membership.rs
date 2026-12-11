use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{audit, invalidate, lock_user};
use crate::pg::Error;

pub const MAX_POINTS: i64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub enabled: bool,
    pub points_per_day: i32,
}

pub async fn policy(conn: &mut PgConnection) -> Result<Policy, Error> {
    Ok(
        sqlx::query_as("SELECT points_enabled AS enabled,points_per_day FROM site_rules")
            .fetch_one(conn)
            .await?,
    )
}

pub async fn set_policy(
    conn: &mut PgConnection,
    input: Policy,
    actor: Uuid,
    request_id: Option<Uuid>,
) -> Result<Policy, Error> {
    let previous: Policy = sqlx::query_as(
        "SELECT points_enabled AS enabled,points_per_day FROM site_rules FOR NO KEY UPDATE",
    )
    .fetch_one(&mut *conn)
    .await?;
    if previous != input {
        sqlx::query("UPDATE site_rules SET points_enabled=$1,points_per_day=$2")
            .bind(input.enabled)
            .bind(input.points_per_day)
            .execute(&mut *conn)
            .await?;
        audit(
            conn,
            None,
            Some(actor),
            "membership_points_policy_updated",
            json!({"before": previous, "after": input, "request_id": request_id}),
        )
        .await?;
    }
    Ok(input)
}

pub async fn wallet(
    conn: &mut PgConnection,
    user: Uuid,
    password_hash: Option<&str>,
) -> Result<Value, Error> {
    sqlx::query_scalar(
        "SELECT jsonb_build_object(
            'enabled',s.points_enabled,'points_per_day',s.points_per_day,'balance',u.points_balance,
            'membership_expires_at',u.membership_expires_at,
            'grace_ends_at',u.membership_expires_at+interval '168 hours',
            'membership_status',CASE WHEN u.membership_expires_at IS NULL THEN 'permanent'
               WHEN u.membership_expires_at>statement_timestamp() THEN 'active'
               WHEN u.membership_expires_at+interval '168 hours'>statement_timestamp() THEN 'grace'
               ELSE 'expired' END,
            'items',(SELECT COALESCE(jsonb_agg(jsonb_build_object(
              'idempotency_key',e.idempotency_key,'kind',e.kind,'delta',e.delta,
              'balance_after',e.balance_after,'reason',e.reason,'days',e.days,
              'membership_expires_at',e.membership_expires_at,
              'grace_ends_at',e.membership_expires_at+interval '168 hours','created_at',e.created_at
            ) ORDER BY e.created_at DESC,e.idempotency_key DESC,e.kind),'[]') FROM (
              SELECT * FROM membership_point_events WHERE user_id=u.user_id
              ORDER BY created_at DESC,idempotency_key DESC,kind LIMIT 50
            ) e))
         FROM users u CROSS JOIN site_rules s WHERE u.user_id=$1 AND u.erased_at IS NULL
           AND ($2::text IS NULL OR (u.password_hash=$2 AND NOT u.is_operator AND u.disabled_at IS NULL
             AND (u.membership_expires_at IS NULL OR u.membership_expires_at+interval '168 hours'>statement_timestamp())))",
    )
    .bind(user)
    .bind(password_hash)
    .fetch_optional(conn)
    .await?
    .ok_or(if password_hash.is_some() {
        Error::Credentials
    } else {
        Error::Missing
    })
}

pub enum ApplyError {
    Store(Error),
    Disabled,
    Insufficient,
    PriceChanged,
    BalanceLimit,
}

impl From<Error> for ApplyError {
    fn from(error: Error) -> Self {
        Self::Store(error)
    }
}

impl From<sqlx::Error> for ApplyError {
    fn from(error: sqlx::Error) -> Self {
        Error::from(error).into()
    }
}

pub enum Change {
    Adjust { delta: i64, reason: String },
    Renew { days: i32, max_points: i64 },
    Extend { days: i32 },
}

pub struct Operation {
    pub user: Uuid,
    pub actor: Uuid,
    pub key: Uuid,
    pub request_id: Option<Uuid>,
    pub change: Change,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Receipt {
    idempotency_key: Uuid,
    kind: String,
    delta: i64,
    balance_after: i64,
    reason: Option<String>,
    days: Option<i32>,
    membership_expires_at: Option<DateTime<Utc>>,
    grace_ends_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct StoredReceipt {
    actor: Uuid,
    max_points: Option<i64>,
    #[sqlx(flatten)]
    receipt: Receipt,
}

#[derive(sqlx::FromRow)]
struct Reader {
    points_balance: i64,
    membership_expires_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
}

impl Change {
    fn kind(&self) -> &'static str {
        match self {
            Self::Adjust { .. } => "adjust",
            Self::Renew { .. } => "renew",
            Self::Extend { .. } => "extend",
        }
    }

    fn matches(&self, stored: &StoredReceipt) -> bool {
        match self {
            Self::Adjust { delta, reason } => {
                *delta == stored.receipt.delta && Some(reason) == stored.receipt.reason.as_ref()
            }
            Self::Renew { days, max_points } => {
                stored.receipt.days == Some(*days) && stored.max_points == Some(*max_points)
            }
            Self::Extend { days } => stored.receipt.days == Some(*days),
        }
    }
}

pub async fn apply(
    conn: &mut PgConnection,
    operation: Operation,
    password_hash: Option<&str>,
) -> Result<Receipt, ApplyError> {
    let Operation {
        user,
        actor,
        key,
        request_id,
        change,
    } = operation;
    let self_service = matches!(change, Change::Renew { .. });
    lock_user(conn, user).await.map_err(|error| match error {
        Error::Missing if self_service => Error::Credentials,
        other => other,
    })?;
    // The policy read lock makes points writes and the operator's policy update serialize.
    let uses_points = !matches!(change, Change::Extend { .. });
    let rate = if uses_points {
        let policy: Policy = sqlx::query_as(
            "SELECT points_enabled AS enabled,points_per_day FROM site_rules FOR SHARE",
        )
        .fetch_one(&mut *conn)
        .await?;
        policy.enabled.then_some(i64::from(policy.points_per_day))
    } else {
        None
    };
    // Read the clock after both locks. Cleanup and account security changes use the same user lock.
    let reader: Reader = sqlx::query_as(
        "WITH tick AS (SELECT clock_timestamp() AS now)
         SELECT u.points_balance,u.membership_expires_at,tick.now FROM users u CROSS JOIN tick
         WHERE u.user_id=$1 AND NOT u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL
           AND ($2::text IS NULL OR u.password_hash=$2)
           AND ($3 OR u.membership_expires_at IS NOT NULL)
           AND (u.membership_expires_at IS NULL OR u.membership_expires_at+interval '168 hours'>tick.now)",
    )
    .bind(user)
    .bind(password_hash)
    .bind(matches!(change, Change::Adjust { .. }))
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(if self_service { Error::Credentials } else { Error::Conflict })?;

    let kind = change.kind();
    let existing: Option<StoredReceipt> = sqlx::query_as(
        "SELECT e.*,membership_expires_at+interval '168 hours' AS grace_ends_at
         FROM membership_point_events e WHERE user_id=$1 AND kind=$2 AND idempotency_key=$3",
    )
    .bind(user)
    .bind(kind)
    .bind(key)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(stored) = existing {
        return if stored.actor == actor && change.matches(&stored) {
            Ok(stored.receipt)
        } else {
            Err(Error::Reused.into())
        };
    }
    if uses_points && rate.is_none() {
        return Err(ApplyError::Disabled);
    }
    let (delta, reason, days, max_points) = match &change {
        Change::Adjust { delta, reason } => (*delta, Some(reason.as_str()), None, None),
        Change::Renew { days, max_points } => {
            let cost = rate.ok_or(ApplyError::Disabled)? * i64::from(*days);
            if cost > *max_points {
                return Err(ApplyError::PriceChanged);
            }
            (-cost, None, Some(*days), Some(*max_points))
        }
        Change::Extend { days } => (0, None, Some(*days), None),
    };
    let balance = reader.points_balance + delta;
    if balance < 0 {
        return Err(ApplyError::Insufficient);
    }
    if balance > MAX_POINTS {
        return Err(ApplyError::BalanceLimit);
    }

    let expiry: Option<DateTime<Utc>> = sqlx::query_scalar(
        "UPDATE users SET points_balance=$2,
           membership_expires_at=CASE WHEN $3::integer IS NULL THEN membership_expires_at
              ELSE greatest(membership_expires_at,$4)+make_interval(hours=>$3*24) END
         WHERE user_id=$1 RETURNING membership_expires_at",
    )
    .bind(user)
    .bind(balance)
    .bind(days)
    .bind(reader.now)
    .fetch_one(&mut *conn)
    .await?;
    let receipt: Receipt = sqlx::query_as(
        "INSERT INTO membership_point_events
           (user_id,kind,idempotency_key,actor,delta,balance_after,reason,days,max_points,membership_expires_at,created_at)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
         RETURNING *,membership_expires_at+interval '168 hours' AS grace_ends_at",
    )
    .bind(user)
    .bind(kind)
    .bind(key)
    .bind(actor)
    .bind(delta)
    .bind(balance)
    .bind(reason)
    .bind(days)
    .bind(max_points)
    .bind(expiry.filter(|_| days.is_some()))
    .bind(reader.now)
    .fetch_one(&mut *conn)
    .await?;

    if let (Some(expiry), Some(days)) = (receipt.membership_expires_at, days) {
        crate::pg::reader_email::enqueue_renewal(conn, user, expiry, days).await?;
    }
    if days.is_some()
        && reader
            .membership_expires_at
            .is_some_and(|expiry| expiry <= reader.now)
    {
        invalidate(conn, user, None).await?;
    }
    let event = match change {
        Change::Adjust { .. } => "membership_points_adjusted",
        Change::Renew { .. } => "membership_renewed_with_points",
        Change::Extend { .. } => "membership_extended_by_administrator",
    };
    audit(
        conn,
        Some(user),
        Some(actor),
        event,
        json!({"request_id": request_id, "idempotency_key": key, "delta": delta,
            "balance_after": balance, "days": days, "membership_expires_at": receipt.membership_expires_at}),
    )
    .await?;
    Ok(receipt)
}
