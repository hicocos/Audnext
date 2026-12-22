use axum::{
    Json, Router,
    extract::{Path, Request, State, rejection::PathRejection},
    http::{HeaderMap, HeaderName, StatusCode},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::Value;
use sqlx::Connection;
use uuid::Uuid;

use super::{Api, Problem, admin, id, length, typed_input, uuid};
use crate::{
    http::{RequestId, auth::single_header},
    pg::{
        self,
        accounts::membership::{
            self as store, ApplyError, Change, Operation, Policy, Receipt, UpdatePolicy, rewards,
        },
        identity::Account,
    },
};

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/auth/membership-points", post(public_wallet))
        .route("/api/v1/auth/renew-membership", post(public_renew))
        .route("/api/v1/me/membership-points", get(my_wallet))
        .route("/api/v1/me/membership-points/claim", post(claim_reward))
        .route("/api/v1/me/renew-membership", post(my_renew))
        .route("/api/v1/admin/membership-points/overview", get(overview))
        .route(
            "/api/v1/admin/membership-points/policy",
            get(admin_policy).put(update_policy),
        )
        .route(
            "/api/v1/admin/users/{user_id}/points",
            get(admin_wallet).post(adjust),
        )
        .route(
            "/api/v1/admin/users/{user_id}/extend-membership",
            post(extend),
        )
}

impl From<ApplyError> for Problem {
    fn from(error: ApplyError) -> Self {
        let (code, message) = match error {
            ApplyError::Store(error) => return error.into(),
            ApplyError::Disabled => ("POINTS_DISABLED", "当前未开放积分操作"),
            ApplyError::Insufficient => ("INSUFFICIENT_POINTS", "积分余额不足"),
            ApplyError::PriceChanged => ("POINTS_PRICE_CHANGED", "当前积分价格超出已确认的金额"),
            ApplyError::DayChanged => ("REWARD_DAY_CHANGED", "已跨日，请刷新今日任务"),
            ApplyError::TaskUnavailable => ("REWARD_UNAVAILABLE", "该任务已暂停"),
            ApplyError::GoalNotMet => ("LISTENING_GOAL_NOT_MET", "今日已同步的听书时长还未达标"),
            ApplyError::BalanceLimit => ("POINTS_BALANCE_LIMIT", "超过积分余额上限"),
        };
        Self::Domain(StatusCode::CONFLICT, code, message)
    }
}

fn request_id(request: &Request) -> Option<Uuid> {
    request.extensions().get::<RequestId>().map(|r| r.0)
}

fn key(headers: &HeaderMap) -> Result<Uuid, Problem> {
    let value = single_header(headers, HeaderName::from_static("idempotency-key"))
        .ok()
        .flatten()
        .ok_or(Problem::Invalid)?;
    uuid(value)
}

fn renewal(days: i32, max_points: i64) -> Result<Change, Problem> {
    if !(1..=3650).contains(&days) || !(1..=store::MAX_POINTS).contains(&max_points) {
        return Err(Problem::InvalidFields);
    }
    Ok(Change::Renew { days, max_points })
}

