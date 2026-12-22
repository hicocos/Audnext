use super::{Api, Problem, admin, id, lock_admin_write, typed_input};
use crate::pg::{
    self,
    accounts::groups::{self, Limits, Rights},
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, Request, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::{get, put},
};
use serde::Deserialize;
use serde_json::Value;
use sqlx::Connection;
use std::collections::HashSet;
use uuid::Uuid;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/admin/groups", get(list).post(create))
        .route(
            "/api/v1/admin/groups/{group_id}",
            put(update).delete(remove),
        )
        .route("/api/v1/admin/groups/{group_id}/members", put(members))
        .route("/api/v1/admin/groups/{group_id}/limits", put(change_limits))
}

async fn change_limits(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Limits>, Problem> {
    let group = id(path)?;
    let headers = request.headers().clone();
    let input = typed_input::<Limits>(request).await?;
    if !input.valid() {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let saved = groups::change_limits(&mut tx, principal.user_id, group, &input).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(saved))
}

async fn list(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Vec<Value>>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Json(groups::list(&mut conn, None).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    revision: Option<i64>,
    name: String,
    #[serde(default)]
    description: String,
    grants: Vec<Rights>,
    limits: Option<Limits>,
}

async fn create(
    State(api): State<Api>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), Problem> {
    Ok((StatusCode::CREATED, save(api, None, request).await?))
}

async fn update(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    save(api, Some(id(path)?), request).await
}

async fn save(api: Api, target: Option<Uuid>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let edit = typed_input::<Edit>(request).await?;
    let name = edit.name.trim();
    let description = edit.description.trim();
    let mut libraries = HashSet::new();
    if target.is_some() != edit.revision.is_some()
        || edit.revision.is_some_and(|r| r < 1)
        || name.is_empty()
        || name.chars().count() > 64
        || name.chars().any(char::is_control)
        || description.chars().count() > 256
        || description.contains('\0')
        || edit
            .limits
            .as_ref()
            .is_some_and(|v| !v.valid() || (target.is_none() && v.revision != 1))
        || edit.grants.len() > 256
        || edit
            .grants
            .iter()
            .any(|g| !g.valid() || !libraries.insert(g.library_id))
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let group = groups::save(
        &mut tx,
        principal.user_id,
        target.zip(edit.revision),
        name,
        description,
        &edit.grants,
        edit.limits,
    )
    .await
    .map_err(|e| match e {
        pg::Error::Conflict => Problem::Domain(
            StatusCode::CONFLICT,
            "GROUP_NAME_TAKEN",
            "用户组名称已被使用",
        ),
        e => e.into(),
    })?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(group))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    revision: i64,
}

async fn remove(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<Expected>, QueryRejection>,
) -> Result<StatusCode, Problem> {
    let target = id(path)?;
    let Query(expected) = query.map_err(|_| Problem::Invalid)?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    groups::retire(&mut tx, principal.user_id, target, expected.revision).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Members {
    revision: i64,
    #[serde(default)]
    add: Vec<Uuid>,
    #[serde(default)]
    remove: Vec<Uuid>,
}

async fn members(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let group = id(path)?;
    let headers = request.headers().clone();
    let input = typed_input::<Members>(request).await?;
    let mut users = HashSet::new();
    if input.revision < 1
        || (input.add.is_empty() && input.remove.is_empty())
        || input
            .add
            .iter()
            .chain(&input.remove)
            .any(|u| !users.insert(*u))
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let cap: i32 = sqlx::query_scalar("SELECT admin_batch FROM account_limits($1)")
        .bind(principal.user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    if users.len() > cap as usize {
        return Err(Problem::Quota("admin_batch", cap.into(), 1));
    }
    let result = groups::membership(
        &mut tx,
        principal.user_id,
        group,
        input.revision,
        &input.add,
        &input.remove,
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(result))
}
