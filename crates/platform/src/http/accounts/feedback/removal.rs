use super::*;
use crate::http::cleanup::{LIMIT, Preview};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Revision {
    revision: i64,
}

pub(super) async fn remove_own(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<Revision>, QueryRejection>,
) -> Result<StatusCode, Problem> {
    remove_feedback(
        api,
        headers,
        id(path)?,
        query.map_err(|_| Problem::Invalid)?.revision,
        false,
    )
    .await
}

pub(super) async fn remove_resolved(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<Revision>, QueryRejection>,
) -> Result<StatusCode, Problem> {
    remove_feedback(
        api,
        headers,
        id(path)?,
        query.map_err(|_| Problem::Invalid)?.revision,
        true,
    )
    .await
}

async fn remove_feedback(
    api: Api,
    headers: HeaderMap,
    id: Uuid,
    expected: i64,
    operator: bool,
) -> Result<StatusCode, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    if operator {
        lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    } else {
        api.lock_write(&mut tx, &headers, &principal).await?;
    }
    let (revision, resolved): (i64, bool) = sqlx::query_as(
        "SELECT revision,status='resolved' FROM feedback WHERE feedback_id=$1
           AND CASE WHEN $2 THEN admin_hidden_revision IS DISTINCT FROM revision
                    ELSE user_id=$3 AND reader_hidden_revision IS DISTINCT FROM revision END
         FOR NO KEY UPDATE",
    )
    .bind(id)
    .bind(operator)
    .bind(principal.user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    if revision != expected {
        return Err(Problem::Revision(revision));
    }
    if operator && !resolved {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "FEEDBACK_UNRESOLVED",
            "请先处理完这条反馈。",
        ));
    }
    let statement = if operator {
        "UPDATE feedback SET admin_hidden_revision=revision WHERE feedback_id=$1"
    } else {
        "UPDATE feedback SET reader_hidden_revision=revision WHERE feedback_id=$1"
    };
    sqlx::query(statement)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    if operator {
        store::audit(
            &mut tx,
            None,
            Some(principal.user_id),
            "feedback_history_removed",
            json!({"feedback_id":id,"revision":revision}),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn dismiss(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let notice = id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    if dismiss_ids(&mut tx, principal.user_id, &[notice], false, true).await? == 0 {
        return Err(Problem::Missing);
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn dismiss_ids(
    conn: &mut PgConnection,
    user: Uuid,
    ids: &[Uuid],
    unread: bool,
    include_messages: bool,
) -> Result<u64, Problem> {
    let mut count = sqlx::query(
        "UPDATE feedback_notifications SET dismissed=true
          WHERE user_id=$1 AND notification_id=ANY($2) AND NOT dismissed AND (NOT $3 OR read_at IS NULL)"
    ).bind(user).bind(ids).bind(unread).execute(&mut *conn).await.map_err(pg::Error::from)?.rows_affected();
    if include_messages {
        count += sqlx::query(
            "UPDATE site_message_recipients SET dismissed=true
             WHERE user_id=$1 AND message_id=ANY($2) AND NOT dismissed AND (NOT $3 OR read_at IS NULL)"
        ).bind(user).bind(ids).bind(unread).execute(conn).await.map_err(pg::Error::from)?.rows_affected();
    }
    Ok(count)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    #[serde(default)]
    include_messages: bool,
    unread: bool,
    snapshot: Option<String>,
}

pub(super) async fn cleanup(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<Preview>, Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<Selection>(request).await?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let mut ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT notification_id FROM account_inbox
          WHERE user_id=$1 AND NOT dismissed AND (NOT $2 OR read_at IS NULL)
            AND ($4 OR feedback_id IS NOT NULL)
          ORDER BY created_at,notification_id LIMIT $3",
    )
    .bind(principal.user_id)
    .bind(input.unread)
    .bind((LIMIT + 1) as i64)
    .bind(input.include_messages)
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let preview = Preview::check(
        if input.include_messages {
            "inbox"
        } else {
            "notifications"
        },
        principal.user_id,
        &mut ids,
        input.snapshot.as_deref(),
    )?;
    if input.snapshot.is_some()
        && dismiss_ids(
            &mut tx,
            principal.user_id,
            &ids,
            input.unread,
            input.include_messages,
        )
        .await?
            != preview.count as u64
    {
        return Err(Problem::Conflict);
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(preview))
}
