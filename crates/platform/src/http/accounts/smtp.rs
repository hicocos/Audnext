use std::time::Duration;

use axum::http::header;
use serde::Deserializer;
use tokio::time::{Instant, timeout_at};

use super::*;
use crate::smtp::{self as transport, SendError, Settings};

const TEST_INTERVAL_SECONDS: u32 = 15;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/admin/smtp", get(get_settings).put(put_settings))
        .route("/api/v1/admin/smtp/test", post(test))
}

async fn get_settings(
    State(api): State<Api>,
    headers: HeaderMap,
) -> Result<Json<transport::Status>, Problem> {
    if headers.contains_key(header::ORIGIN) {
        api.check_origin(&headers)?;
    }
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Json(transport::status(&mut conn).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Put {
    enabled: bool,
    registration_email_required: Option<bool>,
    email_filter: Option<pg::reader_email::EmailFilter>,
    from_address: String,
    host: String,
    port: i32,
    security: String,
    auth: bool,
    username: String,
    #[serde(default, deserialize_with = "password_change")]
    password: PasswordChange,
}

#[derive(Default)]
enum PasswordChange {
    #[default]
    Keep,
    Clear,
    Replace(String),
}

fn password_change<'de, D: Deserializer<'de>>(input: D) -> Result<PasswordChange, D::Error> {
    Ok(match Option::<String>::deserialize(input)? {
        None => PasswordChange::Clear,
        Some(password) => PasswordChange::Replace(password),
    })
}

async fn put_settings(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<transport::Status>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let input = typed_input::<Put>(request).await?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let settings = Settings {
        enabled: input.enabled,
        from_address: input.from_address,
        host: input.host,
        port: input.port,
        security: input.security,
        auth: input.auth,
        username: input.username,
    };
    if !settings.valid() {
        return Err(Problem::InvalidFields);
    }
    let mut email_filter = input.email_filter;
    if let Some(filter) = &mut email_filter {
        filter.normalize().map_err(|message| {
            Problem::Domain(
                StatusCode::UNPROCESSABLE_ENTITY,
                "VALIDATION_FAILED",
                message,
            )
        })?;
    }
    let key = api.runtime.smtp_key();
    let keep_password = matches!(input.password, PasswordChange::Keep);
    let ciphertext = match input.password {
        PasswordChange::Keep => None,
        PasswordChange::Clear if settings.enabled && settings.auth => {
            return Err(password_required());
        }
        PasswordChange::Clear => None,
        PasswordChange::Replace(password) => {
            if password.is_empty() || password.len() > 1024 || password.contains(['\r', '\n', '\0'])
            {
                return Err(Problem::InvalidFields);
            }
            Some(key.ok_or_else(key_problem)?.seal(&password)?)
        }
    };
    if settings.enabled && settings.auth && key.is_none() {
        return Err(key_problem());
    }

    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    super::lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let previous: bool = sqlx::query_scalar(
        "SELECT registration_email_required FROM smtp_settings WHERE singleton FOR UPDATE",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let required = input.registration_email_required.unwrap_or(previous);
    if required && !settings.enabled {
        return Err(Problem::Domain(
            StatusCode::UNPROCESSABLE_ENTITY,
            "REGISTRATION_EMAIL_NEEDS_SMTP",
            "启用注册邮箱验证时，必须同时启用邮件发送服务",
        ));
    }
    if required != previous {
        sqlx::query("DELETE FROM registration_codes")
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    }
    let updated = transport::update(
        &mut tx,
        settings,
        required,
        email_filter,
        keep_password,
        ciphertext,
    )
    .await?
    .ok_or_else(password_required)?;
    let filter = &updated.policy.email_filter;
    store::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "smtp_settings_updated",
        json!({
            "registration_email_required": required,
            "email_filter_enabled": filter.enabled,
            "email_filter_mode": filter.mode,
            "email_filter_count": filter.keywords.lines().count()
        }),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(updated))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Test {
    to: String,
}

async fn test(State(api): State<Api>, request: Request) -> Result<StatusCode, Problem> {
    // Let SMTP report its timeout before the request middleware's deadline.
    let config = api.runtime.config();
    let deadline = Instant::now()
        + transport::SEND_TIMEOUT
        + config
            .request
            .saturating_sub(config.queue + Duration::from_millis(75));
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let input = typed_input::<Test>(request).await?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    if !transport::valid_address(&input.to) {
        return Err(Problem::InvalidFields);
    }

    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    super::lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let admitted = sqlx::query(
        "UPDATE smtp_settings SET test_after=clock_timestamp()+make_interval(secs => $1)
         WHERE singleton AND enabled AND test_after<=clock_timestamp()",
    )
    .bind(f64::from(TEST_INTERVAL_SECONDS))
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .rows_affected()
        != 0;
    if !admitted {
        let enabled: bool = sqlx::query_scalar("SELECT enabled FROM smtp_settings WHERE singleton")
            .fetch_one(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
        return Err(if enabled {
            Problem::Quota("smtp_test_rate", 1, TEST_INTERVAL_SECONDS)
        } else {
            send_problem(SendError::Disabled)
        });
    }
    let mail = crate::mail_templates::render(&mut *tx, "test", &Default::default())
        .await
        .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    drop(conn);

    timeout_at(
        deadline,
        transport::send(&api.runtime, &input.to, mail, Uuid::new_v4(), None),
    )
    .await
    .unwrap_or(Err(SendError::Transient("smtp_timeout")))
    .map_err(send_problem)?;
    Ok(StatusCode::NO_CONTENT)
}

fn password_required() -> Problem {
    Problem::Domain(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SMTP_PASSWORD_REQUIRED",
        "启用 SMTP 认证需要设置密码",
    )
}

fn key_problem() -> Problem {
    Problem::Domain(
        StatusCode::SERVICE_UNAVAILABLE,
        "SMTP_KEY_UNAVAILABLE",
        "SMTP 加密密钥不可用，请检查服务配置",
    )
}

fn send_problem(error: SendError) -> Problem {
    use StatusCode as S;
    let (status, code, message) = match error {
        SendError::Disabled => (S::CONFLICT, "SMTP_DISABLED", "SMTP 投递尚未启用"),
        SendError::Permanent("smtp_key") => return key_problem(),
        SendError::Permanent("smtp_configuration") => {
            (S::CONFLICT, "SMTP_CONFIGURATION", "SMTP 设置不完整或无效")
        }
        SendError::Permanent("smtp_auth") => (
            S::BAD_GATEWAY,
            "SMTP_AUTH_FAILED",
            "SMTP 认证失败，请检查用户名和密码",
        ),
        SendError::Permanent("smtp_tls") => (
            S::BAD_GATEWAY,
            "SMTP_TLS_FAILED",
            "SMTP TLS 协商或证书验证失败，请检查主机名、端口和加密模式",
        ),
        SendError::Permanent("smtp_starttls_required") => (
            S::BAD_GATEWAY,
            "SMTP_STARTTLS_REQUIRED",
            "SMTP 服务器未提供所需的 STARTTLS",
        ),
        SendError::Permanent("smtp_recipient" | "smtp_message") => return Problem::InvalidFields,
        SendError::Permanent("smtp_protocol") => (
            S::BAD_GATEWAY,
            "SMTP_PROTOCOL_ERROR",
            "SMTP 服务器响应无效，请检查主机、端口和加密模式",
        ),
        SendError::Permanent(_) => (
            S::BAD_GATEWAY,
            "SMTP_REJECTED",
            "SMTP 服务器拒绝了邮件，请检查发件地址、收件地址和服务商策略",
        ),
        SendError::Transient("smtp_relay_temporary") => (
            S::BAD_GATEWAY,
            "SMTP_TEMPORARY_REJECTION",
            "SMTP 服务器暂时拒绝请求，请稍后重试",
        ),
        SendError::Transient("smtp_connection") => (
            S::BAD_GATEWAY,
            "SMTP_CONNECTION_FAILED",
            "无法连接 SMTP 服务器，请检查主机、端口和网络",
        ),
        SendError::Transient("smtp_timeout") => (
            S::GATEWAY_TIMEOUT,
            "SMTP_TIMEOUT",
            "SMTP 投递超时，请检查网络和加密模式",
        ),
        SendError::Transient(_) => return Problem::Unavailable("smtp_settings"),
    };
    Problem::Domain(status, code, message)
}
