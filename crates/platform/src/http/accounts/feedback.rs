use super::*;
use crate::{
    http::{RequestId, books::present},
    pg::{notifications, reader_email},
};
use axum::extract::Extension;
use sqlx::PgConnection;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/me/feedback", get(list).post(create))
        .route("/api/v1/me/feedback/{feedback_id}", get(detail))
        .route("/api/v1/me/notifications", get(inbox))
        .route(
            "/api/v1/admin/feedback/{feedback_id}/deliveries",
            get(delivery_history),
        )
        .route(
            "/api/v1/me/notifications/{notification_id}/read",
            put(mark_read),
        )
        .route("/api/v1/admin/feedback", get(admin_list))
        .route(
            "/api/v1/admin/feedback/{feedback_id}",
            get(admin_detail).put(review),
        )
        .route(
            "/api/v1/admin/notification-deliveries/{notification_id}/retry",
            post(retry),
        )
}

const PUBLIC_FIELDS: &str = "jsonb_build_object(
    'feedback_id',f.feedback_id,'message',f.message,'created_at',f.created_at,
    'item_id',CASE WHEN g.can_read AND NOT i.hidden THEN f.item_id END,
    'media_version_id',CASE WHEN g.can_read AND NOT i.hidden THEN f.media_version_id END,
    'related_request_id',f.related_request_id,'error_code',f.error_code,
    'source',f.source,'category',f.category,'status',f.status,'revision',f.revision,
    'reply',f.reply,'updated_at',f.updated_at)";
const PUBLIC_JOIN: &str = "FROM feedback f LEFT JOIN catalog_items i USING(item_id)
    LEFT JOIN library_grants g ON g.library_id=i.library_id AND g.user_id=f.user_id";

async fn own(conn: &mut PgConnection, user: Uuid, feedback: Uuid) -> Result<Value, Problem> {
    sqlx::query_scalar(&format!(
        "SELECT {PUBLIC_FIELDS} {PUBLIC_JOIN} WHERE f.user_id=$1 AND f.feedback_id=$2"
    ))
    .bind(user)
    .bind(feedback)
    .fetch_optional(conn)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)
}

async fn list(
    State(api): State<Api>,
    headers: HeaderMap,
    Query(page): Query<After>,
) -> Result<Json<Vec<Value>>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Ok(Json(sqlx::query_scalar(&format!(
        "SELECT {PUBLIC_FIELDS} {PUBLIC_JOIN}
         WHERE f.user_id=$1 AND ($2::uuid IS NULL OR f.feedback_id>$2) ORDER BY f.feedback_id LIMIT 50"
    )).bind(principal.user_id).bind(page.after).fetch_all(&mut *conn).await.map_err(pg::Error::from)?))
}

