use axum::{
    Json, Router,
    extract::{
        Path, Query, Request, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Connection, Postgres, pool::PoolConnection};
use uuid::Uuid;

use super::{
    Problem,
    auth::{Api, credential_digest, length, uuid},
    books::typed_input,
    catalog::{Page, PageQuery, library_cursor, page, page_query},
};
use crate::pg::{
    self, accounts as store,
    identity::{self, Library, Principal},
};

mod email;
mod feedback;
mod mail_templates;
mod membership;
mod operations;
mod plugins;
mod smtp;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/site", get(site))
        .route("/api/v1/auth/join", post(join))
        .route("/api/v1/auth/recover", post(recover))
        .route("/api/v1/auth/enroll", post(enroll))
        .route("/api/v1/me", get(me))
        .route("/api/v1/me/password", post(password))
        .route("/api/v1/me/logout-others", post(logout_others))
        .route("/api/v1/me/preferences", put(preferences))
        .route("/api/v1/me/closure", post(closure))
        .route("/api/v1/me/security-events", get(events))
        .route("/api/v1/me/export", get(export_status).post(export_request))
        .route("/api/v1/me/export/{export_id}", get(export_download))
        .route("/api/v1/me/export/{export_id}/next", post(export_next))
        .merge(email::routes())
        .merge(feedback::routes())
        .merge(mail_templates::routes())
        .merge(membership::routes())
        .merge(operations::routes())
        .merge(plugins::routes())
        .merge(smtp::routes())
        .route("/api/v1/admin/rules", get(admin_rules).put(change_rules))
        .route("/api/v1/admin/libraries", get(admin_libraries))
        .route("/api/v1/admin/libraries/{library_id}", get(admin_library))
        .route(
            "/api/v1/admin/invites",
            get(invite_list).post(invite_create),
        )
        .route(
            "/api/v1/admin/invites/{invite_id}/redemptions",
            get(invite_redemptions),
        )
        .route(
            "/api/v1/admin/invites/{invite_id}/revoke",
            post(invite_revoke),
        )
        .route("/api/v1/admin/users", get(users))
        .route("/api/v1/admin/users/{user_id}/state", put(user_state))
        .route(
            "/api/v1/admin/users/{user_id}/grants/{library_id}",
            put(grant),
        )
        .route(
            "/api/v1/admin/users/{user_id}/download-groups/{library_id}",
            put(download_group),
        )
        .route("/api/v1/admin/users/{user_id}/recovery", post(mint_reset))
        .route(
            "/api/v1/admin/users/{user_id}/closure",
            post(decide_closure),
        )
        .route(
            "/api/v1/admin/users/{user_id}/revoke-devices",
            post(revoke_user_devices),
        )
        .route("/api/v1/admin/events", get(admin_events))
        .route("/api/v1/items/{item_id}/publication", put(publication))
        .route(
            "/api/v1/me/downloads/{version_id}",
            axum::routing::delete(release_download),
        )
}

pub(super) async fn admin(
    api: &Api,
    headers: &HeaderMap,
    write: bool,
) -> Result<(PoolConnection<Postgres>, Principal), Problem> {
    let (conn, principal, _) = api.authenticate(headers, write, false).await?;
    if !principal.is_operator {
        return Err(Problem::Forbidden);
    }
    Ok((conn, principal))
}

pub(super) async fn lock_admin_write(
    api: &Api,
    conn: &mut sqlx::PgConnection,
    headers: &HeaderMap,
    principal: &Principal,
) -> Result<(), Problem> {
    let credential = api.credential(headers, true, false)?;
    store::lock_user(conn, principal.user_id).await?;
    if !api
        .authenticate_credential(conn, &credential)
        .await?
        .is_operator
    {
        return Err(Problem::Forbidden);
    }
    Ok(())
}

fn id(path: Result<Path<String>, PathRejection>) -> Result<Uuid, Problem> {
    uuid(&path.map_err(|_| Problem::Invalid)?.0)
}

fn password_fields(username: &str, password: &str) -> bool {
    length(username, 128)
        && !username.contains(['\n', '\r'])
        && length(password, 1024)
        && password.chars().count() >= 12
        && !password.contains(['\n', '\r'])
}

