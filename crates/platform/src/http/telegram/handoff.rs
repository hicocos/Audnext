//! The web application accepts a short binding code, or a high-entropy
//! registration ticket. Neither is an access credential or a password reset.
use super::*;
use crate::http::{
    auth::{Api, credential_digest},
    input::typed_input,
};
use axum::{
    Json,
    extract::{Request, State},
};
use pg::{identity, telegram};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(in crate::http) enum Proof {
    Code {
        code: String,
    },
    Ticket {
        ticket: String,
        init_data: Option<String>,
    },
}

pub(super) fn code_digest(raw: &str) -> Option<[u8; 32]> {
    if raw.len() > 32 {
        return None;
    }
    let compact: String = raw
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'-')
        .map(|b| b.to_ascii_uppercase() as char)
        .collect();
    if compact.len() != 12 || identity::short_invitation_digest(&compact).is_none() {
        return None;
    }
    Some(identity::digest(&format!(
        "audnext:telegram:binding:{compact}"
    )))
}

// Telegram's Web App initData is a signed form string, not a trusted user ID.
// Normal HTTPS browsers carry only the single-use registration capability.
fn app_peer(data: &str, token: &str, now: i64) -> Option<i64> {
    if data.is_empty() || data.len() > 8192 {
        return None;
    }
    let mut fields = BTreeMap::new();
    for (k, v) in url::form_urlencoded::parse(data.as_bytes()) {
        if k.is_empty()
            || !k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || v.contains(['\r', '\n'])
            || fields.insert(k.into_owned(), v.into_owned()).is_some()
        {
            return None;
        }
    }
    let hash = fields.remove("hash")?;
    if !hash.is_ascii() || hash.len() != 64 {
        return None;
    }
    let mut signature = [0u8; 32];
    for (i, b) in signature.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hash[i * 2..i * 2 + 2], 16).ok()?;
    }
    let input = fields
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n");
    let root = hmac::Key::new(hmac::HMAC_SHA256, b"WebAppData");
    let secret = hmac::sign(&root, token.as_bytes());
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_ref());
    hmac::verify(&key, input.as_bytes(), &signature).ok()?;
    let at = fields.get("auth_date")?.parse::<i64>().ok()?;
    if !(now - 900..=now + 60).contains(&at) {
        return None;
    }
    let user: Value = serde_json::from_str(fields.get("user")?).ok()?;
    user["id"]
        .as_i64()
        .filter(|id| (1..=MAX_TELEGRAM_ID).contains(id))
}

pub(in crate::http) async fn verify(
    runtime: &Runtime,
    input: Option<Proof>,
) -> Result<Option<telegram::Proof>, Problem> {
    verify_for(runtime, input, None).await
}

pub(in crate::http) async fn verify_for(
    runtime: &Runtime,
    input: Option<Proof>,
    existing: Option<Uuid>,
) -> Result<Option<telegram::Proof>, Problem> {
    let Some(input) = input else { return Ok(None) };
    let invalid = || pg::Error::TelegramExpired;
    let mut conn = runtime.pg().acquire().await?;
    let settings = Settings::read(&mut conn).await?;
    // A consumed code has no draft. Resolve the authenticated account first,
    // before parsing the proof or querying Telegram about an unrelated chat.
    if let (Some(user), Some(bot)) = (existing, settings.bot_id) {
        telegram::check_login_binding(&mut conn, bot, user, true).await?;
    }
    let proof = match input {
        Proof::Code { code } => telegram::Proof::Code(code_digest(&code).ok_or_else(invalid)?),
        Proof::Ticket { ticket, init_data } => {
            let hash = credential_digest(&ticket).map_err(|_| invalid())?;
            let peer = if let Some(data) = init_data {
                let token = settings.token(runtime.telegram()).ok_or_else(invalid)?;
                Some(app_peer(&data, &token, chrono::Utc::now().timestamp()).ok_or_else(invalid)?)
            } else {
                None
            };
            telegram::Proof::Ticket { hash, peer }
        }
    };
    let exempt = if let Some(user) = existing {
        settings.new_users_only && !telegram::required(&mut conn, user).await?
    } else {
        false
    };
    if settings.enabled && settings.community().active() && !exempt {
        let bot = settings.bot_id.ok_or_else(invalid)?;
        let service = runtime.telegram();
        let token = settings.token(service).ok_or_else(invalid)?;
        let draft = telegram::find(&mut conn, bot, proof, false).await?;
        drop(conn);
        settings
            .community()
            .verify(&service.client, &token, bot, draft.chat_id)
            .await
            .require()?;
    }
    Ok(Some(proof))
}

pub(super) async fn lookup(
    State(api): State<Api>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    api.check_origin(request.headers())?;
    let proof = typed_input::<Proof>(request).await?;
    if !matches!(proof, Proof::Ticket { .. }) {
        return Err(Problem::InvalidFields);
    }
    let proof = verify(&api.runtime, Some(proof)).await?;
    let mut conn = api.runtime.pg().acquire().await?;
    let draft = telegram::registration(&mut conn, proof, None, false)
        .await?
        .ok_or(pg::Error::TelegramExpired)?;
    Ok(Json(
        json!({"username":draft.username,"invited":draft.invite_hash.is_some(),"expires_at":draft.expires_at}),
    ))
}
