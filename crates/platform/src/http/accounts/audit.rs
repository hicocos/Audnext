use super::{Api, Problem, admin, length, lock_admin_write, typed_input};
use crate::pg::{self, accounts};
use axum::{
    Json, Router,
    extract::{
        Path, Query, Request, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Connection;
use uuid::Uuid;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route(
            "/api/v1/me/security-events",
            get(events).delete(clear_security),
        )
        .route(
            "/api/v1/me/security-events/{event_id}",
            delete(remove_security),
        )
        .route("/api/v1/admin/events", get(admin_events))
        .route("/api/v1/admin/events/{event_id}", delete(remove_event))
        .route(
            "/api/v1/admin/events/policy",
            get(policy).put(update_policy),
        )
        .route("/api/v1/admin/events/cleanup", post(cleanup))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Earlier {
    before: Option<i64>,
}

async fn events(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<Earlier>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Ok(Json(
        sqlx::query_scalar(
            "SELECT to_jsonb(e)-'hidden_from_audit'-'hidden_from_subject' FROM account_events e
             WHERE subject=$1 AND NOT hidden_from_subject
             AND ($2::bigint IS NULL OR event_id<$2) ORDER BY event_id DESC LIMIT 50",
        )
        .bind(principal.user_id)
        .bind(page.before)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Through {
    through: i64,
}

async fn clear_security(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<Through>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    if page.through <= 0 {
        return Err(Problem::Invalid);
    }
    Ok(Json(
        json!({"removed":hide(&api,&headers,page.through,true).await?}),
    ))
}

async fn remove_security(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<i64>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let Path(id) = path.map_err(|_| Problem::Invalid)?;
    if id <= 0 {
        return Err(Problem::Invalid);
    }
    if hide(&api, &headers, id, false).await? == 0 {
        return Err(Problem::Missing);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn hide(api: &Api, headers: &HeaderMap, through: i64, all: bool) -> Result<u64, Problem> {
    let (mut conn, principal, _) = api.authenticate(headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, headers, &principal).await?;
    let count = sqlx::query(
        "UPDATE account_events SET hidden_from_subject=true
        WHERE subject=$1 AND NOT hidden_from_subject AND event_id<=$2 AND ($3 OR event_id=$2)",
    )
    .bind(principal.user_id)
    .bind(through)
    .bind(all)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .rows_affected();
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(count)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuditFilter {
    before: Option<i64>,
    action: Option<String>,
    object: Option<Uuid>,
    scope: Option<String>,
    q: Option<String>,
    days: Option<i32>,
    #[serde(default)]
    include_names: bool,
}

fn valid_action(action: &str) -> bool {
    length(action, 64) && action.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

async fn admin_events(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<AuditFilter>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    if page.action.as_deref().is_some_and(|s| !valid_action(s))
        || page.q.as_deref().is_some_and(|s| !length(s, 128))
        || page.days.is_some_and(|d| !(1..=180).contains(&d))
    {
        return Err(Problem::Invalid);
    }
    let routine = match page.scope.as_deref() {
        Some("important") => Some(false),
        Some("routine") => Some(true),
        Some("all") | None => None,
        _ => return Err(Problem::Invalid),
    };
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Json(
        sqlx::query_scalar(
            "SELECT (to_jsonb(e)-'hidden_from_audit'-'hidden_from_subject') ||
              CASE WHEN $7 THEN jsonb_build_object('actor_name',a.username,'subject_name',s.username,
                'routine',routine_account_event(e.action)) ELSE '{}'::jsonb END
             FROM account_events e LEFT JOIN users a ON a.user_id=e.actor AND a.erased_at IS NULL
             LEFT JOIN users s ON s.user_id=e.subject AND s.erased_at IS NULL
             WHERE NOT hidden_from_audit AND ($1::bigint IS NULL OR event_id<$1)
          AND ($2::text IS NULL OR action=$2)
          AND ($3::uuid IS NULL OR subject=$3 OR actor=$3 OR $3::uuid::text IN (
              details->>'item_id',details->>'job_id',details->>'feedback_id',details->>'library_id',
              details->>'notification_id',details->>'request_id',details->>'device_id',details->>'invite_id',details->>'batch_id',
              details->>'group_id',details->>'root_id',details->>'entity_id')
              OR (details->'invite_ids') ? ($3::uuid::text)
              OR (details->'added') ? ($3::uuid::text)
              OR (details->'removed') ? ($3::uuid::text))
          AND ($4::boolean IS NULL OR routine_account_event(e.action)=$4)
          AND ($5::text IS NULL OR strpos(lower(a.username),lower($5))>0 OR strpos(lower(s.username),lower($5))>0
                    OR strpos(lower(e.details->>'name'),lower($5))>0)
          AND ($6::int IS NULL OR occurred_at>=statement_timestamp()-make_interval(days=>$6))
         ORDER BY event_id DESC LIMIT 50",
        )
        .bind(page.before).bind(page.action).bind(page.object).bind(routine).bind(page.q).bind(page.days).bind(page.include_names)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?,
    ))
}

async fn remove_event(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<i64>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let Path(event) = path.map_err(|_| Problem::Invalid)?;
    if event <= 0 {
        return Err(Problem::Invalid);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let removed: Option<String> = sqlx::query_scalar(
        "UPDATE account_events SET hidden_from_audit=true
         WHERE event_id=$1 AND NOT hidden_from_audit AND routine_account_event(action)
         RETURNING action",
    )
    .bind(event)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let Some(action) = removed else {
        let protected: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM account_events WHERE event_id=$1 AND NOT routine_account_event(action))"
        ).bind(event).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
        return Err(if protected {
            Problem::Domain(
                StatusCode::CONFLICT,
                "PROTECTED_EVENT",
                "重要审计记录保留 180 天，不能手动删除。",
            )
        } else {
            Problem::Missing
        });
    };
    accounts::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "routine_events_cleared",
        json!({"count":1,"event_id":event,"action":action}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn policy(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Json(sqlx::query_scalar(
        "SELECT jsonb_build_object('revision',revision,'routine_days',routine_days,'important_days',180,
                'routine',r,'important',t-r)
         FROM audit_policy CROSS JOIN (SELECT count(*) FILTER(WHERE routine_account_event(action)) AS r,
             count(*) AS t FROM account_events WHERE NOT hidden_from_audit) totals"
    ).fetch_one(&mut *conn).await.map_err(pg::Error::from)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    revision: i64,
    routine_days: i32,
}

async fn update_policy(State(api): State<Api>, request: Request) -> Result<StatusCode, Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<Policy>(request).await?;
    if !matches!(input.routine_days, 7 | 14 | 30 | 60 | 90 | 180) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let (revision, previous): (i64, i32) =
        sqlx::query_as("SELECT revision,routine_days FROM audit_policy FOR UPDATE")
            .fetch_one(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    if revision != input.revision {
        return Err(Problem::Revision(revision));
    }
    if input.routine_days != previous {
        sqlx::query("UPDATE audit_policy SET revision=revision+1,routine_days=$1")
            .bind(input.routine_days)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
        accounts::audit(
            &mut tx,
            None,
            Some(principal.user_id),
            "audit_policy_changed",
            json!({"previous":previous,"routine_days":input.routine_days}),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cleanup {
    days: i32,
    action: Option<String>,
    through: Option<i64>,
    expected: Option<i64>,
    #[serde(default)]
    confirm: bool,
}

async fn cleanup(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<Cleanup>(request).await?;
    if !(0..=180).contains(&input.days)
        || input.action.as_deref().is_some_and(|s| !valid_action(s))
        || (input.confirm
            && (input.through.unwrap_or_default() < 1 || input.expected.unwrap_or_default() < 1))
        || (!input.confirm && (input.through.is_some() || input.expected.is_some()))
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    // The preview defines the high-water mark. Later sign-ins, even those
    // created between the confirmation dialog and submission, remain visible.
    let (count,through):(i64,i64)=sqlx::query_as(
        "SELECT count(*),COALESCE(max(event_id),0) FROM (
             SELECT event_id FROM account_events WHERE NOT hidden_from_audit AND routine_account_event(action)
             AND ($1::text IS NULL OR action=$1)
             AND occurred_at < statement_timestamp()-make_interval(days=>$2)
             AND ($3::bigint IS NULL OR event_id<=$3) ORDER BY event_id LIMIT 10000
        ) batch"
    ).bind(&input.action).bind(input.days).bind(input.through).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
    if input.confirm {
        if input.expected != Some(count) || input.through != Some(through) {
            return Err(Problem::Conflict);
        }
        let removed=sqlx::query(
            "UPDATE account_events SET hidden_from_audit=true
             WHERE NOT hidden_from_audit AND routine_account_event(action)
               AND ($1::text IS NULL OR action=$1) AND occurred_at < statement_timestamp()-make_interval(days=>$2)
               AND event_id<=$3"
        ).bind(&input.action).bind(input.days).bind(through).execute(&mut *tx).await.map_err(pg::Error::from)?.rows_affected();
        if removed != count as u64 {
            return Err(Problem::Conflict);
        }
        accounts::audit(
            &mut tx,
            None,
            Some(principal.user_id),
            "routine_events_cleared",
            json!({"count":count,"through":through,"days":input.days,"action":input.action}),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(
        json!({"count":count,"through":through,"confirmed":input.confirm}),
    ))
}
