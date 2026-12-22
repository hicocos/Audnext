use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{audit, invalidate, lock_user};
use crate::pg::Error;

pub mod rewards;
use rewards::Rewards;

pub const MAX_POINTS: i64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, PartialEq, Serialize, sqlx::FromRow)]
pub struct Policy {
    pub enabled: bool,
    pub points_per_day: i32,
    #[sqlx(flatten)]
    pub rewards: Rewards,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdatePolicy {
    pub enabled: bool,
    pub points_per_day: i32,
    // Preserve new earning rules when an older admin client only updates the rate.
    pub rewards: Option<Rewards>,
}

impl Policy {
    pub(crate) fn price(&self, days: i32) -> i64 {
        let discount = match days {
            7 => self.rewards.week_discount,
            30 => self.rewards.month_discount,
            365 => self.rewards.year_discount,
            _ => 0,
        };
        // Round the final price up. Even a discounted plan costs at least one point.
        (i64::from(self.points_per_day) * i64::from(days) * i64::from(100 - discount) + 99) / 100
    }
}

const POLICY: &str = "SELECT points_enabled AS enabled,points_per_day,
    checkin_points,streak_bonus,listen_minutes,listen_points,weekly_bonus,
    week_discount,month_discount,year_discount FROM site_rules";

pub async fn policy(conn: &mut PgConnection) -> Result<Policy, Error> {
    Ok(sqlx::query_as(POLICY).fetch_one(conn).await?)
}

pub(crate) async fn locked_policy(conn: &mut PgConnection) -> Result<Policy, Error> {
    Ok(sqlx::query_as(&format!("{POLICY} FOR SHARE"))
        .fetch_one(conn)
        .await?)
}

pub async fn set_policy(
    conn: &mut PgConnection,
    input: UpdatePolicy,
    actor: Uuid,
    request_id: Option<Uuid>,
) -> Result<Policy, Error> {
    let previous: Policy = sqlx::query_as(&format!("{POLICY} FOR NO KEY UPDATE"))
        .fetch_one(&mut *conn)
        .await?;
    let input = Policy {
        enabled: input.enabled,
        points_per_day: input.points_per_day,
        rewards: input.rewards.unwrap_or(previous.rewards),
    };
    if previous != input {
        let r = input.rewards;
        sqlx::query(
            "UPDATE site_rules SET points_enabled=$1,points_per_day=$2,
            checkin_points=$3,streak_bonus=$4,listen_minutes=$5,listen_points=$6,
            weekly_bonus=$7,week_discount=$8,month_discount=$9,year_discount=$10",
        )
        .bind(input.enabled)
        .bind(input.points_per_day)
        .bind(r.checkin_points)
        .bind(r.streak_bonus)
        .bind(r.listen_minutes)
        .bind(r.listen_points)
        .bind(r.weekly_bonus)
        .bind(r.week_discount)
        .bind(r.month_discount)
        .bind(r.year_discount)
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
            'rewards',jsonb_build_object(
               'checkin_points',s.checkin_points,'streak_bonus',s.streak_bonus,
               'listen_minutes',s.listen_minutes,'listen_points',s.listen_points,'weekly_bonus',s.weekly_bonus,
               'week_discount',s.week_discount,'month_discount',s.month_discount,'year_discount',s.year_discount),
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
    TaskUnavailable,
    DayChanged,
    GoalNotMet,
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
    Voucher { days: i32 },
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
    pub(crate) balance_after: i64,
    reason: Option<String>,
    days: Option<i32>,
    pub(crate) membership_expires_at: Option<DateTime<Utc>>,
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
            Self::Extend { .. } | Self::Voucher { .. } => "extend",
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
            Self::Extend { days } | Self::Voucher { days } => stored.receipt.days == Some(*days),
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
    let self_service = matches!(change, Change::Renew { .. } | Change::Voucher { .. });
    lock_user(conn, user).await.map_err(|error| match error {
        Error::Missing if self_service => Error::Credentials,
        other => other,
    })?;
    // The policy read lock makes points writes and the operator's policy update serialize.
    let uses_points = matches!(change, Change::Renew { .. } | Change::Adjust { .. });
    let policy = if uses_points {
        let policy = locked_policy(conn).await?;
        policy.enabled.then_some(policy)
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
    if uses_points && policy.is_none() {
        return Err(ApplyError::Disabled);
    }
    let (delta, reason, days, max_points) = match &change {
        Change::Adjust { delta, reason } => (*delta, Some(reason.as_str()), None, None),
        Change::Renew { days, max_points } => {
            let cost = policy.ok_or(ApplyError::Disabled)?.price(*days);
            if cost > *max_points {
                return Err(ApplyError::PriceChanged);
            }
            (-cost, None, Some(*days), Some(*max_points))
        }
        Change::Extend { days } | Change::Voucher { days } => (0, None, Some(*days), None),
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
        // The code ledger writes a single, channel-specific audit record
        // in this transaction after recording the redemption.
        Change::Voucher { .. } => return Ok(receipt),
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