pub(super) async fn password_account(
    api: &Api,
    username: &str,
    password: String,
    geetest: Option<crate::http::geetest::Proof>,
) -> Result<Account, Problem> {
    if !length(username, 128) || !length(&password, 1024) {
        return Err(Problem::InvalidFields);
    }
    // Both endpoints share the recovery budget for guesses against the same password.
    let account = api
        .guarded_password("recover", username, password, geetest)
        .await?;
    let mut conn = api.runtime.pg().acquire().await?;
    let (allowed,missing):(bool,bool) = sqlx::query_as("SELECT telegram_access_allowed($1),
        EXISTS (SELECT FROM telegram_registrations WHERE user_id=$1 AND community_frozen_at IS NOT NULL)")
        .bind(account.user_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    if !account.is_operator && !allowed {
        return Err(if missing {
            pg::Error::TelegramCommunity
        } else {
            pg::Error::TelegramRequired
        }
        .into());
    }
    Ok(account)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordProof {
    geetest: Option<crate::http::geetest::Proof>,
    username: String,
    password: String,
}

async fn public_wallet(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    api.check_origin(request.headers())?;
    let input = typed_input::<PasswordProof>(request).await?;
    let account = password_account(&api, &input.username, input.password, input.geetest).await?;
    let mut conn = api.runtime.pg().acquire().await?;
    Ok(Json(
        store::wallet(&mut conn, account.user_id, Some(&account.password_hash)).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordRenewal {
    geetest: Option<crate::http::geetest::Proof>,
    username: String,
    password: String,
    days: i32,
    max_points: i64,
}

async fn public_renew(State(api): State<Api>, request: Request) -> Result<Json<Receipt>, Problem> {
    api.check_origin(request.headers())?;
    let key = key(request.headers())?;
    let request_id = request_id(&request);
    let input = typed_input::<PasswordRenewal>(request).await?;
    let change = renewal(input.days, input.max_points)?;
    let account = password_account(&api, &input.username, input.password, input.geetest).await?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    let receipt = store::apply(
        &mut tx,
        Operation {
            user: account.user_id,
            actor: account.user_id,
            key,
            request_id,
            change,
        },
        Some(&account.password_hash),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(receipt))
}

async fn my_wallet(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Ok(Json(if principal.is_operator {
        store::wallet(&mut conn, principal.user_id, None).await?
    } else {
        rewards::reader_wallet(&mut conn, principal.user_id).await?
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RewardClaim {
    day: chrono::NaiveDate,
    task: rewards::Task,
    geetest: Option<crate::http::geetest::Proof>,
}

async fn claim_reward(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let request_id = request_id(&request);
    let input = typed_input::<RewardClaim>(request).await?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    if principal.is_operator {
        return Err(Problem::Forbidden);
    }
    if matches!(input.task, rewards::Task::Checkin) {
        conn = api.verify_checkin(conn, input.geetest).await?;
    }
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    rewards::claim(
        &mut tx,
        principal.user_id,
        input.day,
        input.task,
        request_id,
    )
    .await?;
    let wallet = rewards::reader_wallet(&mut tx, principal.user_id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(wallet))
}

async fn overview(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Json(rewards::overview(&mut conn).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Renewal {
    days: i32,
    max_points: i64,
}

async fn my_renew(State(api): State<Api>, request: Request) -> Result<Json<Receipt>, Problem> {
    let headers = request.headers().clone();
    let key = key(&headers)?;
    let request_id = request_id(&request);
    let input = typed_input::<Renewal>(request).await?;
    let change = renewal(input.days, input.max_points)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let receipt = store::apply(
        &mut tx,
        Operation {
            user: principal.user_id,
            actor: principal.user_id,
            key,
            request_id,
            change,
        },
        None,
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(receipt))
}

async fn admin_policy(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Policy>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Json(store::policy(&mut conn).await?))
}

async fn update_policy(State(api): State<Api>, request: Request) -> Result<Json<Policy>, Problem> {
    let headers = request.headers().clone();
    let request_id = request_id(&request);
    let input = typed_input::<UpdatePolicy>(request).await?;
    if input.points_per_day <= 0 || input.rewards.is_some_and(|r| !r.valid()) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    super::lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let result = store::set_policy(&mut tx, input, principal.user_id, request_id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(result))
}

async fn admin_wallet(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let user = id(path)?;
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Json(store::wallet(&mut conn, user, None).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Adjustment {
    delta: i64,
    reason: String,
}

async fn adjust(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Receipt>, Problem> {
    let user = id(path)?;
    let headers = request.headers().clone();
    let request_id = request_id(&request);
    let input = typed_input::<Adjustment>(request).await?;
    let reason = input.reason.trim();
    if input.delta == 0
        || !(-store::MAX_POINTS..=store::MAX_POINTS).contains(&input.delta)
        || !length(reason, 200)
        || reason.contains(['\n', '\r'])
    {
        return Err(Problem::InvalidFields);
    }
    let change = Change::Adjust {
        delta: input.delta,
        reason: reason.into(),
    };
    admin_apply(&api, &headers, user, request_id, change).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extension {
    days: i32,
}

async fn extend(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Receipt>, Problem> {
    let user = id(path)?;
    let headers = request.headers().clone();
    let request_id = request_id(&request);
    let input = typed_input::<Extension>(request).await?;
    if !(1..=3650).contains(&input.days) {
        return Err(Problem::InvalidFields);
    }
    admin_apply(
        &api,
        &headers,
        user,
        request_id,
        Change::Extend { days: input.days },
    )
    .await
}

async fn admin_apply(
    api: &Api,
    headers: &HeaderMap,
    user: Uuid,
    request_id: Option<Uuid>,
    change: Change,
) -> Result<Json<Receipt>, Problem> {
    let key = key(headers)?;
    let (mut conn, principal) = admin(api, headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    super::lock_admin_write(api, &mut tx, headers, &principal).await?;
    let receipt = store::apply(
        &mut tx,
        Operation {
            user,
            actor: principal.user_id,
            key,
            request_id,
            change,
        },
        None,
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(receipt))
}
