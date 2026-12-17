mod bundle;
mod catalog;
mod manifest;
pub(super) mod remote;

use std::cmp::Ordering;

use axum::{
    Json, Router,
    extract::{Extension, Path, Request, State, rejection::PathRejection},
    http::{HeaderMap, StatusCode, header},
    routing::{get, post, put},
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
    input::with_body,
    media_access::{Expansion, Policy, Settings},
};
use crate::{
    pg::{
        self, accounts,
        identity::{Principal, digest},
    },
    scan::cover::path_hash,
};
use bundle::Bundle;
use manifest::{Manifest, plugin_id};

const MAX_PACKAGES: i64 = 64;

// Displayed during review. Reject directional overrides that can disguise
// the order of characters in names, filenames and link destinations.
pub(super) fn unsafe_character(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/admin/plugin-packages", get(list).post(install))
        .route(
            "/api/v1/admin/plugin-packages/inspect/link",
            post(remote::inspect),
        )
        // Share the segment so a package whose ID is `inspect` can still be managed.
        .route(
            "/api/v1/admin/plugin-packages/{id}",
            post(inspect).put(set_enabled).delete(uninstall),
        )
        .route(
            "/api/v1/admin/plugin-packages/{id}/settings",
            put(configure),
        )
        .route(
            "/api/v1/admin/plugin-packages/{id}/readiness",
            get(readiness),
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
    #[sqlx(json)]
    #[serde(skip_serializing_if = "default_settings")]
    settings: Settings,
    installed_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

fn default_settings(value: &Settings) -> bool {
    value == &Settings::default()
}

#[derive(Serialize)]
struct PackageList {
    items: Vec<Installed>,
    app_listener: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Configure {
    expected_revision: String,
    settings: Settings,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inspect {
    package: Option<String>,
    archive: Option<String>,
    sha256: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Install {
    package: String,
    digest: String,
    #[serde(deserialize_with = "Option::deserialize")]
    expected_revision: Option<String>,
    #[serde(default)]
    confirm_access_risk: bool,
    #[serde(default)]
    confirm_expansion: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetEnabled {
    enabled: bool,
    expected_revision: String,
    #[serde(default)]
    confirm_access_risk: bool,
}

#[derive(Serialize)]
struct Inspection {
    #[serde(flatten)]
    bundle: Bundle,
    installed: Option<Installed>,
    action: Action,
    #[serde(flatten)]
    review: UpdateReview,
}

#[derive(Default, Serialize)]
struct UpdateReview {
    needs_confirmation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    expansion: Option<Expansion>,
}

#[derive(Default)]
struct Confirmations {
    access_risk: bool,
    expansion: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Install,
    Update,
    Unchanged,
    VersionConflict,
    PermissionConflict,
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
        if self.manifest.media.is_some() != current.package.manifest.media.is_some() {
            Action::PermissionConflict
        } else if self.digest == current.package.digest {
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

fn app_listener() -> bool {
    std::env::var_os("AB_APP_SOCKET_DIR").is_some_and(|dir| !dir.is_empty())
}

async fn list(State(api): State<Api>, headers: HeaderMap) -> Result<Json<PackageList>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let items = sqlx::query_as("SELECT * FROM plugin_packages ORDER BY id COLLATE \"C\" LIMIT $1")
        .bind(MAX_PACKAGES)
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    Ok(Json(PackageList {
        items,
        app_listener: app_listener(),
    }))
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
    drop(admin(&api, &headers, false).await?);
    let Inspect {
        package,
        archive,
        sha256,
    } = command(request).await?;
    let bundle = match (package, archive) {
        (Some(raw), None) => Bundle::read(raw.into_bytes(), sha256.as_deref())?,
        (None, Some(encoded)) => Bundle::uploaded(&encoded, sha256.as_deref())?,
        _ => return Err(Problem::InvalidFields),
    };
    preview(&api, &headers, bundle).await
}

// Recheck the operator without holding a database connection during the upload,
// outbound request, or parsing step.
async fn preview(
    api: &Api,
    headers: &HeaderMap,
    bundle: Bundle,
) -> Result<Json<Inspection>, Problem> {
    let (mut conn, _) = admin(api, headers, false).await?;
    let installed = installed(&mut conn, &bundle.package.manifest.id).await?;
    let action = bundle.package.action(installed.as_ref());
    let review = if matches!(action, Action::Update) {
        update_review(&mut conn, &bundle.package, installed.as_ref()).await?
    } else {
        UpdateReview::default()
    };
    Ok(Json(Inspection {
        bundle,
        installed,
        action,
        review,
    }))
}

async fn update_review(
    conn: &mut PgConnection,
    package: &Package,
    current: Option<&Installed>,
) -> Result<UpdateReview, Problem> {
    if let Some(current) = current
        && current.enabled
        && let (Some(old), Some(new)) = (&current.package.manifest.media, &package.manifest.media)
    {
        // Compare the declared channels, even if an operator has temporarily
        // paused downloads. A later resume will use the new declaration.
        return Ok(UpdateReview {
            needs_confirmation: !new.allows_web()
                && new.narrows_playback(old)
                && (!app_listener() || !new.recent_playback(conn).await?),
            expansion: new.expansion(old),
        });
    }
    Ok(UpdateReview::default())
}

const RISK_CONFIRMATION: Problem = Problem::Domain(
    StatusCode::CONFLICT,
    "PLUGIN_PLAYBACK_UNVERIFIED",
    "本节点尚未配置 App 入口，或近 24 小时内缺少符合规则的收听记录。请重新检查并确认播放风险。",
);

async fn readiness(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let id = admin_id(path)?;
    let row = installed(&mut conn, &id).await?.ok_or(Problem::Missing)?;
    let policy = row
        .package
        .manifest
        .media
        .as_ref()
        .ok_or(Problem::InvalidFields)?;
    let listener = app_listener();
    let mut result = policy
        .effective(&row.settings)
        .impact(&mut conn, listener)
        .await?;
    let other: Option<String> = sqlx::query_scalar(
        "SELECT id FROM plugin_packages WHERE enabled AND manifest->'schema_version'='2'::jsonb AND id<>$1",
    ).bind(id).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
    result["revision"] = json!(row.revision);
    result["app_listener"] = json!(listener);
    result["conflict"] = json!(other);
    Ok(Json(result))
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

    let tx = begin_write(&api, &mut conn, &headers, &principal).await?;
    let saved = save_package(
        tx,
        package,
        expected,
        Some(principal.user_id),
        request_id,
        Confirmations {
            access_risk: input.confirm_access_risk,
            expansion: input.confirm_expansion,
        },
    )
    .await?;
    Ok(Json(saved))
}

// The local maintenance command may only provision a new, disabled package.
// It shares the parser, digest, transaction lock and audit with Web installs.
pub async fn install_package(expected_digest: &str) -> anyhow::Result<()> {
    use std::io::Read;
    let mut data = Vec::new();
    std::io::stdin()
        .take(bundle::MAX_ARCHIVE_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    let package = Bundle::read(data, Some(expected_digest))
        .map_err(|e| anyhow::anyhow!("{}", e.code()))?
        .package;
    let mut conn = pg::migration_connection().await?;
    let mut tx = conn.begin().await?;
    lock_registry(&mut tx)
        .await
        .map_err(|e| anyhow::anyhow!("{}", e.code()))?;
    let saved = save_package(
        tx,
        package,
        None,
        None,
        Uuid::new_v4(),
        Confirmations::default(),
    )
    .await
    .map_err(|e| anyhow::anyhow!("{}", e.code()))?;
    println!(
        "{} {} enabled={}",
        saved.package.manifest.id, saved.package.digest, saved.enabled
    );
    Ok(())
}

async fn save_package(
    mut tx: Transaction<'_, Postgres>,
    package: Package,
    expected: Option<Uuid>,
    actor: Option<Uuid>,
    request_id: Uuid,
    confirmed: Confirmations,
) -> Result<Installed, Problem> {
    let current = installed(&mut tx, &package.manifest.id).await?;
    if current.as_ref().map(|row| row.revision) != expected {
        return Err(revision_conflict());
    }
    let mut accepted = Confirmations::default();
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
        Action::Update => {
            let review = update_review(&mut tx, &package, current.as_ref()).await?;
            if review.needs_confirmation && !confirmed.access_risk {
                return Err(RISK_CONFIRMATION);
            }
            if review.expansion.is_some() && !confirmed.expansion {
                return Err(conflict(
                    "PLUGIN_ACCESS_EXPANSION",
                    "新版本会扩大音频访问权限，请核对变更并单独确认。",
                ));
            }
            accepted = Confirmations {
                access_risk: review.needs_confirmation,
                expansion: review.expansion.is_some(),
            };
            "plugin_package_updated"
        }
        Action::Unchanged => return Err(conflict("PLUGIN_ALREADY_INSTALLED", "此插件包已安装。")),
        Action::PermissionConflict => {
            return Err(conflict(
                "PLUGIN_PERMISSION_CONFLICT",
                "更新不能改变插件权限类型。",
            ));
        }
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
             revision=excluded.revision,enabled=plugin_packages.enabled AND $5,updated_at=statement_timestamp()
         RETURNING *",
    )
    .bind(&package.manifest.id)
    .bind(SqlJson(&package.manifest))
    .bind(&package.digest)
    .bind(Uuid::new_v4())
    .bind(package.manifest.media.is_some())
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if saved.enabled
        && let Some(policy) = &saved.package.manifest.media
    {
        policy
            .effective(&saved.settings)
            .retire_sessions(&mut tx)
            .await?;
    }
    audit(&mut tx, actor, action, &saved, request_id, accepted).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(saved)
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
    let mut risk_accepted = false;
    if input.enabled
        && let Some(policy) = &current.package.manifest.media
    {
        let occupied: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM plugin_packages WHERE enabled AND manifest->'schema_version'='2'::jsonb)",
        ).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
        if occupied {
            return Err(conflict(
                "PLUGIN_POLICY_CONFLICT",
                "已有媒体策略运行中，同一站点只能启用一个。",
            ));
        }
        risk_accepted =
            !policy.allows_web() && (!app_listener() || !policy.recent_playback(&mut tx).await?);
        if risk_accepted && !input.confirm_access_risk {
            return Err(RISK_CONFIRMATION);
        }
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
    if saved.enabled
        && let Some(policy) = &saved.package.manifest.media
    {
        policy
            .effective(&saved.settings)
            .retire_sessions(&mut tx)
            .await?;
    }
    audit(
        &mut tx,
        Some(principal.user_id),
        action,
        &saved,
        request_id,
        Confirmations {
            access_risk: risk_accepted,
            expansion: false,
        },
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(saved))
}

async fn configure(
    State(api): State<Api>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Installed>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let id = admin_id(path)?;
    let (mut input, body): (Configure, _) = with_body(request).await?;
    let supplied = body["settings"].as_object().ok_or(Problem::InvalidFields)?;
    if !input.settings.valid() {
        return Err(Problem::Domain(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_PLUGIN_SETTINGS",
            "请检查文字、二维码选项与 HTTPS 链接。公开地址不能带登录凭据或签名，打开链接仅可使用一次 {item_id}。",
        ));
    }
    let expected = uuid(&input.expected_revision)?;
    let mut tx = begin_write(&api, &mut conn, &headers, &principal).await?;
    let current = require_revision(&mut tx, &id, expected).await?;
    if current.package.manifest.media.is_none() {
        return Err(Problem::InvalidFields);
    }
    input.settings.merge(&current.settings, supplied);
    if current.settings == input.settings {
        tx.commit().await.map_err(pg::Error::from)?;
        return Ok(Json(current));
    }
    let saved: Installed = sqlx::query_as(
        "UPDATE plugin_packages SET settings=$2,revision=$3,updated_at=statement_timestamp()
          WHERE id=$1 RETURNING *",
    )
    .bind(id)
    .bind(SqlJson(&input.settings))
    .bind(Uuid::new_v4())
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let changed = current.settings.downloads_disabled != saved.settings.downloads_disabled;
    if changed
        && saved.enabled
        && saved.settings.downloads_disabled
        && let Some(policy) = &saved.package.manifest.media
    {
        policy
            .effective(&saved.settings)
            .retire_sessions(&mut tx)
            .await?;
    }
    audit(
        &mut tx,
        Some(principal.user_id),
        if changed {
            "plugin_package_downloads_changed"
        } else {
            "plugin_package_configured"
        },
        &saved,
        request_id,
        Confirmations::default(),
    )
    .await?;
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
    if current.enabled && current.package.manifest.media.is_some() {
        return Err(conflict(
            "PLUGIN_POLICY_ACTIVE",
            "请先确认停用媒体策略，再卸载插件。",
        ));
    }
    sqlx::query("DELETE FROM plugin_packages WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    audit(
        &mut tx,
        Some(principal.user_id),
        "plugin_package_uninstalled",
        &current,
        request_id,
        Confirmations::default(),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn command<T: serde::de::DeserializeOwned>(request: Request) -> Result<T, Problem> {
    let (input, body) = with_body(request).await?;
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
    lock_registry(&mut tx).await?;
    Ok(tx)
}

async fn lock_registry(tx: &mut Transaction<'_, Postgres>) -> Result<(), Problem> {
    // Keep revision checks, writes and the installation limit consistent across API processes.
    sqlx::query("SELECT pg_advisory_xact_lock(6064872032)")
        .execute(&mut **tx)
        .await
        .map_err(pg::Error::from)?;
    Ok(())
}

async fn audit(
    conn: &mut PgConnection,
    actor: Option<Uuid>,
    action: &str,
    row: &Installed,
    request_id: Uuid,
    accepted: Confirmations,
) -> Result<(), Problem> {
    Ok(accounts::audit(
        conn,
        None,
        actor,
        action,
        json!({
            "plugin_id": row.package.manifest.id,
            "version": row.package.manifest.version,
            "digest": row.package.digest,
            "enabled": row.enabled,
            "downloads_disabled": row.settings.downloads_disabled,
            "confirmed_access_risk": accepted.access_risk,
            "confirmed_expansion": accepted.expansion,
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
