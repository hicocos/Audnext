//! Audiobook requests share the feedback inbox, limits and review transaction
//! across the website, Telegram and native clients.
use super::{Error, accounts, notifications, reader_email};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

/// The caller holds the submitting account lock. Limit open requests
/// separately from the rolling feedback quota.
pub(crate) async fn create(
    conn: &mut PgConnection,
    user: Uuid,
    message: &str,
    source: &str,
) -> Result<Uuid, Error> {
    let message = message.trim();
    let title = message.lines().next().unwrap_or_default().trim();
    if title.is_empty()
        || title.chars().count() > 200
        || message.chars().count() > 1200
        || message.contains('\0')
    {
        return Err(Error::Conflict);
    }
    let enabled:bool=sqlx::query_scalar(
        "SELECT running AND coalesce((menu#>>'{services,requests}')::boolean,true) FROM telegram_settings WHERE singleton"
    ).fetch_one(&mut *conn).await?;
    if !enabled {
        return Err(Error::Forbidden);
    }
    let (daily,active,duplicate):(i64,i64,bool)=sqlx::query_as(
        "SELECT count(*) FILTER (WHERE created_at>now()-interval '1 day'),
            count(*) FILTER (WHERE category='request' AND status<>'resolved'),
            coalesce(bool_or(category='request' AND status<>'resolved' AND lower(btrim(split_part(message,chr(10),1)))=lower($2)),false)
         FROM feedback WHERE user_id=$1 AND (created_at>now()-interval '1 day' OR (category='request' AND status<>'resolved'))"
    ).bind(user).bind(title).fetch_one(&mut *conn).await?;
    if duplicate {
        return Err(Error::Reused);
    }
    if active >= 3 {
        return Err(Error::Capacity);
    }
    if daily >= 10 {
        return Err(Error::Quota("feedback", 10, 86400));
    }
    let id:Uuid=sqlx::query_scalar(
        "INSERT INTO feedback(user_id,message,source,category) VALUES($1,$2,$3,'request') RETURNING feedback_id"
    ).bind(user).bind(message).bind(source).fetch_one(&mut *conn).await?;
    accounts::audit(
        conn,
        Some(user),
        Some(user),
        "book_requested",
        json!({"feedback_id":id,"source":source}),
    )
    .await?;
    sqlx::query(
        "INSERT INTO telegram_outbox(flow_id,kind,feedback_id,feedback_revision)
         SELECT o.flow_id,'operator',$1,1 FROM telegram_operators o
         JOIN telegram_registrations b USING(flow_id) JOIN users u USING(user_id)
         JOIN telegram_settings t USING(bot_id)
         WHERE u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL AND t.running
           AND t.menu#>>'{services,ticket_admin}'='true'",
    )
    .bind(id)
    .execute(conn)
    .await?;
    Ok(id)
}

#[derive(sqlx::FromRow)]
pub(crate) struct Ticket {
    pub user_id: Uuid,
    pub revision: i64,
    pub status: String,
    pub job_id: Option<Uuid>,
    pub reply: Option<String>,
    pub category: String,
}

pub(crate) async fn lock(conn: &mut PgConnection, id: Uuid) -> Result<Ticket, Error> {
    sqlx::query_as(
        "SELECT user_id,revision,status,job_id,reply,category FROM feedback WHERE feedback_id=$1 FOR NO KEY UPDATE"
    ).bind(id).fetch_optional(conn).await?.ok_or(Error::Missing)
}

pub(crate) struct Review<'a> {
    pub id: Uuid,
    pub actor: Uuid,
    pub status: &'a str,
    pub reply: Option<&'a str>,
    pub job: Option<Uuid>,
    pub request_id: Option<Uuid>,
    pub relay: bool,
}

pub(crate) async fn review(
    conn: &mut PgConnection,
    old: Ticket,
    review: Review<'_>,
) -> Result<(), Error> {
    let Review {
        id,
        actor,
        status,
        reply,
        job,
        request_id,
        relay,
    } = review;
    if old.category == "request" && old.status == "resolved" && status != "resolved" {
        return Err(Error::Conflict);
    }
    let revision: i64 = sqlx::query_scalar(
        "UPDATE feedback SET revision=revision+1,status=$2,reply=coalesce($3,reply),
            job_id=$4,updated_at=clock_timestamp()
         WHERE feedback_id=$1 AND revision=$5 RETURNING revision",
    )
    .bind(id)
    .bind(status)
    .bind(reply)
    .bind(job)
    .bind(old.revision)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::Conflict)?;
    if reply.is_some() || old.status != status {
        let notice = sqlx::query_scalar(
            "INSERT INTO feedback_notifications(feedback_id,user_id,feedback_revision,status)
             VALUES($1,$2,$3,$4) RETURNING notification_id",
        )
        .bind(id)
        .bind(old.user_id)
        .bind(revision)
        .bind(status)
        .fetch_one(&mut *conn)
        .await?;
        if relay {
            notifications::enqueue(conn, notice).await?;
        }
        if reply.is_some() && reply != old.reply.as_deref() {
            reader_email::enqueue_feedback(conn, old.user_id, notice).await?;
        }
        if old.category == "request" {
            sqlx::query(
                "INSERT INTO telegram_outbox(flow_id,kind,feedback_id,feedback_revision)
                 SELECT b.flow_id,'reader',$1,$2 FROM telegram_registrations b JOIN telegram_settings t USING(bot_id)
                 WHERE b.user_id=$3 AND t.running AND coalesce((t.menu#>>'{services,requests}')::boolean,true)"
            ).bind(id).bind(revision).bind(old.user_id).execute(&mut *conn).await?;
        }
    }
    accounts::audit(
        conn,
        None,
        Some(actor),
        "feedback_reviewed",
        json!({"feedback_id":id,"previous_status":old.status,"status":status,"revision":revision,
            "previous_job_id":old.job_id,"job_id":job,"request_id":request_id}),
    )
    .await?;
    Ok(())
}
