//! Called under the current settings revision lock. Never contact Telegram
//! inside a transaction. Membership suspension is independent of manual bans.
use super::*;
use pg::accounts;
use sqlx::PgConnection;

#[derive(sqlx::FromRow)]
struct BindingState {
    user_id: Uuid,
    flow_id: Uuid,
    registered_at: DateTime<Utc>,
    community_missing: i16,
    community_checked_at: Option<DateTime<Utc>>,
    community_verified_at: Option<DateTime<Utc>>,
    community_frozen_at: Option<DateTime<Utc>>,
    community_delete_at: Option<DateTime<Utc>>,
    community_grace_until: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
}

#[derive(Clone, Copy)]
pub(in crate::http::telegram) enum Observation {
    Interaction(Check),
    Review {
        flow: Uuid,
        result: Check,
        due: bool,
    },
    Departed {
        bit: i16,
        date: i64,
    },
}

#[derive(Default)]
pub(in crate::http::telegram) struct Effect {
    pub flow: Option<Uuid>,
    pub user: Option<Uuid>,
    pub missing: i16,
    pub deadline: Option<DateTime<Utc>>,
    pub grace_until: Option<DateTime<Utc>>,
    pub suspended: bool,
    pub restored: bool,
    pub verified: bool,
}

pub(in crate::http::telegram) async fn reset(
    conn: &mut PgConnection,
    active: bool,
) -> Result<(), pg::Error> {
    // A change in required identities cancels every old deletion timer.
    // Keep a prior hold until the first new check, unless enforcement is off.
    sqlx::query("UPDATE telegram_registrations SET community_verified_at=NULL,community_checked_at=NULL,
        community_next_at=CASE WHEN $1 AND telegram_binding_required(user_id) THEN now() END,community_failed_at=NULL,
        community_missing=CASE WHEN $1 AND telegram_binding_required(user_id) AND community_frozen_at IS NOT NULL THEN community_missing ELSE 0 END,
        community_frozen_at=CASE WHEN $1 AND telegram_binding_required(user_id) THEN community_frozen_at END,
        community_grace_until=NULL,community_delete_at=NULL
        WHERE user_id IS NOT NULL AND NOT EXISTS(SELECT FROM telegram_operators o WHERE o.flow_id=telegram_registrations.flow_id)
          AND ($1 OR community_next_at IS NOT NULL OR community_frozen_at IS NOT NULL)")
        .bind(active).execute(conn).await?;
    Ok(())
}

pub(in crate::http::telegram) async fn apply(
    conn: &mut PgConnection,
    settings: &Settings,
    chat: i64,
    observation: Observation,
) -> Result<Effect, pg::Error> {
    let policy = settings.community();
    if !settings.enabled || !policy.active() {
        return Ok(Effect::default());
    }
    let current: Option<BindingState> = sqlx::query_as(
        "SELECT b.user_id,b.flow_id,b.registered_at,b.community_checked_at,b.community_verified_at,
            b.community_grace_until,b.community_frozen_at,b.community_delete_at,b.community_missing,clock_timestamp() AS now
         FROM telegram_registrations b JOIN users u USING(user_id)
         WHERE b.bot_id=$1 AND b.chat_id=$2 AND NOT u.is_operator AND telegram_binding_required(u.user_id)
           AND u.erased_at IS NULL AND u.disabled_at IS NULL FOR NO KEY UPDATE OF u",
    )
    .bind(settings.bot_id)
    .bind(chat)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = current else {
        return Ok(Effect::default());
    };
    let mut effect = Effect {
        flow: Some(row.flow_id),
        user: Some(row.user_id),
        verified: row.community_verified_at.is_some(),
        missing: row.community_missing,
        deadline: row.community_delete_at,
        grace_until: row.community_grace_until,
        ..Effect::default()
    };
    let result = match observation {
        Observation::Interaction(check) => check,
        Observation::Review { flow, result, .. } if flow == row.flow_id => result,
        Observation::Review { .. } => return Ok(Effect::default()),
        Observation::Departed { bit, date } => {
            if date
                < row
                    .community_checked_at
                    .unwrap_or(row.registered_at)
                    .timestamp()
                || date < row.registered_at.timestamp()
                || date > row.now.timestamp() + 60
            {
                return Ok(Effect::default());
            }
            Check {
                missing: (row.community_missing & policy.mask()) | bit,
                ..Check::default()
            }
        }
    };
    // A failed probe can only schedule a retry. A prior verified hold remains
    // in force, but a failure can neither start nor finish an erasure.
    if result.unknown != 0 && result.missing == 0 {
        sqlx::query(
            "UPDATE telegram_registrations SET community_failed_at=clock_timestamp(),
            community_next_at=clock_timestamp()+make_interval(secs=>$2) WHERE flow_id=$1",
        )
        .bind(row.flow_id)
        .bind(f64::from(result.retry_after.unwrap_or(60).max(30)))
        .execute(conn)
        .await?;
        return Ok(effect);
    }
    let was_frozen = row.community_frozen_at.is_some();
    let failed = result.unknown != 0;
    // Keep confirmed missing targets until each one is known to have been rejoined.
    let result = Check {
        missing: result.missing | (result.unknown & row.community_missing),
        ..result
    };
    effect.missing = result.missing;
    if result.passed() {
        sqlx::query("UPDATE telegram_registrations SET community_verified_at=$2,community_checked_at=$2,
            community_next_at=$2::timestamptz+interval '10 minutes',community_failed_at=NULL,community_missing=0,
            community_frozen_at=NULL,community_delete_at=NULL,community_grace_until=NULL WHERE flow_id=$1")
          .bind(row.flow_id).bind(row.now).execute(&mut *conn).await?;
        if row.community_grace_until.is_some() {
            effect.grace_until = None;
            accounts::audit(
                conn,
                Some(row.user_id),
                None,
                "telegram_grace_cancelled",
                json!({}),
            )
            .await?;
        }
        if was_frozen {
            effect.restored = true;
            effect.deadline = None;
            accounts::audit(
                conn,
                Some(row.user_id),
                None,
                "telegram_community_restored",
                json!({}),
            )
            .await?;
        }
        return Ok(effect);
    }

    // A verified reader may keep website access for a limited period.
    // Repeated interactions cannot postpone the original deadline. Freeze
    // only after a fresh complete check, never due to a timeout or old event.
    let event = matches!(observation, Observation::Departed { .. });
    if !was_frozen
        && row.community_verified_at.is_some()
        && (policy.grace_hours > 0 || row.community_grace_until.is_some())
    {
        let until = row
            .community_grace_until
            .unwrap_or_else(|| row.now + chrono::Duration::hours(i64::from(policy.grace_hours)));
        if until > row.now || failed || event {
            effect.grace_until = Some(until);
            let next = if event {
                row.now
            } else if failed {
                row.now
                    + chrono::Duration::seconds(i64::from(result.retry_after.unwrap_or(60).max(30)))
            } else {
                until.min(row.now + chrono::Duration::minutes(3))
            };
            sqlx::query("UPDATE telegram_registrations SET community_checked_at=$2,community_next_at=$3,
                community_failed_at=CASE WHEN $6 THEN clock_timestamp() END,community_missing=$4,community_grace_until=$5
                WHERE flow_id=$1")
                .bind(row.flow_id).bind(row.now).bind(next).bind(result.missing).bind(until).bind(failed)
                .execute(&mut *conn).await?;
            if row.community_grace_until.is_none() {
                effect.suspended = true;
                accounts::audit(
                    conn,
                    Some(row.user_id),
                    None,
                    "telegram_grace_started",
                    json!({"grace_until":until}),
                )
                .await?;
            }
            return Ok(effect);
        }
    }
    effect.grace_until = None;

    // Never start a deletion countdown merely because an existing user had
    // not yet joined when the operator first switched this requirement on.
    let restart = !was_frozen
        || (row.community_missing & result.missing) == 0
        || (policy.delete_after_days.is_some()
            && row.community_verified_at.is_some()
            && row.community_delete_at.is_none());
    let start = if restart {
        row.now
    } else {
        row.community_frozen_at.unwrap_or(row.now)
    };
    let deadline = if row.community_verified_at.is_none() {
        None
    } else if restart {
        policy
            .delete_after_days
            .map(|d| row.now + chrono::Duration::days(d.into()))
    } else {
        row.community_delete_at
    };
    effect.deadline = deadline;
    let review = matches!(observation, Observation::Review { due: true, .. });
    let next = if failed {
        row.now + chrono::Duration::seconds(result.retry_after.unwrap_or(60).max(30).into())
    } else if event {
        row.now
    } else {
        let normal = row.now + chrono::Duration::minutes(3);
        deadline.map_or(normal, |date| date.min(normal))
    };
    sqlx::query("UPDATE telegram_registrations SET community_checked_at=$2,community_next_at=$3,
                community_failed_at=CASE WHEN $7 THEN clock_timestamp() END,community_missing=$4,community_frozen_at=$5,community_delete_at=$6,community_grace_until=NULL
                WHERE flow_id=$1")
        .bind(row.flow_id).bind(row.now).bind(next).bind(result.missing).bind(start).bind(deadline).bind(failed)
        .execute(&mut *conn).await?;
    if !was_frozen {
        effect.suspended = true;
        accounts::invalidate(conn, row.user_id, None).await?;
        sqlx::query("DELETE FROM telegram_inputs WHERE flow_id=$1")
            .bind(row.flow_id)
            .execute(&mut *conn)
            .await?;
        sqlx::query("DELETE FROM account_tokens WHERE telegram_flow=$1")
            .bind(row.flow_id)
            .execute(&mut *conn)
            .await?;
        sqlx::query("DELETE FROM telegram_renewals WHERE flow_id=$1")
            .bind(row.flow_id)
            .execute(&mut *conn)
            .await?;
        sqlx::query("DELETE FROM telegram_quizzes WHERE flow_id=$1")
            .bind(row.flow_id)
            .execute(&mut *conn)
            .await?;
        accounts::audit(conn,Some(row.user_id),None,"telegram_community_frozen",
            json!({"missing_channel":result.missing&CHANNEL!=0,"missing_group":result.missing&GROUP!=0,
                   "delete_at":deadline})).await?;
    }
    if review
        && !failed
        && !restart
        && let Some(due) = deadline
        && due <= row.now
    {
        let erased: bool = sqlx::query_scalar("SELECT erase_departed_telegram_reader($1,$2,$3)")
            .bind(row.flow_id)
            .bind(settings.revision)
            .bind(due)
            .fetch_one(&mut *conn)
            .await?;
        if !erased {
            sqlx::query("UPDATE telegram_registrations SET community_next_at=now()+interval '1 minute' WHERE flow_id=$1")
                .bind(row.flow_id).execute(conn).await?;
        }
    }
    Ok(effect)
}
