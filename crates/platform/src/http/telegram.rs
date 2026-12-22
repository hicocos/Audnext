//! Opt-in private Telegram registration and one-to-one reader binding.
//! Website password, email and CAPTCHA checks stay in the normal auth flow.
mod cards;
mod commands;
mod community;
mod delivery;
mod handoff;
mod member;
mod menu;
mod operations;
mod pairing;
mod profile;
mod settings;
mod transport;

use std::time::Duration;

use ring::{
    aead, hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, Semaphore};
use uuid::Uuid;

use super::{Problem, Runtime};
use crate::pg;

pub(crate) use delivery::run;
pub(super) use handoff::{Proof, verify, verify_for};
use settings::Settings;
pub(super) use settings::routes;
use transport::{Client, Failure};

pub(super) const COMMUNITY_TIMEOUT: Duration = community::QUERY_TIMEOUT;
pub(super) const ADMIN_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_TELEGRAM_ID: i64 = (1 << 52) - 1;

pub(super) struct Service {
    key: Option<Key>,
    client: Client,
    changed: Notify,
    admin: Semaphore,
}

impl Service {
    pub(super) fn new() -> anyhow::Result<Self> {
        // A missing Telegram-specific key must not lock administrators out
        // of the recovery switch. Never substitute a different key on error.
        let secret = match crate::config::secret_key("AB_TELEGRAM_KEY_FILE") {
            Ok(Some(key)) => Some(key),
            Ok(None) => crate::config::secret_key("AB_INVITE_KEY_FILE")?,
            Err(_) => {
                tracing::warn!(event = "telegram_key_unavailable");
                None
            }
        };
        let mut key = secret.as_ref().map(Key::new).transpose()?;
        if let (Some(keys), Some(invite)) =
            (&mut key, crate::config::secret_key("AB_INVITE_KEY_FILE")?)
        {
            keys.invites = hmac::Key::new(hmac::HMAC_SHA256, &invite);
        }
        Ok(Self {
            key,
            client: Client::new()?,
            changed: Notify::new(),
            admin: Semaphore::new(1),
        })
    }
}

struct Key {
    wrapping: aead::LessSafeKey,
    signing: hmac::Key,
    invites: hmac::Key,
}

// Bind each encrypted token to the exact site account and private chat.
// Callback signatures additionally expire on every configuration change.
#[derive(Clone, Copy)]
struct Binding {
    owner: Uuid,
    chat: i64,
    bot: i64,
}

impl Binding {
    fn aad(self) -> Vec<u8> {
        format!(
            "audnext:telegram:v1:{}:{}:{}",
            self.owner, self.chat, self.bot
        )
        .into_bytes()
    }
}

impl Key {
    fn new(raw: &[u8; 32]) -> anyhow::Result<Self> {
        let master = hmac::Key::new(hmac::HMAC_SHA256, raw);
        let derived = hmac::sign(&master, b"audnext:telegram:wrapping-key:v1");
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, derived.as_ref())
            .map_err(|_| anyhow::anyhow!("could not initialize Telegram key"))?;
        let sign = hmac::sign(&master, b"audnext:telegram:buttons:v1");
        Ok(Self {
            wrapping: aead::LessSafeKey::new(key),
            signing: hmac::Key::new(hmac::HMAC_SHA256, sign.as_ref()),
            invites: master,
        })
    }

    fn seal(&self, binding: Binding, token: &str) -> Result<Vec<u8>, pg::Error> {
        let mut nonce = [0; aead::NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| pg::Error::Entropy)?;
        let mut data = token.as_bytes().to_vec();
        self.wrapping
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(binding.aad()),
                &mut data,
            )
            .map_err(|_| pg::Error::Entropy)?;
        Ok([nonce.as_slice(), &data].concat())
    }

    fn open(&self, binding: Binding, sealed: &[u8]) -> Option<String> {
        let (nonce, data) = sealed.split_at_checked(aead::NONCE_LEN)?;
        let mut data = data.to_vec();
        let token = self
            .wrapping
            .open_in_place(
                aead::Nonce::try_assume_unique_for_key(nonce).ok()?,
                aead::Aad::from(binding.aad()),
                &mut data,
            )
            .ok()?;
        let token = std::str::from_utf8(token).ok()?;
        (token_id(token) == Some(binding.bot)).then(|| token.to_owned())
    }
}

fn numeric_id(text: &str) -> Option<i64> {
    let id = text.parse::<i64>().ok()?;
    ((1..=MAX_TELEGRAM_ID).contains(&id) && id.to_string() == text).then_some(id)
}

fn token_id(token: &str) -> Option<i64> {
    let (id, secret) = token.split_once(':')?;
    ((24..=128).contains(&secret.len())
        && secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    .then(|| numeric_id(id))?
}

#[cfg(test)]
mod tests;
