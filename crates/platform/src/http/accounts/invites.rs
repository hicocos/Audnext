use super::{
    Api, Problem, admin, credential_digest, email, id, length, lock_admin_write, password_fields,
    typed_input, uuid,
};
use crate::http::cleanup::{LIMIT, Preview};
use crate::{
    http::{
        auth::{issue_session, single_header},
        geetest::Verification,
    },
    pg::{
        self,
        accounts::{
            audit,
            invites::{self as store, JoinError},
        },
        identity,
    },
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, Request, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderMap, HeaderName, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Connection;
use uuid::Uuid;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/auth/invite", post(validate))
        .route("/api/v1/auth/registration-code", post(send_code))
        .route("/api/v1/auth/join", post(join))
        .route("/api/v1/admin/invites", get(list).post(create))
        .route("/api/v1/admin/invites/cleanup", post(cleanup))
        .route("/api/v1/admin/invites/{invite_id}", delete(remove_code))
        .route(
            "/api/v1/admin/invites/batches/{batch_id}",
            delete(remove_batch),
        )
        .route(
            "/api/v1/admin/invites/batches/{batch_id}/generate",
            post(generate),
        )
        .route(
            "/api/v1/admin/invites/batches/{batch_id}/codes",
            post(codes),
        )
        .route(
            "/api/v1/admin/invites/batches/{batch_id}/revoke",
            post(revoke_batch),
        )
        .route(
            "/api/v1/admin/invites/{invite_id}/redemptions",
            get(invite_redemptions),
        )
        .route("/api/v1/admin/invites/{invite_id}/revoke", post(revoke))
}

impl From<JoinError> for Problem {
    fn from(error: JoinError) -> Self {
        use StatusCode as S;
        let (status, code, message) = match error {
            JoinError::Store(other) => return other.into(),
            JoinError::Closed => (S::FORBIDDEN, "REGISTRATION_CLOSED", "站点已关闭注册"),
            JoinError::Required => (S::UNPROCESSABLE_ENTITY, "INVITE_REQUIRED", "请输入邀请码"),
            JoinError::Invalid => (
                S::UNPROCESSABLE_ENTITY,
                "INVITE_INVALID",
                "邀请码有误，请核对后重试",
            ),
            JoinError::Revoked => (
                S::GONE,
                "INVITE_REVOKED",
                "这个邀请码已失效，请联系管理员获取新码",
            ),
            JoinError::Used => (
                S::CONFLICT,
                "INVITE_USED",
                "这个邀请码已使用。如果你已完成注册，请直接登录",
            ),
            JoinError::EmailRequired => (
                S::UNPROCESSABLE_ENTITY,
                "EMAIL_CODE_REQUIRED",
                "请输入邮箱和邮箱验证码",
            ),
            JoinError::EmailInvalid => (
                S::UNPROCESSABLE_ENTITY,
                "EMAIL_CODE_INVALID",
                "邮箱验证码错误或已失效，请检查邮箱并使用最新验证码",
            ),
            JoinError::EmailDisabled => (
                S::CONFLICT,
                "EMAIL_VERIFICATION_DISABLED",
                "注册邮箱验证已关闭，请刷新注册页面",
            ),
            JoinError::Designated => (
                S::FORBIDDEN,
                "INVITE_DESIGNATED",
                "这个邀请码仅限指定用户名注册",
            ),
            JoinError::NameTaken => (S::CONFLICT, "USERNAME_TAKEN", "账号名已被使用，请换一个"),
        };
        Self::Domain(status, code, message)
    }
}

