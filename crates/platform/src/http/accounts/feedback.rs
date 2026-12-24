use super::*;
use crate::{
    http::{RequestId, books::present},
    pg::{notifications, requests},
};
use axum::extract::Extension;
use sqlx::PgConnection;

mod removal;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/me/feedback", get(list).post(create))
        .route(
            "/api/v1/me/feedback/{feedback_id}",
            get(detail).delete(removal::remove_own),
        )
        .route("/api/v1/me/notifications", get(inbox))
        .route(
            "/api/v1/me/notifications/{notification_id}",
            axum::routing::delete(removal::dismiss),
        )
        .route("/api/v1/me/notifications/cleanup", post(removal::cleanup))
        .route("/api/v1/me/notifications/summary", get(inbox_summary))
        .route(
            "/api/v1/admin/feedback/{feedback_id}/deliveries",
            get(delivery_history),
        )
        .route(
            "/api/v1/me/notifications/{notification_id}/read",
            put(mark_read),
        )
        .route(
            "/api/v1/me/notifications/{notification_id}/read-through",
            put(mark_read_through),
        )
        .route("/api/v1/admin/feedback", get(admin_list))
        .route(
            "/api/v1/admin/feedback/{feedback_id}",
            get(admin_detail)
                .put(review)
                .delete(removal::remove_resolved),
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

#[derive(Deserialize)]
struct FeedbackPage {
    after: Option<Uuid>,
    #[serde(default)]
    recent: bool,
}

async fn list(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<FeedbackPage>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    // Keep ID order for existing clients. Creation time is stable across
    // replies, unlike updated_at, so no thread moves behind a paging cursor.
    let order = if page.recent {
        "($2::uuid IS NULL OR (f.created_at, f.feedback_id) <
           (SELECT created_at, feedback_id FROM feedback WHERE user_id=$1 AND feedback_id=$2))
         ORDER BY f.created_at DESC, f.feedback_id DESC"
    } else {
        "($2::uuid IS NULL OR f.feedback_id>$2) ORDER BY f.feedback_id"
    };
    Ok(Json(
        sqlx::query_scalar(&format!(
            "SELECT {PUBLIC_FIELDS} {PUBLIC_JOIN} WHERE f.user_id=$1 AND f.reader_hidden_revision IS DISTINCT FROM f.revision AND {order} LIMIT 50"
        ))
        .bind(principal.user_id)
        .bind(page.after)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?,
    ))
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
    Request,
    Playback,
    Metadata,
    Dispute,
    #[default]
    General,
}

