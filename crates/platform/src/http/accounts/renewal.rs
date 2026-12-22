//! Authenticated redemption and a separately password-verified endpoint
//! for readers whose expired membership cannot issue a session.
use super::{Api, Problem, membership::password_account, typed_input};
use crate::{
    http::{RequestId, geetest},
    pg::{
        self,
        accounts::{
            auth_budget,
            renewal::{self, Channel, Failure},
        },
    },
};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::StatusCode,
    routing::post,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Connection;
use uuid::Uuid;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/me/renewal-code/preview", post(preview))
        .route("/api/v1/me/renewal-code/confirm", post(confirm))
        .route("/api/v1/auth/renewal-code/preview", post(public_preview))
        .route("/api/v1/auth/renewal-code/confirm", post(public_confirm))
}

impl From<Failure> for Problem {
    fn from(e: Failure) -> Self {
        let (status, code) = match e {
            Failure::Store(error) => return error.into(),
            Failure::Invalid => (StatusCode::UNPROCESSABLE_ENTITY, "RENEWAL_CODE_FORMAT"),
            Failure::Unavailable => (StatusCode::UNPROCESSABLE_ENTITY, "RENEWAL_CODE_INVALID"),
            Failure::Limit => (StatusCode::CONFLICT, "RENEWAL_USER_LIMIT"),
            Failure::Stale => (StatusCode::CONFLICT, "RENEWAL_PREVIEW_CHANGED"),
            Failure::Permanent => (StatusCode::CONFLICT, "MEMBERSHIP_PERMANENT"),
        };
        Problem::Domain(status, code, e.message())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    code: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    preview_id: Uuid,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicPreview {
    username: String,
    password: String,
    geetest: Option<geetest::Proof>,
    code: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicConfirm {
    username: String,
    password: String,
    geetest: Option<geetest::Proof>,
    preview_id: Uuid,
}

enum Action {
    Preview(String),
    Confirm(Uuid),
}

enum Access {
    Session,
    Password,
}
enum Step {
    Preview,
    Confirm,
}

async fn preview(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    handle(api, request, Access::Session, Step::Preview).await
}
async fn confirm(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    handle(api, request, Access::Session, Step::Confirm).await
}
async fn public_preview(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    handle(api, request, Access::Password, Step::Preview).await
}
async fn public_confirm(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    handle(api, request, Access::Password, Step::Confirm).await
}

async fn handle(
    api: Api,
    request: Request,
    access: Access,
    step: Step,
) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let request_id = request.extensions().get::<RequestId>().map(|id| id.0);
    let (mut conn, user, session, hash, action) = match access {
        Access::Password => {
            api.check_origin(&headers)?;
            let (name, password, proof, action) = match step {
                Step::Confirm => {
                    let v = typed_input::<PublicConfirm>(request).await?;
                    (
                        v.username,
                        v.password,
                        v.geetest,
                        Action::Confirm(v.preview_id),
                    )
                }
                Step::Preview => {
                    let v = typed_input::<PublicPreview>(request).await?;
                    (v.username, v.password, v.geetest, Action::Preview(v.code))
                }
            };
            let account = password_account(&api, &name, password, proof).await?;
            if account.is_operator {
                return Err(Problem::Forbidden);
            }
            (
                api.runtime.pg().acquire().await?,
                account.user_id,
                None,
                Some(account.password_hash),
                action,
            )
        }
        Access::Session => {
            let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
            if principal.is_operator {
                return Err(Problem::Forbidden);
            }
            let user = principal.user_id;
            let action = match step {
                Step::Confirm => Action::Confirm(typed_input::<Confirm>(request).await?.preview_id),
                Step::Preview => {
                    let input = typed_input::<Preview>(request).await?;
                    auth_budget(&mut conn, "invite", &format!("renewal:{user}")).await?;
                    Action::Preview(input.code)
                }
            };
            (conn, user, Some(principal), None, action)
        }
    };
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    pg::telegram::policy(&mut tx, true).await?;
    if let Some(session) = session {
        api.lock_write(&mut tx, &headers, &session).await?;
    }
    let payload = match action {
        Action::Preview(code) => {
            json!(renewal::preview(&mut tx, user, hash.as_deref(), Channel::Website, &code).await?)
        }
        Action::Confirm(id) => json!(
            renewal::confirm(
                &mut tx,
                user,
                hash.as_deref(),
                Channel::Website,
                id,
                request_id
            )
            .await?
        ),
    };
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(payload))
}