pub(in crate::http) fn digest(raw: &str) -> Result<[u8; 32], JoinError> {
    let code = raw.trim();
    if code.len() == 43 {
        credential_digest(code).map_err(|_| JoinError::Invalid)
    } else {
        identity::short_invitation_digest(code).ok_or(JoinError::Invalid)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckInvite {
    geetest: Option<crate::http::geetest::Proof>,
    invite: String,
}

async fn validate(State(api): State<Api>, request: Request) -> Result<StatusCode, Problem> {
    api.check_origin(request.headers())?;
    let input = typed_input::<CheckInvite>(request).await?;
    let code = digest(&input.invite)?;
    api.guard(
        crate::http::geetest::Scene::Invite,
        "invite",
        &input.invite,
        input.geetest,
    )
    .await?;
    let mut conn = api.runtime.pg().acquire().await?;
    store::validate(&mut conn, &code).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendCode {
    telegram: Option<crate::http::telegram::Proof>,
    geetest: Option<crate::http::geetest::Proof>,
    email: String,
    invite: Option<String>,
}

async fn send_code(State(api): State<Api>, request: Request) -> Result<StatusCode, Problem> {
    api.check_origin(request.headers())?;
    let input = typed_input::<SendCode>(request).await?;
    let address = email::address(&input.email)?;
    let invite = input.invite.as_deref().map(digest).transpose()?;
    api.guard(
        crate::http::geetest::Scene::RegistrationCode,
        "signup_email",
        &address,
        input.geetest,
    )
    .await?;
    let proof = crate::http::telegram::verify(&api.runtime, input.telegram).await?;
    let mut conn = api.runtime.pg().acquire().await?;
    let draft = pg::telegram::registration(&mut conn, proof, None, false).await?;
    let invite = invite.as_ref().map(|d| d.as_slice());
    let invite = match &draft {
        Some(row) => row.invitation(invite)?,
        None => invite,
    };
    let (id, mail) =
        store::verification::prepare(&mut conn, &address, invite, &api.invite_key).await?;
    drop(conn);
    if crate::smtp::send(&api.runtime, &address, mail, id, None)
        .await
        .is_err()
    {
        let mut conn = api.runtime.pg().acquire().await?;
        store::verification::discard(&mut conn, &address, id).await?;
        return Err(Problem::Domain(
            StatusCode::BAD_GATEWAY,
            "REGISTRATION_EMAIL_FAILED",
            "验证码发送失败，请检查邮箱地址或联系管理员",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Join {
    telegram: Option<crate::http::telegram::Proof>,
    geetest: Option<crate::http::geetest::Proof>,
    web_device_name: Option<String>,
    username: String,
    password: String,
    invite: Option<String>,
    email: Option<String>,
    email_code: Option<String>,
}

async fn join(State(api): State<Api>, request: Request) -> Result<Response, Problem> {
    api.check_origin(request.headers())?;
    let cookies = api.cookies(request.headers());
    let input = typed_input::<Join>(request).await?;
    if input
        .web_device_name
        .as_deref()
        .is_some_and(|s| !length(s, 128))
    {
        return Err(Problem::InvalidFields);
    }
    super::reject_han(&input.username)?;
    super::reject_han(&input.password)?;
    const MIN_REGISTRATION_CHARS: usize = 6;
    if input.username.chars().count() < MIN_REGISTRATION_CHARS
        || input.username.trim() != input.username
        || !password_fields(&input.username, &input.password, MIN_REGISTRATION_CHARS)
    {
        return Err(Problem::Domain(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_REGISTRATION",
            "用户名须为 6 至 128 个字符，密码须为 6 至 1024 个字符",
        ));
    }
    let address = input.email.as_deref().map(email::address).transpose()?;
    let invite = input.invite.as_deref().map(digest).transpose()?;
    let verification = api
        .guard(
            crate::http::geetest::Scene::Join,
            "join",
            &input.username,
            input.geetest,
        )
        .await?;
    let proof = crate::http::telegram::verify(&api.runtime, input.telegram).await?;
    // Do not spend a password-hashing slot on missing/expired Telegram proof.
    {
        let mut conn = api.runtime.pg().acquire().await?;
        pg::telegram::registration(&mut conn, proof, Some(&input.username), false).await?;
    }
    let hash = api.hash(input.password).await?;
    let mut conn = api.runtime.pg().acquire().await?;
    let user = store::join(
        &mut conn,
        &input.username,
        &hash,
        invite.as_ref().map(|hash| hash.as_slice()),
        store::verification::Email {
            address: address.as_deref(),
            code: input.email_code.as_deref(),
            key: &api.invite_key,
        },
        proof,
    )
    .await?;
    drop(conn);
    // Only a verified registration can sign in as the exact reader just created.
    // A disabled join rule (even with a supplied proof) must not waive login rules.
    if verification == Verification::Passed
        && let Some(name) = input.web_device_name
    {
        let account = identity::Account {
            user_id: user,
            password_hash: hash,
            active: true,
            is_operator: false,
        };
        match issue_session(
            &api,
            &account,
            None,
            &name,
            identity::Transport::Web,
            None,
            cookies,
        )
        .await
        {
            Ok(response) => return Ok((StatusCode::CREATED, response).into_response()),
            // The account and invitation have already committed. Never report
            // a failed registration or ask the caller to repeat the write.
            Err(_) => tracing::warn!(event = "registration_session_failed"),
        }
    }
    Ok((StatusCode::CREATED, Json(json!({"user_id":user}))).into_response())
}

#[derive(Deserialize)]
struct BatchQuery {
    after: Option<Uuid>,
    status: Option<String>,
    q: Option<String>,
}

async fn list(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<BatchQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    if !matches!(
        page.status.as_deref(),
        None | Some("active" | "used" | "revoked" | "pending")
    ) || page.q.as_deref().is_some_and(|q| !length(q, 128))
    {
        return Err(Problem::Invalid);
    }
    let (mut conn, principal) = admin(&api, &headers, false).await?;
    let mut result: Value = sqlx::query_scalar(
        "WITH totals AS (
             SELECT batch_id,count(*) FILTER (WHERE status='active') AS active,
               count(*) FILTER (WHERE status='used') AS used,
               count(*) FILTER (WHERE status='revoked') AS revoked,sum(uses) AS joined
             FROM invite_state GROUP BY batch_id
         ), batches AS (
             SELECT b.batch_id,b.created_at,b.note,b.quantity,b.generated,b.membership_days,
               b.group_id,b.library_id,g.name AS group_name,l.name AS library_name,
               b.cancelled_at IS NULL AND b.generated<b.quantity AS pending,
               b.created_by=$4 AS mine,t.active,t.used,t.revoked,t.joined
             FROM invite_batches b JOIN totals t USING(batch_id)
             LEFT JOIN access_groups g USING(group_id) LEFT JOIN libraries l USING(library_id)
             WHERE ($3::text IS NULL OR strpos(lower(concat_ws(' ',b.note,g.name,l.name)),lower($3))>0)
         ), matched AS (
             SELECT * FROM batches b
             WHERE CASE $2::text WHEN 'active' THEN b.active>0 WHEN 'used' THEN b.used>0
                   WHEN 'revoked' THEN b.revoked>0 WHEN 'pending' THEN b.pending ELSE true END
         ), filtered AS (
             SELECT b.* FROM matched b LEFT JOIN invite_batches prev ON prev.batch_id=$1
             WHERE ($1::uuid IS NULL OR b.created_at<prev.created_at OR
                    (b.created_at=prev.created_at AND b.batch_id>$1))
             ORDER BY b.created_at DESC,b.batch_id LIMIT 31
         ) SELECT jsonb_build_object(
           'total_pages',(SELECT (count(*)+29)/30 FROM matched),
           'items',(SELECT COALESCE(jsonb_agg(to_jsonb(f) ORDER BY created_at DESC,batch_id),'[]') FROM filtered f),
           'statistics',jsonb_build_object('active',COALESCE(sum(active),0),'joined',COALESCE(sum(joined),0),
               'revoked',COALESCE(sum(revoked),0),'pending',count(*) FILTER (WHERE pending))) FROM batches"
    ).bind(page.after).bind(page.status).bind(page.q).bind(principal.user_id)
        .fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
    let items = result["items"]
        .as_array_mut()
        .ok_or(Problem::Unavailable("invite_list"))?;
    let next = if items.len() > 30 {
        items.pop();
        items[29]["batch_id"].clone()
    } else {
        Value::Null
    };
    result["next_after"] = next;
    Ok(Json(result))
}

// Preserve the original single-use registration contract. A legacy client
// cannot accidentally issue a renewal code or set an unrecognized policy.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewInvites {
    quantity: i64,
    #[serde(default)]
    note: String,
    group_id: Option<Uuid>,
    group_revision: Option<i64>,
    membership_days: Option<i32>,
}

async fn create(
    State(api): State<Api>,
    request: Request,
) -> Result<(StatusCode, Json<store::Progress>), Problem> {
    let headers = request.headers().clone();
    let key = single_header(&headers, HeaderName::from_static("idempotency-key"))
        .map_err(|_| Problem::Invalid)?
        .map(uuid)
        .transpose()?
        .unwrap_or_else(Uuid::new_v4);
    let legacy = typed_input::<NewInvites>(request).await?;
    let input = store::Issue {
        kind: "invite".to_owned(),
        quantity: legacy.quantity,
        note: legacy.note.trim().to_owned(),
        group_id: legacy.group_id,
        group_revision: legacy.group_revision,
        membership_days: legacy.membership_days,
        max_uses: 1,
        per_user_limit: 1,
        redeem_until: None,
        designated_username: None,
        target_user_id: None,
    };
    if !input.valid() || key.is_nil() {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let result = store::issue(&mut tx, principal.user_id, key, input, &api.invite_key).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((StatusCode::CREATED, Json(result)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resume {
    offset: i64,
}

pub(super) async fn generate(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<store::Progress>, Problem> {
    let batch = id(path)?;
    let headers = request.headers().clone();
    let input = typed_input::<Resume>(request).await?;
    if input.offset < 0 {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let result = store::resume(
        &mut tx,
        principal.user_id,
        batch,
        input.offset,
        &api.invite_key,
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(result))
}

#[derive(Deserialize)]
struct CodeQuery {
    after: Option<i64>,
    status: Option<String>,
    #[serde(default)]
    include_total: bool,
}

#[derive(sqlx::FromRow, serde::Serialize)]
struct Entry {
    invite_id: Uuid,
    position: i64,
    status: String,
    uses: i32,
    max_uses: i32,
    username: Option<String>,
    redeemed_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(skip)]
    token_hash: Vec<u8>,
    #[sqlx(default)]
    code: Option<String>,
}

async fn codes(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<CodeQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let batch = id(path)?;
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    if !matches!(
        page.status.as_deref(),
        None | Some("active" | "used" | "revoked")
    ) || page.after.is_some_and(|p| p < 0)
    {
        return Err(Problem::Invalid);
    }
    // Require an explicit, same-origin admin action before revealing credentials.
    let (mut conn, _) = admin(&api, &headers, true).await?;
    let mut tx = pg::catalog::read_snapshot(&mut conn).await?;
    let mut entries:Vec<Entry> = sqlx::query_as(
        "SELECT i.invite_id,i.position,i.status,i.token_hash,i.uses,i.max_uses,r.username,r.redeemed_at
         FROM invite_state i LEFT JOIN LATERAL (
           SELECT CASE WHEN u.erased_at IS NULL THEN u.username END AS username,e.occurred_at AS redeemed_at
           FROM account_events e JOIN users u ON u.user_id=e.subject
           WHERE i.uses>0 AND e.action='account_joined' AND e.details->>'invite_id'=i.invite_id::text
             AND e.occurred_at>=statement_timestamp()-interval '180 days'
           ORDER BY e.event_id DESC LIMIT 1
         ) r ON true WHERE i.batch_id=$1 AND i.position>$2 AND ($3::text IS NULL OR i.status=$3)
         ORDER BY i.position LIMIT $4"
    ).bind(batch).bind(page.after.unwrap_or_default()).bind(&page.status).bind(store::PAGE+1)
        .fetch_all(&mut *tx).await.map_err(pg::Error::from)?;
    if entries.is_empty()
        && !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM invitations WHERE batch_id=$1)",
        )
        .bind(batch)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?
    {
        return Err(Problem::Missing);
    }
    let next_after = if entries.len() as i64 > store::PAGE {
        entries.pop();
        entries.last().map(|entry| entry.position)
    } else {
        None
    };
    // A bulk copy can traverse many pages. Only the interactive picker needs a count.
    let total = if page.include_total && (page.after.is_some() || next_after.is_some()) {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM invite_state WHERE batch_id=$1 AND ($2::text IS NULL OR status=$2)",
        )
        .bind(batch)
        .bind(&page.status)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)? as u64
    } else {
        entries.len() as u64
    };
    tx.commit().await.map_err(pg::Error::from)?;
    for entry in &mut entries {
        if entry.status == "active" {
            let code = identity::invitation_code(&api.invite_key, entry.invite_id);
            if identity::digest(&code).as_slice() == entry.token_hash {
                entry.code = Some(code);
            }
        }
    }
    let mut result = json!({"items":entries,"next_after":next_after});
    if page.include_total {
        result["total_pages"] = json!(total.div_ceil(store::PAGE as u64));
    }
    Ok(Json(result))
}

async fn revoke(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let invite = id(path)?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let batch: Option<Uuid> = sqlx::query_scalar(
        "UPDATE invitations SET revoked_at=clock_timestamp()
         WHERE invite_id=$1 AND revoked_at IS NULL AND uses<max_uses
           AND (legacy_until IS NULL OR legacy_until>clock_timestamp()) RETURNING batch_id",
    )
    .bind(invite)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if let Some(batch_id) = batch {
        audit(
            &mut tx,
            None,
            Some(principal.user_id),
            "invite_revoked",
            json!({"invite_id":invite,"batch_id":batch_id}),
        )
        .await?;
    } else {
        let status: String =
            sqlx::query_scalar("SELECT status FROM invite_state WHERE invite_id=$1")
                .bind(invite)
                .fetch_optional(&mut *tx)
                .await
                .map_err(pg::Error::from)?
                .ok_or(Problem::Missing)?;
        if status == "used" {
            return Err(Problem::Domain(
                StatusCode::CONFLICT,
                "INVITE_USED",
                "邀请码已被使用，无法撤销",
            ));
        }
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn revoke_batch(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let batch = id(path)?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let changed: Option<bool> = sqlx::query_scalar(
        "UPDATE invite_batches SET cancelled_at=clock_timestamp()
         WHERE batch_id=$1 AND kind='invite' AND cancelled_at IS NULL RETURNING generated<quantity",
    )
    .bind(batch)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let Some(pending) = changed else {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT FROM invitations WHERE batch_id=$1)")
                .bind(batch)
                .fetch_one(&mut *tx)
                .await
                .map_err(pg::Error::from)?;
        return if exists {
            Ok(Json(json!({"revoked":0})))
        } else {
            Err(Problem::Missing)
        };
    };
    let count = sqlx::query(
        "UPDATE invitations SET revoked_at=clock_timestamp()
         WHERE batch_id=$1 AND revoked_at IS NULL AND uses<max_uses
           AND (legacy_until IS NULL OR legacy_until>clock_timestamp())",
    )
    .bind(batch)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .rows_affected();
    if count > 0 || pending {
        audit(
            &mut tx,
            None,
            Some(principal.user_id),
            "invite_batch_revoked",
            json!({"batch_id":batch,"quantity":count}),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(json!({"revoked":count})))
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
    total_pages: i64,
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
    let (total_pages, sqlx::types::Json(mut items)): (i64, sqlx::types::Json<Vec<InviteRedemption>>) = sqlx::query_as(
        "WITH visible AS NOT MATERIALIZED (
           SELECT e.event_id,u.user_id,CASE WHEN u.erased_at IS NULL THEN u.username END AS username,
                  e.occurred_at AS redeemed_at
           FROM account_events e JOIN users u ON u.user_id=e.subject
           WHERE e.action='account_joined' AND e.details->>'invite_id'=$1::uuid::text
             AND e.occurred_at>=statement_timestamp()-interval '180 days'
         ) SELECT (SELECT (count(*)+49)/50 FROM visible),
           (SELECT COALESCE(jsonb_agg(to_jsonb(p) ORDER BY p.event_id DESC),'[]') FROM (
           SELECT * FROM visible WHERE $2::bigint IS NULL OR event_id<$2
           ORDER BY event_id DESC LIMIT 51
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
    Ok(Json(InviteRedemptions {
        items,
        next_after,
        total_pages,
    }))
}

// Existing DELETE clients may only remove history. Revoking a live credential
// always needs explicit intent, and shares the transaction with the removal.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Removal {
    #[serde(default)]
    revoke: bool,
}

async fn remove_code(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<Removal>, QueryRejection>,
) -> Result<StatusCode, Problem> {
    remove(&api, &headers, None, Some(id(path)?), query).await
}

async fn remove_batch(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<Removal>, QueryRejection>,
) -> Result<StatusCode, Problem> {
    remove(&api, &headers, Some(id(path)?), None, query).await
}

async fn remove(
    api: &Api,
    headers: &HeaderMap,
    batch: Option<Uuid>,
    code: Option<Uuid>,
    query: Result<Query<Removal>, QueryRejection>,
) -> Result<StatusCode, Problem> {
    let Query(options) = query.map_err(|_| Problem::Invalid)?;
    let (mut conn, principal) = admin(api, headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(api, &mut tx, headers, &principal).await?;
    let codes = code.map(|id| vec![id]);
    let revoked = if options.revoke {
        revoke_selection(&mut tx, batch, codes.as_deref()).await?
    } else {
        0
    };
    let count = remove_records(&mut tx, batch, codes).await?;
    if count == 0 {
        return Err(Problem::Missing);
    }
    audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "invite_history_removed",
        json!({"batch_id":batch,"invite_id":code,"count":count,"revoked":revoked}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

// Follow the batch-before-code lock order of remove_invitation_records. Cancelling
// the whole batch also prevents a partially generated batch from being resumed.
async fn revoke_selection(
    conn: &mut sqlx::PgConnection,
    batch: Option<Uuid>,
    codes: Option<&[Uuid]>,
) -> Result<u64, Problem> {
    if let Some(id) = batch {
        sqlx::query(
            "UPDATE invite_batches SET cancelled_at=coalesce(cancelled_at,clock_timestamp())
             WHERE batch_id=$1 AND kind='invite'",
        )
        .bind(id)
        .execute(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    } else {
        sqlx::query(
            "SELECT batch_id FROM invite_batches WHERE batch_id IN
              (SELECT batch_id FROM invitations WHERE invite_id=ANY($1))
             ORDER BY batch_id FOR NO KEY UPDATE",
        )
        .bind(codes)
        .execute(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    }
    Ok(sqlx::query(
        "UPDATE invitations SET revoked_at=clock_timestamp()
         WHERE (batch_id=$1 OR invite_id=ANY($2)) AND revoked_at IS NULL AND uses<max_uses
           AND (legacy_until IS NULL OR legacy_until>clock_timestamp())",
    )
    .bind(batch)
    .bind(codes)
    .execute(conn)
    .await
    .map_err(pg::Error::from)?
    .rows_affected())
}

async fn remove_records(
    conn: &mut sqlx::PgConnection,
    batch: Option<Uuid>,
    codes: Option<Vec<Uuid>>,
) -> Result<i64, Problem> {
    let count: i64 = sqlx::query_scalar("SELECT remove_invitation_records($1,$2)")
        .bind(batch)
        .bind(codes)
        .fetch_one(conn)
        .await
        .map_err(pg::Error::from)?;
    if count < 0 {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "INVITE_STILL_ACTIVE",
            "还有可用码或未完成的生成任务，请先撤销。",
        ));
    }
    Ok(count)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cleanup {
    status: String,
    q: Option<String>,
    snapshot: Option<String>,
}

async fn cleanup(State(api): State<Api>, request: Request) -> Result<Json<Preview>, Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<Cleanup>(request).await?;
    if !matches!(
        input.status.as_str(),
        "used" | "revoked" | "inactive" | "active"
    ) || input
        .q
        .as_ref()
        .is_some_and(|q| !length(q, 128) || q.trim().is_empty())
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let mut ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT i.invite_id FROM invite_state i JOIN invite_batches b USING(batch_id)
         LEFT JOIN access_groups g ON g.group_id=b.group_id
         LEFT JOIN libraries l ON l.library_id=b.library_id
         WHERE (b.cancelled_at IS NOT NULL OR b.generated=b.quantity)
           AND (($1='inactive' AND i.status<>'active') OR i.status=$1)
           AND ($2::text IS NULL OR strpos(lower(concat_ws(' ',b.note,g.name,l.name)),lower($2))>0)
         ORDER BY i.created_at,i.invite_id LIMIT $3",
    )
    .bind(&input.status)
    .bind(input.q)
    .bind((LIMIT + 1) as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let preview = Preview::check(
        if input.status == "active" {
            "active_invites"
        } else {
            "invites"
        },
        principal.user_id,
        &mut ids,
        input.snapshot.as_deref(),
    )?;
    if input.snapshot.is_some() {
        // A redemption between the preview query and the row locks invalidates
        // this selection. Roll back the entire operation, including revocations.
        if input.status == "active"
            && revoke_selection(&mut tx, None, Some(&ids)).await? != ids.len() as u64
        {
            return Err(Problem::Conflict);
        }
        let count = remove_records(&mut tx, None, Some(ids)).await?;
        if count != preview.count as i64 {
            return Err(Problem::Conflict);
        }
        audit(
            &mut tx,
            None,
            Some(principal.user_id),
            "invite_history_removed",
            json!({"count":count,"status":input.status}),
        )
        .await?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(preview))
}
