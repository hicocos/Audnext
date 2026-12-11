mod catalog;
mod manifest;

use std::cmp::Ordering;

use axum::{
    Json, Router,
    extract::{Extension, Path, Request, State, rejection::PathRejection},
    http::{HeaderMap, StatusCode, header},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Connection, PgConnection, Postgres, Transaction, types::Json as SqlJson};
use uuid::Uuid;

use super::{
    Problem, RequestId,
    accounts::{admin, lock_admin_write},
    auth::{Api, single_header, uuid},
    books::typed_input,
};
use crate::{
    pg::{
        self, accounts,
        identity::{Principal, digest},
    },
    scan::cover::path_hash,
};
use manifest::{Manifest, plugin_id};

const MAX_PACKAGES: i64 = 64;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/admin/plugin-packages", get(list).post(install))
        // Share the segment so a package whose ID is `inspect` can still be managed.
        .route(
            "/api/v1/admin/plugin-packages/{id}",
            post(inspect).put(set_enabled).delete(uninstall),
        )
        .route("/extensions/{id}/{endpoint}", get(catalog::export))
}

#[derive(sqlx::FromRow, Serialize)]
struct Package {
    #[sqlx(json)]
    #[serde(flatten)]
    manifest: Manifest,
    digest: String,
}

#[derive(sqlx::FromRow, Serialize)]
struct Installed {
    #[sqlx(flatten)]
    #[serde(flatten)]
    package: Package,
    revision: Uuid,
    enabled: bool,
    installed_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct PackageList {
    items: Vec<Installed>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inspect {
    package: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Install {
    package: String,
    digest: String,
    #[serde(deserialize_with = "Option::deserialize")]
    expected_revision: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetEnabled {
    enabled: bool,
    expected_revision: String,
}

#[derive(Serialize)]
struct Inspection {
    package: Package,
    installed: Option<Installed>,
    action: Action,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Install,
    Update,
    Unchanged,
    VersionConflict,
}

impl Package {
    fn parse(raw: &str) -> Result<Self, Problem> {
        Ok(Self {
            manifest: Manifest::parse(raw)?,
            digest: path_hash(&digest(raw)),
        })
    }

    fn action(&self, installed: Option<&Installed>) -> Action {
        let Some(current) = installed else {
            return Action::Install;
        };
        if self.digest == current.package.digest {
            Action::Unchanged
        } else if self
            .manifest
            .version
            .cmp_precedence(&current.package.manifest.version)
            == Ordering::Greater
        {
            Action::Update
        } else {
            Action::VersionConflict
        }
    }
}

async fn list(State(api): State<Api>, headers: HeaderMap) -> Result<Json<PackageList>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let items = sqlx::query_as("SELECT * FROM plugin_packages ORDER BY id COLLATE \"C\" LIMIT $1")
        .bind(MAX_PACKAGES)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    Ok(Json(PackageList { items }))
}

async fn inspect(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Inspection>, Problem> {
    if path.map_err(|_| Problem::Missing)?.0 != "inspect" {
        return Err(Problem::Missing);
    }
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let Inspect { package } = command(request).await?;
    let package = Package::parse(&package)?;
    let installed = installed(&mut conn, &package.manifest.id).await?;
    let action = package.action(installed.as_ref());
    Ok(Json(Inspection {
        package,
        installed,
        action,
    }))
}

async fn install(
    State(api): State<Api>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    request: Request,
) -> Result<Json<Installed>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let input: Install = command(request).await?;
    let package = Package::parse(&input.package)?;
    let expected = input.expected_revision.as_deref().map(uuid).transpose()?;
    if input.digest != package.digest {
        return Err(conflict(
            "PLUGIN_DIGEST_MISMATCH",
            "插件包内容已变化，请重新检查。",
        ));
    }

    let mut tx = begin_write(&api, &mut conn, &headers, &principal).await?;
    let current = installed(&mut tx, &package.manifest.id).await?;
    if current.as_ref().map(|row| row.revision) != expected {
        return Err(revision_conflict());
    }
    let action = match package.action(current.as_ref()) {
        Action::Install => {
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM plugin_packages")
                .fetch_one(&mut *tx)
                .await
                .map_err(pg::Error::from)?;
            if count >= MAX_PACKAGES {
                return Err(conflict(
                    "PLUGIN_PACKAGE_LIMIT",
                    "已达到 64 个插件包的上限。",
                ));
            }
            "plugin_package_installed"
        }
        Action::Update => "plugin_package_updated",
        Action::Unchanged => return Err(conflict("PLUGIN_ALREADY_INSTALLED", "此插件包已安装。")),
        Action::VersionConflict => {
            return Err(conflict(
                "PLUGIN_VERSION_CONFLICT",
                "更新须使用更高的语义版本。",
            ));
        }
    };
    let saved: Installed = sqlx::query_as(
        "INSERT INTO plugin_packages(id,manifest,digest,revision) VALUES($1,$2,$3,$4)
         ON CONFLICT(id) DO UPDATE SET manifest=excluded.manifest,digest=excluded.digest,
             revision=excluded.revision,enabled=false,updated_at=statement_timestamp()
         RETURNING *",
    )
    .bind(&package.manifest.id)
    .bind(SqlJson(&package.manifest))
    .bind(&package.digest)
    .bind(Uuid::new_v4())
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    audit(&mut tx, &principal, action, &saved, request_id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(saved))
}

async fn set_enabled(
    State(api): State<Api>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Installed>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let id = admin_id(path)?;
    let input: SetEnabled = command(request).await?;
    let expected = uuid(&input.expected_revision)?;
    let mut tx = begin_write(&api, &mut conn, &headers, &principal).await?;
    let current = require_revision(&mut tx, &id, expected).await?;
    if current.enabled == input.enabled {
        tx.commit().await.map_err(pg::Error::from)?;
        return Ok(Json(current));
    }
    let saved: Installed = sqlx::query_as(
        "UPDATE plugin_packages SET enabled=$2,revision=$3,updated_at=statement_timestamp()
         WHERE id=$1 RETURNING *",
    )
    .bind(id)
    .bind(input.enabled)
    .bind(Uuid::new_v4())
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let action = if input.enabled {
        "plugin_package_enabled"
    } else {
        "plugin_package_disabled"
    };
    audit(&mut tx, &principal, action, &saved, request_id).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(saved))
}

async fn uninstall(
    State(api): State<Api>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<StatusCode, Problem> {
    api.check_origin(&headers)?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let id = admin_id(path)?;
    let expected = single_header(&headers, header::IF_MATCH)?
        .and_then(|value| value.strip_prefix('"')?.strip_suffix('"'))
        .ok_or(Problem::Invalid)
        .and_then(uuid)?;
    let mut tx = begin_write(&api, &mut conn, &headers, &principal).await?;
    let current = require_revision(&mut tx, &id, expected).await?;
    sqlx::query("DELETE FROM plugin_packages WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    audit(
        &mut tx,
        &principal,
        "plugin_package_uninstalled",
        &current,
        request_id,
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn command<T: serde::de::DeserializeOwned>(request: Request) -> Result<T, Problem> {
    let (input, body) = typed_input(request).await?;
    if !body.is_object() {
        return Err(Problem::InvalidFields);
    }
    Ok(input)
}

fn admin_id(path: Result<Path<String>, PathRejection>) -> Result<String, Problem> {
    let Path(id) = path.map_err(|_| Problem::Missing)?;
    if plugin_id(&id) {
        Ok(id)
    } else {
        Err(Problem::Missing)
    }
}

async fn installed(conn: &mut PgConnection, id: &str) -> Result<Option<Installed>, Problem> {
    Ok(sqlx::query_as("SELECT * FROM plugin_packages WHERE id=$1")
        .bind(id)
        .fetch_optional(conn)
        .await
        .map_err(pg::Error::from)?)
}

async fn require_revision(
    conn: &mut PgConnection,
    id: &str,
    expected: Uuid,
) -> Result<Installed, Problem> {
    let row = installed(conn, id).await?.ok_or(Problem::Missing)?;
    if row.revision != expected {
        return Err(revision_conflict());
    }
    Ok(row)
}

async fn begin_write<'a>(
    api: &Api,
    conn: &'a mut PgConnection,
    headers: &HeaderMap,
    principal: &Principal,
) -> Result<Transaction<'a, Postgres>, Problem> {
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(api, &mut tx, headers, principal).await?;
    // Keep revision checks, writes and the installation limit consistent across API processes.
    sqlx::query("SELECT pg_advisory_xact_lock(6064872032)")
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    Ok(tx)
}

async fn audit(
    conn: &mut PgConnection,
    principal: &Principal,
    action: &str,
    row: &Installed,
    request_id: Uuid,
) -> Result<(), Problem> {
    Ok(accounts::audit(
        conn,
        None,
        Some(principal.user_id),
        action,
        json!({
            "plugin_id": row.package.manifest.id,
            "version": row.package.manifest.version,
            "digest": row.package.digest,
            "enabled": row.enabled,
            "request_id": request_id,
        }),
    )
    .await?)
}

fn revision_conflict() -> Problem {
    conflict(
        "PLUGIN_REVISION_MISMATCH",
        "插件安装状态已变化，请刷新后重试。",
    )
}

fn conflict(code: &'static str, message: &'static str) -> Problem {
    Problem::Domain(StatusCode::CONFLICT, code, message)
}
