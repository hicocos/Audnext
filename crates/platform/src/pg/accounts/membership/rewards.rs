use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{ApplyError, MAX_POINTS, audit, lock_user, locked_policy, wallet};
use crate::pg::Error;

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct Rewards {
    pub checkin_points: i32,
    pub streak_bonus: i32,
    pub listen_minutes: i32,
    pub listen_points: i32,
    pub weekly_bonus: i32,
    pub week_discount: i32,
    pub month_discount: i32,
    pub year_discount: i32,
}

impl Rewards {
    pub fn valid(self) -> bool {
        [
            self.checkin_points,
            self.streak_bonus,
            self.listen_points,
            self.weekly_bonus,
        ]
        .into_iter()
        .all(|n| (0..=1_000_000).contains(&n))
            && (1..=1440).contains(&self.listen_minutes)
            && (self.checkin_points > 0 || self.streak_bonus == 0)
            && (self.listen_points > 0 || self.weekly_bonus == 0)
            && [self.week_discount, self.month_discount, self.year_discount]
                .into_iter()
                .all(|n| (0..=90).contains(&n))
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    Checkin,
    Listening,
}

#[derive(Serialize, sqlx::FromRow)]
pub(crate) struct Progress {
    pub(crate) day: NaiveDate,
    pub(crate) checked_in: bool,
    pub(crate) streak: i32,
    pub(crate) listened_ms: i64,
    pub(crate) week: Vec<i32>,
    pub(crate) listening_claimed: bool,
    listening_days: i64,
}

// A day is the same for every device. Offline intervals count when the server
// accepts them. Seeking, imported progress and hiding history cannot earn points.
pub(crate) async fn progress(
    conn: &mut PgConnection,
    user: Uuid,
    now: Option<DateTime<Utc>>,
) -> Result<Progress, Error> {
    Ok(sqlx::query_as(
        "WITH tick AS (SELECT coalesce($2,statement_timestamp()) AS ts),
         calendar AS (SELECT (ts AT TIME ZONE 'Asia/Shanghai')::date AS today,ts FROM tick)
         SELECT today AS day, e.*,
           (SELECT coalesce(sum(listened_ms),0) FROM playback_events
             WHERE user_id=$1 AND entry IS NOT NULL AND committed_at<=ts
               AND committed_at >= (today::timestamp AT TIME ZONE 'Asia/Shanghai')) AS listened_ms
         FROM calendar CROSS JOIN LATERAL (
           SELECT count(*) FILTER (WHERE kind='checkin' AND reward_date=today)>0 AS checked_in,
             coalesce(max(reward_step) FILTER (WHERE kind='checkin' AND reward_date>=today-1),0) AS streak,
             count(*) FILTER (WHERE kind='listening' AND reward_date=today)>0 AS listening_claimed,
             count(*) FILTER (WHERE kind='listening') AS listening_days,
             coalesce(array_agg(extract(isodow FROM reward_date)::int ORDER BY reward_date)
                FILTER (WHERE kind='listening' AND reward_date>=date_trunc('week',today::timestamp)::date),
                '{}'::int[]) AS week
           FROM membership_point_events WHERE user_id=$1 AND reward_date<=today
         ) e",
    ).bind(user).bind(now).fetch_one(conn).await?)
}

pub async fn reader_wallet(conn: &mut PgConnection, user: Uuid) -> Result<Value, Error> {
    let mut result = wallet(conn, user, None).await?;
    if result["enabled"] == true {
        result["progress"] = json!(progress(conn, user, None).await?);
    }
    Ok(result)
}

pub async fn overview(conn: &mut PgConnection) -> Result<Value, Error> {
    Ok(sqlx::query_scalar(
        "WITH tick AS (SELECT statement_timestamp() AS ts),
         calendar AS (SELECT (ts AT TIME ZONE 'Asia/Shanghai')::date AS today,ts FROM tick)
         SELECT jsonb_build_object('day',today,'checkins',checkins,'listening',listening,
            'awarded',awarded,'redeemed',redeemed,'renewed_days',renewed_days,
            'active',active,'expiring',expiring,'permanent',permanent,'grace',grace)
         FROM calendar CROSS JOIN LATERAL (
            SELECT count(*) FILTER (WHERE kind='checkin') AS checkins,
              count(*) FILTER (WHERE kind='listening') AS listening,
              coalesce(sum(delta) FILTER (WHERE kind IN ('checkin','listening')),0) AS awarded,
              coalesce(-sum(delta) FILTER (WHERE kind='renew'),0) AS redeemed,
              coalesce(sum(days) FILTER (WHERE kind='renew'),0) AS renewed_days
            FROM membership_point_events WHERE created_at>=(today::timestamp AT TIME ZONE 'Asia/Shanghai')
              AND created_at<=ts
         ) e CROSS JOIN LATERAL (
            SELECT count(*) FILTER (WHERE membership_expires_at>ts) AS active,
              count(*) FILTER (WHERE membership_expires_at>ts AND membership_expires_at<=ts+interval '168 hours') AS expiring,
              count(*) FILTER (WHERE membership_expires_at IS NULL) AS permanent,
              count(*) FILTER (WHERE membership_expires_at<=ts AND membership_expires_at>ts-interval '168 hours') AS grace
            FROM users WHERE NOT is_operator AND disabled_at IS NULL AND erased_at IS NULL
         ) m",
    ).fetch_one(conn).await?)
}

// The user lock serializes rewards with renewals, administrative adjustments
// and erasure. An identical day/task replay simply returns the current wallet.
pub async fn claim(
    conn: &mut PgConnection,
    user: Uuid,
    day: NaiveDate,
    task: Task,
    request_id: Option<Uuid>,
) -> Result<(), ApplyError> {
    lock_user(conn, user).await?;
    let policy = locked_policy(conn).await?;
    let (balance, now): (i64, DateTime<Utc>) = sqlx::query_as(
        "WITH tick AS (SELECT clock_timestamp() AS ts)
         SELECT points_balance,ts FROM users CROSS JOIN tick WHERE user_id=$1
           AND NOT is_operator AND erased_at IS NULL AND disabled_at IS NULL
           AND (membership_expires_at IS NULL OR membership_expires_at>ts)",
    )
    .bind(user)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::Conflict)?;
    let p = progress(conn, user, Some(now)).await?;
    if day != p.day {
        return Err(ApplyError::DayChanged);
    }
    if match task {
        Task::Checkin => p.checked_in,
        Task::Listening => p.listening_claimed,
    } {
        return Ok(());
    }
    if !policy.enabled {
        return Err(ApplyError::Disabled);
    }
    let r = policy.rewards;
    let (kind, base, step, bonus, mut reason) = match task {
        Task::Checkin => {
            if r.checkin_points == 0 {
                return Err(ApplyError::TaskUnavailable);
            }
            let step = p.streak + 1;
            let bonus = if step % 7 == 0 { r.streak_bonus } else { 0 };
            (
                "checkin",
                r.checkin_points,
                step,
                bonus,
                format!("连续签到 {step} 天"),
            )
        }
        Task::Listening => {
            if r.listen_points == 0 {
                return Err(ApplyError::TaskUnavailable);
            }
            if p.listened_ms < i64::from(r.listen_minutes) * 60_000 {
                return Err(ApplyError::GoalNotMet);
            }
            let step = p.week.len() as i32 + 1;
            let bonus = if step == 5 { r.weekly_bonus } else { 0 };
            (
                "listening",
                r.listen_points,
                step,
                bonus,
                format!("听满 {} 分钟，本周第 {step} 天", r.listen_minutes),
            )
        }
    };
    if bonus > 0 {
        reason.push_str(&format!("，含额外奖励 {bonus} 分"));
    }
    let delta = i64::from(base + bonus);
    let next = balance + delta;
    if next > MAX_POINTS {
        return Err(ApplyError::BalanceLimit);
    }
    let key = Uuid::new_v4();
    sqlx::query("INSERT INTO membership_point_events
        (user_id,kind,idempotency_key,actor,delta,balance_after,reason,reward_date,reward_step,reward_bonus,created_at)
        VALUES($1,$2,$3,$1,$4,$5,$6,$7,$8,$9,$10)")
        .bind(user).bind(kind).bind(key).bind(delta).bind(next).bind(reason)
        .bind(p.day).bind(step).bind(bonus).bind(now).execute(&mut *conn).await?;
    sqlx::query("UPDATE users SET points_balance=$2 WHERE user_id=$1")
        .bind(user)
        .bind(next)
        .execute(&mut *conn)
        .await?;
    audit(
        conn,
        Some(user),
        Some(user),
        "membership_reward_claimed",
        json!({"request_id":request_id,"idempotency_key":key,"task":kind,"day":p.day,
                 "step":step,"bonus":bonus,"delta":delta,"balance_after":next}),
    )
    .await?;
    Ok(())
}
