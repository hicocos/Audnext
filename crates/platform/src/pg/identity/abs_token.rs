//! Some ABS clients schedule a refresh only when the access token exposes
//! an expiry. The signed token is still a database-backed credential. Never
//! use its claims to decide identity, lifetime, permissions or revocation.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use ring::hmac;
use serde_json::json;
use uuid::Uuid;

// Base64url encoding of the fixed JOSE header {"alg":"HS256","typ":"JWT"}.
const HEADER: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9";

pub(crate) fn signing_key(master: &hmac::Key) -> hmac::Key {
    let derived = hmac::sign(master, b"audnext:abs:access-token:v1");
    hmac::Key::new(hmac::HMAC_SHA256, derived.as_ref())
}

pub(super) fn issue(
    key: &hmac::Key,
    user: Uuid,
    now: DateTime<Utc>,
    until: DateTime<Utc>,
) -> String {
    let claims = json!({
        "type": "access",
        "userId": user,
        "jti": Uuid::new_v4(),
        "iat": now.timestamp(),
        "exp": until.timestamp(),
    });
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    let input = format!("{HEADER}.{payload}");
    let signature = hmac::sign(key, input.as_bytes());
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
}

pub(crate) fn signed_by(key: &hmac::Key, token: &str) -> bool {
    if token.len() > 512 {
        return false;
    }
    let Some((input, signature)) = token.rsplit_once('.') else {
        return false;
    };
    if input
        .split_once('.')
        .is_none_or(|(header, _)| header != HEADER)
    {
        return false;
    }
    let Ok(tag) = URL_SAFE_NO_PAD.decode(signature) else {
        return false;
    };
    hmac::verify(key, input.as_bytes(), &tag).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ios_can_schedule_refresh_without_exposing_a_refresh_credential() {
        let master = hmac::Key::new(hmac::HMAC_SHA256, &[7; 32]);
        let key = signing_key(&master);
        let user = Uuid::new_v4();
        let now = Utc::now();
        let end = now + chrono::TimeDelta::minutes(15);
        let token = issue(&key, user, now, end);
        assert!(signed_by(&key, &token));
        assert!(!signed_by(&master, &token));
        assert_ne!(token, issue(&key, user, now, end));
        let parts: Vec<_> = token.split('.').collect();
        assert_eq!(parts.len(), 3);
        let decode = |s| {
            serde_json::from_slice::<serde_json::Value>(&URL_SAFE_NO_PAD.decode(s).unwrap())
                .unwrap()
        };
        assert_eq!(decode(parts[0]), json!({"alg":"HS256","typ":"JWT"}));
        let payload = decode(parts[1]);
        assert_eq!(payload["type"], "access");
        assert_eq!(payload["userId"], user.to_string());
        assert_eq!(payload["exp"], end.timestamp());
        assert_eq!(payload["iat"], now.timestamp());
        assert!(payload.get("refreshToken").is_none());
        let changed = format!("{}.e30.{}", parts[0], parts[2]);
        assert!(!signed_by(&key, &changed));
        assert!(!signed_by(&key, &format!("{token}.")));
        assert!(!signed_by(&key, "abs.invalid"));
    }
}