async fn site(State(api): State<Api>) -> Result<Json<Value>, Problem> {
    let mut conn = api.runtime.pg().acquire().await?;
    Ok(Json(store::rules(&mut conn).await?.public()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Join {
    username: String,
    password: String,
    #[serde(default)]
    invite: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

async fn join(
    State(api): State<Api>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), Problem> {
    api.check_origin(request.headers())?;
    let (input, _) = typed_input::<Join>(request).await?;
    if !password_fields(&input.username, &input.password) {
        return Err(Problem::InvalidFields);
    }
    let address = input.email.as_deref().map(email::address).transpose()?;
    api.budget("join", &input.username).await?;
    let invite = input.invite.as_deref().map(credential_digest).transpose()?;
    let hash = api.hash(input.password).await?;
    let mut conn = api.runtime.pg().acquire().await?;
    let user = store::join(
        &mut conn,
        &input.username,
        &hash,
        invite.as_ref().map(|hash| hash.as_slice()),
        address.as_deref(),
    )
    .await
    .map_err(|error| match error {
        pg::Error::Conflict => Problem::Unauthorized,
        other => other.into(),
    })?;
    Ok((StatusCode::CREATED, Json(json!({"user_id": user}))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    username: String,
    password: String,
    code: String,
}

async fn recover(State(api): State<Api>, request: Request) -> Result<StatusCode, Problem> {
    api.check_origin(request.headers())?;
    let (input, _) = typed_input::<Proof>(request).await?;
    if !password_fields(&input.username, &input.password) {
        return Err(Problem::InvalidFields);
    }
    api.budget("recover", &input.username).await?;
    let proof = credential_digest(&input.code)?;
    let hash = api.hash(input.password).await?;
    let mut conn = api.runtime.pg().acquire().await?;
    let account = identity::account(&mut conn, &input.username)
        .await?
        .filter(|account| account.active)
        .ok_or(Problem::Unauthorized)?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    store::lock_user(&mut tx, account.user_id).await?;
    store::change_password(&mut tx, account.user_id, None, Some(&proof), &hash).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn enroll(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    api.check_origin(request.headers())?;
    let (input, _) = typed_input::<Proof>(request).await?;
    if !length(&input.username, 128) || !length(&input.password, 1024) {
        return Err(Problem::InvalidFields);
    }
    api.budget("enroll", &input.username).await?;
    let proof = credential_digest(&input.code)?;
    let account = api.verify(&input.username, input.password).await?;
    let key = api.mfa.as_deref().ok_or(Problem::Unavailable("mfa_key"))?;
    let mut conn = api.runtime.pg().acquire().await?;
    Ok(Json(store::enroll(&mut conn, &account, &proof, key).await?))
}

async fn me(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let data: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object('username',username,'administrator',is_operator,'preferences',preferences,
          'closure_requested_at',closure_requested_at,'closure_decided_at',closure_decided_at,
          'can_scan',EXISTS(SELECT FROM library_grants WHERE user_id=$1 AND can_manage),
          'can_operate',EXISTS(SELECT FROM library_grants WHERE user_id=$1
            AND (can_manage OR coalesce(can_edit,false) OR coalesce(can_publish,false))))
         FROM users WHERE user_id=$1",
    ).bind(principal.user_id).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(data))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Password {
    current_password: String,
    new_password: String,
}

async fn password(State(api): State<Api>, request: Request) -> Result<StatusCode, Problem> {
    let headers = request.headers().clone();
    let (input, _) = typed_input::<Password>(request).await?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let username: String = sqlx::query_scalar("SELECT username FROM users WHERE user_id=$1")
        .bind(principal.user_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    drop(conn);
    if !length(&input.current_password, 1024) || !password_fields(&username, &input.new_password) {
        return Err(Problem::InvalidFields);
    }
    api.budget("recover", &username).await?;
    let verified = match api.verify(&username, input.current_password).await {
        Ok(account) => Ok((account, api.hash(input.new_password).await?)),
        Err(Problem::Unauthorized) => Err(Problem::Domain(
            StatusCode::UNPROCESSABLE_ENTITY,
            "CURRENT_PASSWORD_INCORRECT",
            "当前密码不正确，请重新输入",
        )),
        Err(error) => return Err(error),
    };
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let (account, hash) = verified?;
    store::change_password(
        &mut tx,
        principal.user_id,
        Some(&account.password_hash),
        None,
        &hash,
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn logout_others(State(api): State<Api>, headers: HeaderMap) -> Result<StatusCode, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    store::invalidate(&mut tx, principal.user_id, Some(principal.device_id)).await?;
    sqlx::query("UPDATE devices SET revoked_at=clock_timestamp() WHERE user_id=$1 AND device_id<>$2 AND revoked_at IS NULL")
        .bind(principal.user_id).bind(principal.device_id).execute(&mut *tx).await.map_err(pg::Error::from)?;
    store::audit(
        &mut tx,
        Some(principal.user_id),
        Some(principal.user_id),
        "other_devices_revoked",
        json!({}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Preferences {
    theme: String,
    font_size: u32,
}

async fn preferences(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let (input, _) = typed_input::<Preferences>(request).await?;
    if !matches!(input.theme.as_str(), "system" | "light" | "dark")
        || !(80..=150).contains(&input.font_size)
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let output: Value = sqlx::query_scalar("UPDATE users SET preferences=$2 WHERE user_id=$1 AND disabled_at IS NULL RETURNING preferences")
        .bind(principal.user_id).bind(json!(input)).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?
        .ok_or(Problem::Unauthorized)?;
    Ok(Json(output))
}

async fn closure(State(api): State<Api>, headers: HeaderMap) -> Result<StatusCode, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    if principal.is_operator {
        return Err(Problem::Forbidden);
    }
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    let changed = sqlx::query(
        "UPDATE users SET closure_requested_at=clock_timestamp(),closure_decided_at=NULL
         WHERE user_id=$1 AND disabled_at IS NULL AND (closure_requested_at IS NULL OR closure_decided_at IS NOT NULL)",
    ).bind(principal.user_id).execute(&mut *tx).await.map_err(pg::Error::from)?.rows_affected();
    if changed == 1 {
        store::audit(
            &mut tx,
            Some(principal.user_id),
            Some(principal.user_id),
            "closure_requested",
            json!({}),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn admin_rules(
    State(api): State<Api>,
    headers: HeaderMap,
) -> Result<Json<store::Rules>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Json(store::rules(&mut conn).await?))
}

async fn change_rules(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<store::Rules>, Problem> {
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<super::RequestId>().map(|r| r.0);
    let (rules, _) = typed_input::<store::Rules>(request).await?;
    if !rules.valid() {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    Ok(Json(
        store::update_rules(&mut conn, principal.user_id, rules, request_id).await?,
    ))
}

async fn admin_libraries(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Page<Library>>, Problem> {
    let PageQuery { limit, cursor } = page_query(query)?;
    let after = cursor.as_deref().map(library_cursor).transpose()?;
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let rows = sqlx::query_as::<_,Library>(
        "SELECT library_id,name,availability FROM libraries
         WHERE ($1::text IS NULL OR (normalize(name,NFC) COLLATE public.library_name_order,library_id)>
           (normalize($1,NFC) COLLATE public.library_name_order,$2::uuid))
         ORDER BY normalize(name,NFC) COLLATE public.library_name_order,library_id LIMIT $3",
    ).bind(after.map(|(name,_)|name)).bind(after.map(|(_,id)|id)).bind((limit+1) as i64)
        .fetch_all(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(page(rows, limit, |library| {
        format!("l2.{}.{}", library.library_id, library.name)
    })))
}

async fn admin_library(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Library>, Problem> {
    let id = id(path)?;
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let row =
        sqlx::query_as("SELECT library_id,name,availability FROM libraries WHERE library_id=$1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(pg::Error::from)?
            .ok_or(Problem::Missing)?;
    Ok(Json(row))
}

#[derive(Deserialize)]
struct Earlier {
    before: Option<i64>,
}

async fn events(
    State(api): State<Api>,
    headers: HeaderMap,
    Query(page): Query<Earlier>,
) -> Result<Json<Vec<Value>>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    event_page(&mut conn, Some(principal.user_id), page.before).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuditFilter {
    before: Option<i64>,
    action: Option<String>,
    object: Option<Uuid>,
}

async fn admin_events(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<AuditFilter>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    if page.action.as_deref().is_some_and(|action| {
        !length(action, 64) || !action.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
    }) {
        return Err(Problem::Invalid);
    }
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Json(
        sqlx::query_scalar(
            "SELECT to_jsonb(e) FROM account_events e WHERE ($1::bigint IS NULL OR event_id<$1)
          AND ($2::text IS NULL OR action=$2)
          AND ($3::uuid IS NULL OR subject=$3 OR $3::uuid::text IN (
              details->>'item_id',details->>'job_id',details->>'feedback_id',details->>'library_id',
              details->>'notification_id',details->>'request_id'))
         ORDER BY event_id DESC LIMIT 50",
        )
        .bind(page.before)
        .bind(page.action)
        .bind(page.object)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?,
    ))
}

async fn event_page(
    conn: &mut sqlx::PgConnection,
    subject: Option<Uuid>,
    before: Option<i64>,
) -> Result<Json<Vec<Value>>, Problem> {
    Ok(Json(
        sqlx::query_scalar(
            "SELECT to_jsonb(e) FROM account_events e WHERE ($1::uuid IS NULL OR subject=$1)
           AND ($2::bigint IS NULL OR event_id<$2) ORDER BY event_id DESC LIMIT 50",
        )
        .bind(subject)
        .bind(before)
        .fetch_all(conn)
        .await
        .map_err(pg::Error::from)?,
    ))
}

#[derive(Deserialize)]
struct After {
    after: Option<Uuid>,
}

#[derive(Deserialize)]
struct InviteListQuery {
    after: Option<Uuid>,
    status: Option<InviteStatus>,
    #[serde(default)]
    include_membership: bool,
}

#[derive(Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
enum InviteStatus {
    Active,
    Expired,
    Exhausted,
    Revoked,
}

async fn invite_list(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<InviteListQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    let list = sqlx::query_scalar(
        "SELECT jsonb_build_object(
           'items',(SELECT COALESCE(jsonb_agg(CASE
                       WHEN NOT $3 AND $2::text IS NULL THEN to_jsonb(p)-'membership_days'-'status'
                       WHEN NOT $3 OR p.membership_days IS NULL THEN to_jsonb(p)-'membership_days'
                       ELSE to_jsonb(p) END ORDER BY p.invite_id),'[]') FROM (
             SELECT i.invite_id,i.created_by,i.created_at,i.expires_at,i.library_id,
                    i.can_download,i.max_uses,i.uses,i.revoked_at,i.membership_days,s.status
             FROM invitations i CROSS JOIN LATERAL (SELECT CASE
               WHEN i.revoked_at IS NOT NULL THEN 'revoked'
               WHEN i.expires_at<=statement_timestamp() THEN 'expired'
               WHEN i.uses>=i.max_uses THEN 'exhausted'
               ELSE 'active' END AS status) s
             WHERE ($1::uuid IS NULL OR i.invite_id>$1) AND ($2::text IS NULL OR s.status=$2)
             ORDER BY i.invite_id LIMIT 50
           ) p),
           'statistics',jsonb_build_object('window','all_time','time_zone','UTC',
             'deduplication','one committed redemption per created account','invitations',count(*),
             'committed_redemptions',COALESCE(sum(uses),0),'as_of',statement_timestamp())
         ) FROM invitations",
    )
    .bind(page.after)
    .bind(page.status)
    .bind(page.include_membership)
    .fetch_one(&mut *conn)
    .await
    .map_err(pg::Error::from)?;
    Ok(Json(list))
}

#[derive(Deserialize)]
struct RedemptionQuery {
    after: Option<i64>,
}

#[derive(serde::Serialize, Deserialize)]
struct InviteRedemption {
    #[serde(skip_serializing)]
    event_id: i64,
    user_id: Uuid,
    username: Option<String>,
    redeemed_at: chrono::DateTime<chrono::Utc>,
}

#[derive(serde::Serialize)]
struct InviteRedemptions {
    items: Vec<InviteRedemption>,
    next_after: Option<String>,
}

async fn invite_redemptions(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<RedemptionQuery>, QueryRejection>,
) -> Result<Json<InviteRedemptions>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let invite = id(path)?;
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    if page.after.is_some_and(|after| after <= 0) {
        return Err(Problem::Invalid);
    }
    // The audit action/event_id index supports descending pagination. The time bound
    // also applies when the worker has yet to delete events beyond the retention period.
    let sqlx::types::Json(mut items): sqlx::types::Json<Vec<InviteRedemption>> = sqlx::query_scalar(
        "SELECT (SELECT COALESCE(jsonb_agg(to_jsonb(p) ORDER BY p.event_id DESC),'[]') FROM (
           SELECT e.event_id,u.user_id,CASE WHEN u.erased_at IS NULL THEN u.username END AS username,
                  e.occurred_at AS redeemed_at
           FROM account_events e JOIN users u ON u.user_id=e.subject
           WHERE e.action='account_joined' AND e.details->>'invite_id'=$1::uuid::text
             AND e.occurred_at>=statement_timestamp()-interval '180 days'
             AND ($2::bigint IS NULL OR e.event_id<$2)
           ORDER BY e.event_id DESC LIMIT 51
         ) p) FROM invitations i WHERE i.invite_id=$1",
    )
    .bind(invite)
    .bind(page.after)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    let next_after = if items.len() > 50 {
        items.pop();
        items.last().map(|item| item.event_id.to_string())
    } else {
        None
    };
    Ok(Json(InviteRedemptions { items, next_after }))
}

async fn invite_create(
    State(api): State<Api>,
    request: Request,
) -> Result<(StatusCode, Json<Vec<Value>>), Problem> {
    let headers = request.headers().clone();
    let (input, _) = typed_input::<store::Invitation>(request).await?;
    if !(1..=1000).contains(&input.uses)
        || !(1..=720).contains(&input.hours)
        || input.quantity < 1
        || input.can_download
        || input
            .membership_days
            .is_some_and(|days| !(1..=3650).contains(&days))
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    Ok((
        StatusCode::CREATED,
        Json(store::create_invites(&mut conn, principal.user_id, input).await?),
    ))
}

async fn invite_revoke(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let invite = id(path)?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    let changed = sqlx::query("UPDATE invitations SET revoked_at=clock_timestamp() WHERE invite_id=$1 AND revoked_at IS NULL")
        .bind(invite).execute(&mut *tx).await.map_err(pg::Error::from)?.rows_affected();
    if changed == 1 {
        store::audit(
            &mut tx,
            None,
            Some(principal.user_id),
            "invite_revoked",
            json!({"invite_id":invite}),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct UserListQuery {
    after: Option<Uuid>,
    q: Option<String>,
    #[serde(default)]
    include_membership: bool,
}

async fn users(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<UserListQuery>, QueryRejection>,
) -> Result<Json<Vec<Value>>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    let search = page.q.as_deref().filter(|q| !q.is_empty());
    if search.is_some_and(|q| !length(q, 128)) {
        return Err(Problem::Invalid);
    }
    let items = sqlx::query_scalar(
        "SELECT jsonb_build_object('user_id',u.user_id,'username',u.username,'administrator',u.is_operator,
          'disabled_at',u.disabled_at,'closure_requested_at',u.closure_requested_at,'closure_decided_at',u.closure_decided_at,
          'devices',(SELECT count(*) FROM devices d WHERE d.user_id=u.user_id AND d.revoked_at IS NULL),
          'active_playback',(SELECT count(*) FROM playback_sessions s WHERE s.user_id=u.user_id AND NOT s.closed
                              AND least(s.active_until,s.sync_deadline_at)>statement_timestamp()),
          'active_downloads',(SELECT count(*) FROM active_account_downloads d WHERE d.user_id=u.user_id),
          'grants',(SELECT COALESCE(jsonb_agg((to_jsonb(g)-'user_id') || jsonb_build_object(
              'download_group_member',d.user_id IS NOT NULL,
              'can_download',g.can_read AND d.user_id IS NOT NULL AND u.disabled_at IS NULL
          ) ORDER BY g.library_id),'[]') FROM library_grants g LEFT JOIN library_downloaders d USING(user_id,library_id)
          WHERE g.user_id=u.user_id)) ||
         CASE WHEN $3 THEN jsonb_build_object(
          'membership_expires_at',u.membership_expires_at,'grace_ends_at',u.membership_expires_at+interval '168 hours',
          'membership_status',CASE WHEN u.membership_expires_at IS NULL THEN 'permanent'
            WHEN u.membership_expires_at>statement_timestamp() THEN 'active'
            WHEN u.membership_expires_at+interval '168 hours'>statement_timestamp() THEN 'grace'
            ELSE 'expired' END)
         ELSE '{}'::jsonb END
         FROM users u WHERE erased_at IS NULL AND ($1::uuid IS NULL OR user_id>$1)
           AND ($2::text IS NULL OR strpos(lower(u.username),lower($2))>0)
         ORDER BY user_id LIMIT 50",
    ).bind(page.after).bind(search).bind(page.include_membership).fetch_all(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(items))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountState {
    disabled: bool,
}

async fn user_state(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let user = id(path)?;
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<super::RequestId>().map(|r| r.0);
    let (input, _) = typed_input::<AccountState>(request).await?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    store::lock_user(&mut tx, user).await?;
    let changed = sqlx::query(
        "UPDATE users SET disabled_at=CASE WHEN $2 THEN clock_timestamp() ELSE NULL END
         WHERE user_id=$1 AND NOT is_operator AND erased_at IS NULL AND (disabled_at IS NOT NULL)<>$2",
    ).bind(user).bind(input.disabled).execute(&mut *tx).await.map_err(pg::Error::from)?.rows_affected();
    if changed == 1 {
        if input.disabled {
            store::invalidate(&mut tx, user, None).await?;
            sqlx::query("DELETE FROM account_tokens WHERE user_id=$1")
                .bind(user)
                .execute(&mut *tx)
                .await
                .map_err(pg::Error::from)?;
        }
        store::audit(
            &mut tx,
            Some(user),
            Some(principal.user_id),
            if input.disabled {
                "account_disabled"
            } else {
                "account_restored"
            },
            json!({"request_id":request_id}),
        )
        .await?;
    } else {
        let eligible: bool = sqlx::query_scalar(
            "SELECT NOT is_operator AND erased_at IS NULL FROM users WHERE user_id=$1",
        )
        .bind(user)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
        if !eligible {
            return Err(Problem::Forbidden);
        }
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    read: bool,
    play: bool,
    #[serde(default)]
    download: bool,
    edit: bool,
    manage: bool,
    publish: bool,
}

async fn grant(
    State(api): State<Api>,
    path: Result<Path<(String, String)>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let Path((user, library)) = path.map_err(|_| Problem::Invalid)?;
    let (user, library) = (uuid(&user)?, uuid(&library)?);
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<super::RequestId>().map(|r| r.0);
    let (input, _) = typed_input::<Grant>(request).await?;
    if input.download || (input.play && !input.read) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    store::lock_user(&mut tx, user).await?;
    store::require_library(&mut tx, library).await?;
    let eligible: bool = sqlx::query_scalar("SELECT erased_at IS NULL FROM users WHERE user_id=$1")
        .bind(user)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    if !eligible {
        return Err(Problem::Missing);
    }
    sqlx::query("INSERT INTO library_grants(user_id,library_id,can_read,can_play,can_edit,can_manage,can_publish)
          VALUES($1,$2,$3,$4,$5,$6,$7)
          ON CONFLICT(user_id,library_id) DO UPDATE SET can_read=$3,can_play=$4,can_edit=$5,can_manage=$6,can_publish=$7")
        .bind(user).bind(library).bind(input.read).bind(input.play).bind(input.edit).bind(input.manage).bind(input.publish)
        .execute(&mut *tx).await.map_err(pg::Error::from)?;
    store::audit(
        &mut tx,
        Some(user),
        Some(principal.user_id),
        "library_grant_changed",
        json!({"library_id":library,"rights":input,"request_id":request_id}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DownloadGroup {
    enabled: bool,
}

async fn download_group(
    State(api): State<Api>,
    path: Result<Path<(String, String)>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let Path((user, library)) = path.map_err(|_| Problem::Invalid)?;
    let (user, library) = (uuid(&user)?, uuid(&library)?);
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<super::RequestId>().map(|r| r.0);
    let (input, _) = typed_input::<DownloadGroup>(request).await?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    store::lock_user(&mut tx, user).await?;
    store::require_library(&mut tx, library).await?;
    let (active, can_read): (bool, bool) = sqlx::query_as(
        "SELECT u.disabled_at IS NULL, COALESCE(g.can_read,false) FROM users u
         LEFT JOIN library_grants g ON g.user_id=u.user_id AND g.library_id=$2
         WHERE u.user_id=$1 AND u.erased_at IS NULL",
    )
    .bind(user)
    .bind(library)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    let statement = if input.enabled {
        if !active || !can_read {
            return Err(Problem::Forbidden);
        }
        "INSERT INTO library_downloaders(user_id,library_id) VALUES($1,$2) ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM library_downloaders WHERE user_id=$1 AND library_id=$2"
    };
    let changed = sqlx::query(statement)
        .bind(user)
        .bind(library)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?
        .rows_affected();
    if changed == 1 {
        store::audit(
            &mut tx,
            Some(user),
            Some(principal.user_id),
            "download_group_changed",
            json!({"library_id":library,"enabled":input.enabled,"request_id":request_id}),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn revoke_user_devices(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let user = id(path)?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    store::lock_user(&mut tx, user).await?;
    let eligible: bool = sqlx::query_scalar(
        "SELECT NOT is_operator AND erased_at IS NULL FROM users WHERE user_id=$1",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if !eligible {
        return Err(Problem::Forbidden);
    }
    store::invalidate(&mut tx, user, None).await?;
    sqlx::query(
        "UPDATE devices SET revoked_at=clock_timestamp() WHERE user_id=$1 AND revoked_at IS NULL",
    )
    .bind(user)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    store::audit(
        &mut tx,
        Some(user),
        Some(principal.user_id),
        "administrator_revoked_devices",
        json!({}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn mint_reset(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let code = store::mint(&mut conn, id(path)?, Some(principal.user_id), "password").await?;
    Ok(Json(json!({"code":code,"expires_in_seconds":1800})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClosureDecision {
    erase: bool,
}

async fn decide_closure(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<StatusCode, Problem> {
    let user = id(path)?;
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<super::RequestId>().map(|r| r.0);
    let (decision, _) = typed_input::<ClosureDecision>(request).await?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    let processed: bool = sqlx::query_scalar("SELECT decide_account_closure($1,$2)")
        .bind(user)
        .bind(decision.erase)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    if !processed {
        return Err(Problem::Conflict);
    }
    store::audit(
        &mut tx,
        Some(user),
        Some(principal.user_id),
        if decision.erase {
            "closure_erased"
        } else {
            "closure_declined"
        },
        json!({"request_id":request_id}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    hidden: Option<bool>,
    action: Option<operations::PublicationAction>,
    revision: i64,
}

async fn publication(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let item = id(path)?;
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<super::RequestId>().map(|r| r.0);
    let (input, _) = typed_input::<Publication>(request).await?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let (revision, allowed, visible, current, ready): (i64,bool,bool,String,bool) = sqlx::query_as(
        "SELECT i.revision,COALESCE(g.can_publish,g.can_manage),g.can_read AND NOT i.hidden,
            i.publication,(i.snapshot_only AND snapshot.state='installed') IS TRUE
            OR coalesce(l.state='available' AND r.availability='online' AND i.version_id IS NOT NULL,false)
         FROM catalog_items i JOIN library_grants g USING(library_id)
         LEFT JOIN scan_locations l USING(item_id) LEFT JOIN library_roots r USING(root_id)
         LEFT JOIN media_version_snapshot_states snapshot ON snapshot.version_id=i.version_id
         WHERE i.item_id=$1 AND g.user_id=$2 FOR NO KEY UPDATE OF i",
    ).bind(item).bind(principal.user_id).fetch_optional(&mut *tx).await.map_err(pg::Error::from)?.ok_or(Problem::Missing)?;
    if !allowed {
        return Err(if visible {
            Problem::Forbidden
        } else {
            Problem::Missing
        });
    }
    if revision != input.revision {
        return Err(Problem::Revision(revision));
    }
    use operations::PublicationAction::{Hide, Publish, Remove, Restore};
    let action = match (input.action, input.hidden) {
        (Some(action), None) => action,
        (None, Some(true)) => Hide,
        (None, Some(false)) => Publish,
        _ => return Err(Problem::InvalidFields),
    };
    let next = match action {
        Publish if current == "removed" || current == "draft" && !ready => {
            return Err(Problem::Conflict);
        }
        Publish => "published",
        Hide if current == "draft" || current == "removed" => return Err(Problem::Conflict),
        Hide => "hidden",
        Remove => "removed",
        Restore if current == "removed" => "draft",
        Restore if current == "hidden" => "published",
        Restore => return Err(Problem::Conflict),
    };
    let hidden = next != "published";
    let revision: i64 = sqlx::query_scalar("UPDATE catalog_items SET publication=$2,hidden=$3,revision=revision+1 WHERE item_id=$1 RETURNING revision")
        .bind(item).bind(next).bind(hidden).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
    store::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "publication_changed",
        json!({"item_id":item,"hidden":hidden,"revision":revision,"previous":current,"publication":next,"request_id":request_id}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(
        json!({"item_id":item,"hidden":hidden,"revision":revision,"publication":next}),
    ))
}

async fn export_request(
    State(api): State<Api>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), Problem> {
    queue_export(&api, &headers, None).await
}

async fn export_next(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<(StatusCode, Json<Value>), Problem> {
    queue_export(&api, &headers, Some(id(path)?)).await
}

async fn queue_export(
    api: &Api,
    headers: &HeaderMap,
    previous: Option<Uuid>,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let (mut conn, principal, _) = api.authenticate(headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, headers, &principal).await?;
    let user = principal.user_id;
    sqlx::query("DELETE FROM account_exports WHERE user_id=$1 AND expires_at<=clock_timestamp()")
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let current: Option<Uuid> = sqlx::query_scalar(
        "SELECT export_id FROM account_exports
         WHERE user_id=$1 AND ($2::uuid IS NULL OR previous_id=$2)
         ORDER BY page_number DESC LIMIT 1",
    )
    .bind(user)
    .bind(previous)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if let Some(ticket) = current {
        tx.commit().await.map_err(pg::Error::from)?;
        return Ok((StatusCode::ACCEPTED, Json(json!({"export_id":ticket}))));
    }
    let (number, cursor) = if let Some(prior) = previous {
        let row: Option<(i64,Option<Value>)> = sqlx::query_as(
            "SELECT page_number,next_cursor_state FROM account_exports WHERE user_id=$1 AND export_id=$2",
        ).bind(user).bind(prior).fetch_optional(&mut *tx).await.map_err(pg::Error::from)?;
        let (number, cursor) = row.ok_or(Problem::Missing)?;
        (number + 1, cursor.ok_or(Problem::Conflict)?)
    } else {
        (1, json!({}))
    };
    sqlx::query("SELECT pg_advisory_xact_lock(6064872031)")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM account_exports WHERE size_bytes IS NULL AND error IS NULL AND expires_at>statement_timestamp()",
    ).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
    if pending >= 64 {
        return Err(pg::Error::Quota("export_queue", 64, 2).into());
    }
    let ticket: Uuid = sqlx::query_scalar(
        "INSERT INTO account_exports(user_id,export_id,previous_id,page_number,cursor_state)
         VALUES($1,$2,$3,$4,$5) RETURNING export_id",
    )
    .bind(user)
    .bind(Uuid::new_v4())
    .bind(previous)
    .bind(number)
    .bind(cursor)
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    sqlx::query("DELETE FROM account_exports WHERE user_id=$1 AND page_number<$2-1")
        .bind(user)
        .bind(number)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((StatusCode::ACCEPTED, Json(json!({"export_id":ticket}))))
}

async fn export_status(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let state: Option<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('export_id',export_id,'expires_at',expires_at,'error',error,
          'page_number',page_number,'has_more',next_cursor_state IS NOT NULL,
          'state',CASE WHEN error IS NOT NULL THEN 'failed' WHEN size_bytes IS NULL THEN 'queued' ELSE 'ready' END)
         FROM account_exports WHERE user_id=$1 AND expires_at>statement_timestamp() ORDER BY page_number DESC LIMIT 1",
    ).bind(principal.user_id).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(state.unwrap_or(json!({"state":"none"}))))
}

async fn export_download(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<impl IntoResponse, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let export = id(path)?;
    let size: i32 = sqlx::query_scalar(
        "SELECT size_bytes FROM account_exports WHERE user_id=$1 AND export_id=$2
           AND size_bytes IS NOT NULL AND expires_at>statement_timestamp()",
    )
    .bind(principal.user_id)
    .bind(export)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .ok_or(Problem::Missing)?;
    drop(conn);
    let stream = futures_util::stream::try_unfold(
        (api.runtime, 0),
        move |(runtime, index)| async move {
            if index * 65536 >= size {
                return Ok::<_, std::io::Error>(None);
            }
            let outcome = async {
            let mut conn = runtime.pg().acquire().await?;
            let data: Vec<u8> = sqlx::query_scalar(
                "SELECT c.data FROM account_export_chunks c JOIN account_exports e USING(export_id)
                 JOIN users u USING(user_id) WHERE e.user_id=$1 AND c.export_id=$2 AND c.chunk_index=$3
                 AND u.disabled_at IS NULL AND e.expires_at>statement_timestamp()",
            ).bind(principal.user_id).bind(export).bind(index).fetch_optional(&mut *conn).await?.ok_or(pg::Error::Missing)?;
            Ok::<_,pg::Error>(data)
        }.await;
            let data = outcome.map_err(|error| std::io::Error::other(error.category()))?;
            Ok(Some((axum::body::Bytes::from(data), (runtime, index + 1))))
        },
    );
    let headers = [
        (
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        ),
        (
            axum::http::header::CONTENT_DISPOSITION,
            axum::http::HeaderValue::from_static("attachment; filename=audiobook-account.json"),
        ),
        (
            axum::http::header::CONTENT_LENGTH,
            axum::http::HeaderValue::from(size),
        ),
    ];
    Ok((headers, axum::body::Body::from_stream(stream)))
}

async fn release_download(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    sqlx::query("DELETE FROM download_leases WHERE user_id=$1 AND device_id=$2 AND version_id=$3")
        .bind(principal.user_id)
        .bind(principal.device_id)
        .bind(id(path)?)
        .execute(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}
