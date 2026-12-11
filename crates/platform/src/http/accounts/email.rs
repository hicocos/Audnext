use super::*;
use crate::{pg::reader_email, smtp};

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/me/email", get(get_status).put(update))
        .route("/api/v1/me/email/resend", post(resend))
        .route("/api/v1/me/email/verify", post(verify))
}

pub(super) fn address(value: &str) -> Result<String, Problem> {
    let value = value.trim();
    if !smtp::valid_address(value) {
        return Err(Problem::InvalidFields);
    }
    let (local, domain) = value.rsplit_once('@').ok_or(Problem::InvalidFields)?;
    Ok(format!("{local}@{}", domain.to_ascii_lowercase()))
}

fn reader(principal: &Principal) -> Result<Uuid, Problem> {
    if principal.is_operator {
        return Err(Problem::Forbidden);
    }
    Ok(principal.user_id)
}

async fn get_status(
    State(api): State<Api>,
    headers: HeaderMap,
) -> Result<Json<reader_email::Status>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    Ok(Json(
        reader_email::status(&mut conn, reader(&principal)?).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    #[serde(deserialize_with = "Option::deserialize")]
    email: Option<String>,
    enabled: bool,
}

async fn update(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<reader_email::Status>, Problem> {
    let headers = request.headers().clone();
    let (input, _) = typed_input::<Update>(request).await?;
    let address = input.email.as_deref().map(address).transpose()?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let user = reader(&principal)?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let status = reader_email::update(&mut tx, user, address.as_deref(), input.enabled).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(status))
}

async fn resend(State(api): State<Api>, headers: HeaderMap) -> Result<StatusCode, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let user = reader(&principal)?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    reader_email::resend(&mut tx, user).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verification {
    code: String,
}

async fn verify(State(api): State<Api>, request: Request) -> Result<StatusCode, Problem> {
    let headers = request.headers().clone();
    let (input, _) = typed_input::<Verification>(request).await?;
    if input.code.len() != 6 || !input.code.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let user = reader(&principal)?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let valid = reader_email::verify(&mut tx, user, &input.code).await?;
    // A wrong code also commits so its guess is counted.
    tx.commit().await.map_err(pg::Error::from)?;
    if !valid {
        return Err(Problem::Domain(
            StatusCode::UNPROCESSABLE_ENTITY,
            "EMAIL_VERIFICATION_INVALID",
            "邮箱验证码错误、过期或已失效",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}
