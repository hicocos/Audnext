use std::{collections::BTreeMap, time::Duration};

use chrono::{DateTime, TimeDelta, Utc};
use sqlx::{PgConnection, types::Json};
use tokio::{
    sync::watch,
    time::{self, MissedTickBehavior},
};
use uuid::Uuid;

use crate::{
    http::Runtime,
    mail_templates,
    pg::Error,
    smtp::{self, SendError},
};

#[derive(sqlx::FromRow)]
struct Delivery {
    message_id: Uuid,
    kind: String,
    username: String,
    recipient: String,
    membership_expires_at: Option<DateTime<Utc>>,
    days: Option<i32>,
    code: Option<String>,
    attempts: i32,
}

impl Delivery {
    fn variables(&self) -> BTreeMap<String, String> {
        let mut values = BTreeMap::from([("username".to_owned(), self.username.clone())]);
        if let Some(code) = &self.code {
            values.insert("code".to_owned(), code.clone());
        }
        if let Some(expiry) = self.membership_expires_at {
            values.insert("expires_at".to_owned(), utc(expiry));
            if matches!(self.kind.as_str(), "expired" | "grace_ending") {
                values.insert(
                    "grace_ends_at".to_owned(),
                    utc(expiry + TimeDelta::hours(168)),
                );
            }
        }
        if let Some(days) = self.days {
            values.insert("days".to_owned(), days.to_string());
        }
        values
    }
}

fn utc(time: DateTime<Utc>) -> String {
    time.format("%Y-%m-%d %H:%M UTC").to_string()
}

async fn claim(conn: &mut PgConnection, lease: Uuid) -> Result<Option<Delivery>, Error> {
    Ok(sqlx::query_as(
        "WITH candidate AS (
            SELECT o.message_id FROM reader_email_outbox o
              JOIN reader_email_sendable s USING (message_id)
             WHERE o.finished_at IS NULL AND o.attempts<6 AND o.due_at<=statement_timestamp()
               AND EXISTS (SELECT FROM smtp_settings WHERE singleton AND enabled)
             ORDER BY (o.kind='verify') DESC,o.due_at,o.message_id
             LIMIT 1 FOR UPDATE OF o SKIP LOCKED
         ), claimed AS (
            UPDATE reader_email_outbox o SET lease_id=$1,attempts=attempts+1,
                   due_at=statement_timestamp()+interval '60 seconds'
              FROM candidate c WHERE o.message_id=c.message_id
            RETURNING o.message_id,o.attempts
         )
         SELECT s.*,c.attempts FROM claimed c JOIN reader_email_sendable s USING (message_id)",
    )
    .bind(lease)
    .fetch_optional(conn)
    .await?)
}

async fn still_sendable(
    conn: &mut PgConnection,
    message: Uuid,
    lease: Uuid,
) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM reader_email_outbox o JOIN reader_email_sendable s USING (message_id)
         WHERE o.message_id=$1 AND o.lease_id=$2 AND o.due_at>statement_timestamp())",
    )
    .bind(message)
    .bind(lease)
    .fetch_one(conn)
    .await?)
}

async fn finish(
    conn: &mut PgConnection,
    delivery: &Delivery,
    lease: Uuid,
    result: Result<(), SendError>,
) -> Result<(), Error> {
    let delay = match result {
        Err(SendError::Disabled) => Some(60),
        Err(SendError::Transient(_)) if delivery.attempts < 6 => {
            Some(15 << (delivery.attempts - 1))
        }
        _ => None,
    };
    sqlx::query(
        "UPDATE reader_email_outbox SET lease_id=NULL,
                attempts=attempts-CASE WHEN $4 THEN 1 ELSE 0 END,
                due_at=statement_timestamp()+make_interval(secs=>coalesce($3,0)),
                finished_at=CASE WHEN $3 IS NULL THEN statement_timestamp() END,
                code=CASE WHEN $3 IS NOT NULL THEN code END
          WHERE message_id=$1 AND lease_id=$2 AND due_at>statement_timestamp()",
    )
    .bind(delivery.message_id)
    .bind(lease)
    .bind(delay.map(f64::from))
    .bind(matches!(result, Err(SendError::Disabled)))
    .execute(conn)
    .await?;
    Ok(())
}

async fn tick(runtime: &Runtime) -> Result<(), Error> {
    let lease = Uuid::new_v4();
    let mut conn = runtime.pg().acquire().await?;
    let Some(delivery) = claim(&mut conn, lease).await? else {
        return Ok(());
    };
    // A verification may have been queued before a policy change. Notifications
    // to an already verified address are independent of new binding rules.
    if delivery.kind == "verify" {
        let filter: Json<super::EmailFilter> =
            sqlx::query_scalar("SELECT email_filter FROM smtp_settings WHERE singleton")
                .fetch_one(&mut *conn)
                .await?;
        if filter.check(&delivery.recipient).is_err() {
            return finish(
                &mut conn,
                &delivery,
                lease,
                Err(SendError::Permanent("email_restricted")),
            )
            .await;
        }
    }
    let template = mail_templates::render(&mut *conn, &delivery.kind, &delivery.variables()).await;
    let result = match template {
        Ok(mail) => {
            if !still_sendable(&mut conn, delivery.message_id, lease).await? {
                return Ok(());
            }
            // Both the renderer and SMTP configuration may use a one-connection pool.
            drop(conn);
            let result = smtp::send(
                runtime,
                &delivery.recipient,
                mail,
                delivery.message_id,
                Some(lease),
            )
            .await;
            conn = runtime.pg().acquire().await?;
            result
        }
        Err(error) => {
            tracing::debug!(
                event = "reader_email_render_failed",
                cause = Error::from(error).category()
            );
            Err(SendError::Transient("template"))
        }
    };
    if let Err(SendError::Transient(_) | SendError::Permanent(_)) = result {
        tracing::debug!(
            event = "reader_email_send_failed",
            kind = delivery.kind,
            attempt = delivery.attempts
        );
    }
    finish(&mut conn, &delivery, lease, result).await
}

pub(crate) async fn run(runtime: Runtime, mut stop: watch::Receiver<bool>) -> anyhow::Result<()> {
    let mut ticks = time::interval(Duration::from_secs(1));
    let mut maintenance = time::interval(Duration::from_secs(60));
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    maintenance.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let maintain = tokio::select! {
            _ = stop.changed() => return Ok(()),
            _ = ticks.tick() => false,
            _ = maintenance.tick(), if runtime.worker_database_ready() => true,
        };
        if !runtime.worker_database_ready() {
            continue;
        }
        let result = if maintain {
            async {
                let mut conn = runtime.pg().acquire().await?;
                sqlx::query("SELECT maintain_reader_email_outbox()")
                    .execute(&mut *conn)
                    .await?;
                Ok(())
            }
            .await
        } else {
            tick(&runtime).await
        };
        if let Err(error) = result {
            tracing::debug!(event = "reader_email_tick_failed", cause = error.category());
        }
    }
}