impl Category {
    fn name(&self) -> &'static str {
        match self {
            Self::Request => "request",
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
    let input = typed_input::<Feedback>(request).await?;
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
    if matches!(input.category, Category::Request) {
        if input.item_id.is_some() || input.source != Source::Personal {
            return Err(Problem::InvalidFields);
        }
        let id = requests::create(&mut tx, principal.user_id, &input.message, "personal")
            .await
            .map_err(|err| match err {
                pg::Error::Reused => Problem::Domain(
                    StatusCode::CONFLICT,
                    "REQUEST_DUPLICATE",
                    "这本书已有待处理工单，请查看原工单",
                ),
                pg::Error::Capacity => Problem::Domain(
                    StatusCode::CONFLICT,
                    "REQUEST_LIMIT",
                    "每人最多同时保留 3 张待处理的求书工单",
                ),
                pg::Error::Conflict => Problem::Domain(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "REQUEST_INVALID",
                    "首行书名不超过 200 字，整张工单不超过 1200 字",
                ),
                other => other.into(),
            })?;
        let result = own(&mut tx, principal.user_id, id).await?;
        tx.commit().await.map_err(pg::Error::from)?;
        return Ok((StatusCode::CREATED, Json(result)));
    }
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
    q: Option<String>,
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

// Keep the title used for a keyword match identical to the one this
// operator can see. A hidden or ungranted title must not be searchable.
const ADMIN_VIEW: &str = "SELECT (to_jsonb(f)-'admin_hidden_revision'-'reader_hidden_revision') || jsonb_build_object(
    'library_id',CASE WHEN g.can_manage OR g.can_read OR coalesce(g.can_edit,false) OR coalesce(g.can_publish,false) THEN i.library_id END,
    'title',visible.title,
    'delivery', (SELECT jsonb_build_object('notification_id',n.notification_id,'state',d.state,
        'attempts',d.attempts,'error_code',d.error_code,'due_at',d.due_at)
        FROM feedback_notifications n JOIN notification_deliveries d USING(notification_id)
        WHERE n.feedback_id=f.feedback_id ORDER BY n.feedback_revision DESC LIMIT 1))
    FROM feedback f LEFT JOIN catalog_items i USING(item_id)
    LEFT JOIN library_grants g ON g.user_id=$1 AND g.library_id=i.library_id
    CROSS JOIN LATERAL (
        SELECT CASE WHEN g.can_manage OR g.can_edit OR g.can_publish
            OR (g.can_read AND NOT i.hidden) THEN i.title END AS title
    ) visible";

async fn admin_list(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<InboxFilter>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let Query(filter) = query.map_err(|_| Problem::Invalid)?;
    let (mut conn, principal) = admin(&api, &headers, false).await?;
    inbox_page(&mut conn, principal.user_id, filter)
        .await
        .map(Json)
}

async fn inbox_page(
    conn: &mut PgConnection,
    operator: Uuid,
    filter: InboxFilter,
) -> Result<Vec<Value>, Problem> {
    let term = filter.q.as_deref().map(str::trim);
    if term.is_some_and(|q| !length(q, 128)) {
        return Err(Problem::Invalid);
    }
    sqlx::query_scalar(&format!(
            "{ADMIN_VIEW}
             WHERE f.admin_hidden_revision IS DISTINCT FROM f.revision AND ($2::uuid IS NULL OR f.feedback_id>$2) AND ($3::text[] IS NULL OR f.status=ANY($3))
               AND ($4::text IS NULL OR f.category=$4) AND ($5::uuid IS NULL OR f.item_id=$5)
               AND ($6::text IS NULL OR strpos(lower(f.message),lower($6))>0
                    OR strpos(lower(visible.title),lower($6))>0)
             ORDER BY f.feedback_id LIMIT 50"
        ))
        .bind(operator)
        .bind(filter.after)
        .bind(filter.status.as_ref().map(InboxState::states))
        .bind(filter.category.as_ref().map(Category::name))
        .bind(filter.item_id)
        .bind(term)
        .fetch_all(conn)
        .await
        .map_err(|error| pg::Error::from(error).into())
}

async fn admin_row(
    conn: &mut PgConnection,
    feedback: Uuid,
    operator: Uuid,
) -> Result<Value, Problem> {
    sqlx::query_scalar(&format!("{ADMIN_VIEW} WHERE f.feedback_id=$2"))
        .bind(operator)
        .bind(feedback)
        .fetch_optional(conn)
        .await
        .map_err(pg::Error::from)?
        .ok_or(Problem::Missing)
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
    let review = typed_input::<Review>(request).await?;
    let reply = review.reply.as_deref().map(str::trim);
    if reply.is_some_and(|s| !length(s, 2000) || s.contains('\0')) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    super::lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let previous = requests::lock(&mut tx, feedback).await?;
    if previous.revision != review.revision {
        return Err(Problem::Revision(previous.revision));
    }
    let job_id = review.job_id.unwrap_or(previous.job_id);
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
    requests::review(
        &mut tx,
        previous,
        requests::Review {
            id: feedback,
            actor: principal.user_id,
            status: review.status.name(),
            reply,
            job: job_id,
            request_id,
            relay: api.runtime.notification_relay().is_some(),
        },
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
           WITH visible AS NOT MATERIALIZED (
             SELECT n.notification_id,n.feedback_revision,n.created_at,d.state,d.attempts,d.error_code,d.due_at
             FROM feedback_notifications n JOIN notification_deliveries d USING(notification_id)
             WHERE n.feedback_id=f.feedback_id
           ), page AS (
             SELECT * FROM visible WHERE $2::bigint IS NULL OR feedback_revision<$2
             ORDER BY feedback_revision DESC LIMIT 51
           ), head AS (SELECT * FROM page ORDER BY feedback_revision DESC LIMIT 50)
           SELECT jsonb_build_object('items',coalesce(
             (SELECT jsonb_agg(to_jsonb(p) ORDER BY feedback_revision DESC) FROM head p),'[]'),
             'total_pages',(SELECT (count(*)+49)/50 FROM visible),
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

#[derive(Deserialize)]
struct InboxPage {
    #[serde(default)]
    include_messages: bool,
    after: Option<Uuid>,
    #[serde(default)]
    recent: bool,
    #[serde(default)]
    unread: bool,
}

// Clients that require feedback_id on every row keep their existing list,
// unread count and bulk operations until they explicitly opt in.
#[derive(Deserialize)]
struct InboxScope {
    #[serde(default)]
    include_messages: bool,
}

const NOTICE: &str = "CASE WHEN n.feedback_id IS NOT NULL THEN to_jsonb(n)-'user_id'-'dismissed'-'title'
                     ELSE jsonb_build_object('kind','message','title',n.title,
                       'notification_id',n.notification_id,'created_at',n.created_at,'read_at',n.read_at) END";

async fn inbox(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<InboxPage>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    let order = if page.recent {
        "($2::uuid IS NULL OR (created_at, notification_id) <
           (SELECT created_at, notification_id FROM account_inbox
            WHERE user_id=$1 AND notification_id=$2 AND ($4 OR feedback_id IS NOT NULL)))
         ORDER BY created_at DESC, notification_id DESC"
    } else {
        "($2::uuid IS NULL OR notification_id>$2) ORDER BY notification_id"
    };
    Ok(Json(
        sqlx::query_scalar(&format!(
            "SELECT {NOTICE} FROM account_inbox n
             WHERE user_id=$1 AND NOT dismissed AND (NOT $3 OR read_at IS NULL)
               AND ($4 OR feedback_id IS NOT NULL) AND {order} LIMIT 50",
        ))
        .bind(principal.user_id)
        .bind(page.after)
        .bind(page.unread)
        .bind(page.include_messages)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?,
    ))
}

// Count and preview in the same snapshot, without reading message bodies.
async fn inbox_summary(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<InboxScope>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let Query(scope) = query.map_err(|_| Problem::Invalid)?;
    let summary = sqlx::query_scalar(&format!(
        "WITH recent AS (
            SELECT {NOTICE} AS notice, feedback_id, created_at, notification_id, read_at,
                   count(*) FILTER (WHERE read_at IS NULL) OVER () AS unread
            FROM account_inbox n
            WHERE user_id = $1 AND NOT dismissed AND ($2 OR feedback_id IS NOT NULL)
            ORDER BY (read_at IS NULL) DESC, created_at DESC, notification_id DESC
            LIMIT 5
         )
         SELECT jsonb_build_object(
            'unread', coalesce(max(n.unread), 0),
            'items', coalesce(jsonb_agg(
                CASE WHEN n.feedback_id IS NULL THEN n.notice
                     ELSE n.notice || jsonb_build_object('category', f.category) END
                ORDER BY (n.read_at IS NULL) DESC, n.created_at DESC, n.notification_id DESC
            ), '[]'::jsonb)
         ) FROM recent n LEFT JOIN feedback f ON f.feedback_id = n.feedback_id AND f.user_id = $1",
    ))
    .bind(principal.user_id)
    .bind(scope.include_messages)
    .fetch_one(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    Ok(Json(summary))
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
        "UPDATE feedback_notifications SET read_at=coalesce(read_at,clock_timestamp()) WHERE user_id=$1 AND notification_id=$2 AND NOT dismissed",
    ).bind(principal.user_id).bind(notice).execute(&mut *tx).await.map_err(pg::Error::from)?;
    if updated.rows_affected() == 0 {
        let receipt = sqlx::query(
            "UPDATE site_message_recipients SET read_at=coalesce(read_at,clock_timestamp())
             WHERE user_id=$1 AND message_id=$2 AND NOT dismissed",
        )
        .bind(principal.user_id)
        .bind(notice)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
        if receipt.rows_affected() == 0 {
            return Err(Problem::Missing);
        }
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

// The displayed row bounds both sources. Newer arrivals stay unread on retry.
async fn mark_read_through(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<InboxScope>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let notice = id(path)?;
    let Query(scope) = query.map_err(|_| Problem::Invalid)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let updated: i64 = sqlx::query_scalar(
        "WITH boundary AS (
            SELECT created_at, notification_id FROM account_inbox
            WHERE user_id=$1 AND notification_id=$2 AND NOT dismissed AND ($3 OR feedback_id IS NOT NULL)
         ), changed AS (
            UPDATE feedback_notifications n SET read_at=statement_timestamp()
            FROM boundary b
            WHERE n.user_id=$1 AND n.read_at IS NULL AND NOT n.dismissed
              AND (n.created_at, n.notification_id) <= (b.created_at, b.notification_id)
            RETURNING 1
         ), messages AS (
            UPDATE site_message_recipients r SET read_at=statement_timestamp()
            FROM boundary b, site_messages m
            WHERE $3 AND r.user_id=$1 AND r.message_id=m.message_id AND r.read_at IS NULL
              AND NOT r.dismissed AND m.recalled_at IS NULL
              AND (m.created_at, m.message_id) <= (b.created_at, b.notification_id)
            RETURNING 1
         )
         SELECT (SELECT count(*) FROM changed) + (SELECT count(*) FROM messages) FROM boundary",
    )
    .bind(principal.user_id)
    .bind(notice)
    .bind(scope.include_messages)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(json!({"updated": updated})))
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
    super::lock_admin_write(&api, &mut tx, &headers, &principal).await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Connection;

    #[tokio::test]
    #[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable PostgreSQL database"]
    async fn feedback_search_matches_only_visible_titles_and_literal_text() {
        let path = std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap();
        let url = std::fs::read_to_string(path).unwrap();
        let mut db = PgConnection::connect(url.trim()).await.unwrap();
        let mut tx = db.begin().await.unwrap();
        sqlx::raw_sql(
            "CREATE TEMP TABLE feedback(feedback_id uuid DEFAULT gen_random_uuid(), item_id uuid, message text, status text, category text, revision bigint DEFAULT 1, admin_hidden_revision bigint, reader_hidden_revision bigint);
             CREATE TEMP TABLE catalog_items(item_id uuid DEFAULT gen_random_uuid(), library_id int, title text, hidden bool);
             CREATE TEMP TABLE library_grants(library_id int, user_id uuid, can_read bool, can_edit bool, can_publish bool, can_manage bool);
             CREATE TEMP TABLE feedback_notifications(notification_id uuid, feedback_id uuid, feedback_revision int);
             CREATE TEMP TABLE notification_deliveries(notification_id uuid, state text, attempts int, error_code text, due_at timestamptz);
             INSERT INTO catalog_items(library_id, title, hidden)
                VALUES (1,'Open',false), (1,'Hidden',true), (2,'Outside',false);
             INSERT INTO feedback(item_id,message,status,category)
                SELECT item_id,'进度 80%_未保存','open','playback' FROM catalog_items;",
        )
        .execute(&mut *tx).await.unwrap();
        let operator = Uuid::new_v4();
        sqlx::query("INSERT INTO library_grants VALUES(1,$1,true,false,false,false)")
            .bind(operator)
            .execute(&mut *tx)
            .await
            .unwrap();
        let filter = |term: &str| InboxFilter {
            status: Some(InboxState::Unresolved),
            category: Some(Category::Playback),
            item_id: None,
            after: None,
            q: Some(term.to_owned()),
        };
        for (term, expected) in [
            (" oPeN ", 1),
            ("Hidden", 0),
            ("Outside", 0),
            ("80%_", 3),
            ("80%%", 0),
        ] {
            let result = inbox_page(&mut tx, operator, filter(term)).await.unwrap();
            assert_eq!(result.len(), expected, "search for {term}");
            for row in result {
                assert!(row["title"].is_null() || row["title"] == "Open");
            }
        }
        sqlx::query("UPDATE library_grants SET can_manage=true")
            .execute(&mut *tx)
            .await
            .unwrap();
        assert_eq!(
            inbox_page(&mut tx, operator, filter("Hidden"))
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(inbox_page(&mut tx, operator, filter(" ")).await.is_err());
        assert!(
            inbox_page(&mut tx, operator, filter(&"长".repeat(129)))
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
    }
}