async fn detail(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let feedback = id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Ok(Json(own(&mut conn, principal.user_id, feedback).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Feedback {
    item_id: Option<Uuid>,
    message: String,
    #[serde(default)]
    source: Source,
    #[serde(default)]
    category: Category,
    media_version_id: Option<Uuid>,
    error_code: Option<String>,
    related_request_id: Option<Uuid>,
}

#[derive(Deserialize, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Source {
    #[default]
    Personal,
    Detail,
    Player,
}

impl Source {
    fn name(&self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Detail => "detail",
            Self::Player => "player",
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum Category {
    Playback,
    Metadata,
    Dispute,
    #[default]
    General,
}

impl Category {
    fn name(&self) -> &'static str {
        match self {
            Self::Playback => "playback",
            Self::Metadata => "metadata",
            Self::Dispute => "dispute",
            Self::General => "general",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReviewState {
    Open,
    Working,
    Resolved,
}

impl ReviewState {
    fn name(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Working => "working",
            Self::Resolved => "resolved",
        }
    }
}

async fn create(
    State(api): State<Api>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let headers = request.headers().clone();
    let (input, _) = typed_input::<Feedback>(request).await?;
    if !length(input.message.trim(), 2000)
        || input.message.contains('\0')
        || (input.item_id.is_none()
            && (input.media_version_id.is_some() || input.source != Source::Personal))
        || (input.error_code.is_some() || input.related_request_id.is_some())
            && input.source != Source::Player
        || input.error_code.as_deref().is_some_and(|code| {
            code.is_empty()
                || code.len() > 64
                || !code.as_bytes()[0].is_ascii_uppercase()
                || !code
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        })
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM feedback WHERE user_id=$1 AND created_at>statement_timestamp()-interval '1 day'")
        .bind(principal.user_id).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
    if count >= 10 {
        return Err(pg::Error::Quota("feedback", 10, 86400).into());
    }
    if let Some(item) = input.item_id {
        let visible: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM catalog_items i JOIN library_grants g USING(library_id)
             WHERE i.item_id=$1 AND g.user_id=$2 AND g.can_read AND NOT i.hidden
             AND ($3::uuid IS NULL OR EXISTS(SELECT FROM media_versions WHERE item_id=$1 AND version_id=$3)))",
        ).bind(item).bind(principal.user_id).bind(input.media_version_id)
         .fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
        if !visible {
            return Err(Problem::Missing);
        }
    }
    let feedback = sqlx::query_scalar(
        "INSERT INTO feedback(user_id,item_id,message,source,category,media_version_id,error_code,related_request_id)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING feedback_id",
    ).bind(principal.user_id).bind(input.item_id).bind(input.message.trim()).bind(input.source.name())
      .bind(input.category.name()).bind(input.media_version_id).bind(input.error_code).bind(input.related_request_id)
      .fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
    let result = own(&mut tx, principal.user_id, feedback).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((StatusCode::CREATED, Json(result)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InboxFilter {
    after: Option<Uuid>,
    status: Option<InboxState>,
    category: Option<Category>,
    item_id: Option<Uuid>,
}

pub(super) const UNRESOLVED: &[&str] = &["open", "working"];

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum InboxState {
    Unresolved,
    Open,
    Working,
    Resolved,
}

impl InboxState {
    fn states(&self) -> &'static [&'static str] {
        match self {
            Self::Unresolved => UNRESOLVED,
            Self::Open => &["open"],
            Self::Working => &["working"],
            Self::Resolved => &["resolved"],
        }
    }
}

const ADMIN_FIELDS: &str = "to_jsonb(f) || jsonb_build_object(
    'library_id',CASE WHEN g.can_manage OR g.can_read OR coalesce(g.can_edit,false) OR coalesce(g.can_publish,false) THEN i.library_id END,
    'title',CASE WHEN g.can_manage OR coalesce(g.can_edit,false) OR coalesce(g.can_publish,false)
          OR (g.can_read AND NOT i.hidden) THEN i.title END,
    'delivery', (SELECT jsonb_build_object('notification_id',n.notification_id,'state',d.state,
        'attempts',d.attempts,'error_code',d.error_code,'due_at',d.due_at)
        FROM feedback_notifications n JOIN notification_deliveries d USING(notification_id)
        WHERE n.feedback_id=f.feedback_id ORDER BY n.feedback_revision DESC LIMIT 1))";

async fn admin_list(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<InboxFilter>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let Query(filter) = query.map_err(|_| Problem::Invalid)?;
    let (mut conn, principal) = admin(&api, &headers, false).await?;
    Ok(Json(
        sqlx::query_scalar(&format!(
            "SELECT {ADMIN_FIELDS} FROM feedback f LEFT JOIN catalog_items i USING(item_id)
         LEFT JOIN library_grants g ON g.user_id=$5 AND g.library_id=i.library_id
         WHERE ($1::uuid IS NULL OR f.feedback_id>$1) AND ($2::text[] IS NULL OR f.status=ANY($2))
           AND ($3::text IS NULL OR f.category=$3) AND ($4::uuid IS NULL OR f.item_id=$4)
         ORDER BY f.feedback_id LIMIT 50"
        ))
        .bind(filter.after)
        .bind(filter.status.as_ref().map(InboxState::states))
        .bind(filter.category.as_ref().map(Category::name))
        .bind(filter.item_id)
        .bind(principal.user_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?,
    ))
}

async fn admin_row(
    conn: &mut PgConnection,
    feedback: Uuid,
    operator: Uuid,
) -> Result<Value, Problem> {
    sqlx::query_scalar(&format!("SELECT {ADMIN_FIELDS} FROM feedback f LEFT JOIN catalog_items i USING(item_id)
        LEFT JOIN library_grants g ON g.user_id=$2 AND g.library_id=i.library_id WHERE f.feedback_id=$1"))
        .bind(feedback).bind(operator).fetch_optional(conn).await.map_err(pg::Error::from)?.ok_or(Problem::Missing)
}

async fn admin_detail(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let feedback = id(path)?;
    let (mut conn, principal) = admin(&api, &headers, false).await?;
    Ok(Json(
        admin_row(&mut conn, feedback, principal.user_id).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    revision: i64,
    status: ReviewState,
    reply: Option<String>,
    #[serde(default, deserialize_with = "present")]
    job_id: Option<Option<Uuid>>,
}

async fn review(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let feedback = id(path)?;
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<RequestId>().map(|r| r.0);
    let (review, _) = typed_input::<Review>(request).await?;
    let reply = review.reply.as_deref().map(str::trim);
    if reply.is_some_and(|s| !length(s, 2000) || s.contains('\0')) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let (user, previous, old_status, old_job, old_reply): (Uuid, i64, String, Option<Uuid>, Option<String>) = sqlx::query_as(
        "SELECT user_id,revision,status,job_id,reply FROM feedback WHERE feedback_id=$1 FOR NO KEY UPDATE",
    )
    .bind(feedback)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    if previous != review.revision {
        return Err(Problem::Revision(previous));
    }
    let job_id = review.job_id.unwrap_or(old_job);
    if let Some(job) = job_id {
        let usable: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM feedback f JOIN catalog_items i USING(item_id)
                JOIN scan_jobs j USING(library_id) JOIN library_grants g USING(library_id)
              WHERE f.feedback_id=$1 AND j.job_id=$2 AND g.user_id=$3 AND g.can_manage
                AND (
                  (j.kind='scan' AND j.target_item_id=f.item_id
                   AND (f.media_version_id IS NULL OR j.target_version_id=f.media_version_id))
                  OR (j.kind IN ('prebuild','on_demand')
                   AND (f.media_version_id IS NULL OR j.version_id=f.media_version_id)
                   AND EXISTS (SELECT FROM media_versions v WHERE v.version_id=j.version_id AND v.item_id=f.item_id))
                ))",
        ).bind(feedback).bind(job).bind(principal.user_id).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
        if !usable {
            return Err(Problem::Missing);
        }
    }
    let state = review.status.name();
    let revision: i64 = sqlx::query_scalar(
        "UPDATE feedback SET revision=revision+1,status=$2,reply=coalesce($3,reply),
            job_id=$4,updated_at=clock_timestamp()
         WHERE feedback_id=$1 RETURNING revision",
    )
    .bind(feedback)
    .bind(state)
    .bind(reply)
    .bind(job_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if reply.is_some() || state != old_status {
        let notice = sqlx::query_scalar(
            "INSERT INTO feedback_notifications(feedback_id,user_id,feedback_revision,status)
             VALUES($1,$2,$3,$4) RETURNING notification_id",
        )
        .bind(feedback)
        .bind(user)
        .bind(revision)
        .bind(state)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
        if api.runtime.notification_relay().is_some() {
            notifications::enqueue(&mut tx, notice).await?;
        }
        if reply.is_some() && reply != old_reply.as_deref() {
            reader_email::enqueue_feedback(&mut tx, user, notice).await?;
        }
    }
    store::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "feedback_reviewed",
        json!({"feedback_id":feedback,"previous_status":old_status,"status":state,
            "revision":revision,"previous_job_id":old_job,"job_id":job_id,"request_id":request_id}),
    )
    .await?;
    let result = admin_row(&mut tx, feedback, principal.user_id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeliveryPage {
    before: Option<i64>,
}

async fn delivery_history(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<DeliveryPage>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let feedback = id(path)?;
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    if page.before.is_some_and(|before| before <= 0) {
        return Err(Problem::Invalid);
    }
    let page = sqlx::query_scalar(
        "SELECT delivery.result FROM feedback f
         CROSS JOIN LATERAL (
           WITH page AS (
             SELECT n.notification_id,n.feedback_revision,n.created_at,d.state,d.attempts,d.error_code,d.due_at
             FROM feedback_notifications n JOIN notification_deliveries d USING(notification_id)
             WHERE n.feedback_id=f.feedback_id AND ($2::bigint IS NULL OR n.feedback_revision<$2)
             ORDER BY n.feedback_revision DESC LIMIT 51
           ), head AS (SELECT * FROM page ORDER BY feedback_revision DESC LIMIT 50)
           SELECT jsonb_build_object('items',coalesce(
             (SELECT jsonb_agg(to_jsonb(p) ORDER BY feedback_revision DESC) FROM head p),'[]'),
             'next_before',CASE WHEN (SELECT count(*) FROM page)>50
                            THEN (SELECT min(feedback_revision) FROM head) END) AS result
         ) delivery WHERE f.feedback_id=$1",
    )
    .bind(feedback)
    .bind(page.before)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    Ok(Json(page))
}

async fn inbox(
    State(api): State<Api>,
    headers: HeaderMap,
    Query(page): Query<After>,
) -> Result<Json<Vec<Value>>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Ok(Json(
        sqlx::query_scalar(
            "SELECT to_jsonb(n)-'user_id' FROM feedback_notifications n WHERE user_id=$1
           AND ($2::uuid IS NULL OR notification_id>$2) ORDER BY notification_id LIMIT 50",
        )
        .bind(principal.user_id)
        .bind(page.after)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?,
    ))
}

async fn mark_read(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let notice = id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let updated = sqlx::query(
        "UPDATE feedback_notifications SET read_at=coalesce(read_at,clock_timestamp()) WHERE user_id=$1 AND notification_id=$2",
    ).bind(principal.user_id).bind(notice).execute(&mut *tx).await.map_err(pg::Error::from)?;
    if updated.rows_affected() == 0 {
        return Err(Problem::Missing);
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn retry(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    Extension(request): Extension<RequestId>,
) -> Result<StatusCode, Problem> {
    let notice = id(path)?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    if api.runtime.notification_relay().is_none() {
        return Err(Problem::Conflict);
    }
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    notifications::retry(&mut tx, notice).await?;
    store::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "notification_retried",
        json!({"notification_id":notice,"request_id":request.0}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}
