//! GeeTest v4. The route chooses the policy and credentials, never the caller.
mod settings;
mod verification;

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use axum::{Router, http::StatusCode};
use ring::{aead, hmac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, pool::PoolConnection, types::Json};

use super::{Problem, auth::Api};
use crate::pg::{
    self,
    identity::{self, Principal},
};

pub(super) use verification::Proof;
pub(super) const TIMEOUT: Duration = Duration::from_secs(3);

pub(super) fn routes() -> Router<Api> {
    settings::routes()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Smart,
    Slide,
    Invisible,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Scene {
    Login,
    Join,
    RegistrationCode,
    Invite,
    Recover,
    Avatar,
    Checkin,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    scenes: BTreeMap<Scene, Option<Mode>>,
    login_after: u8,
    invite_after: u8,
    language: String,
    timeout_ms: u32,
    hide_success: bool,
    outside_close: bool,
    check_ip: bool,
}

impl Policy {
    fn after(&self, scene: Scene) -> u8 {
        match scene {
            Scene::Login => self.login_after,
            Scene::Invite => self.invite_after,
            _ => 0,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Profile {
    captcha_id: String,
    sealed: String,
    #[serde(default)]
    verified: bool,
}

#[derive(sqlx::FromRow)]
pub(super) struct Settings {
    revision: i64,
    enabled: bool,
    policy: Json<Policy>,
    profiles: Json<BTreeMap<Mode, Profile>>,
}

impl Settings {
    async fn read(conn: &mut PgConnection) -> Result<Self, Problem> {
        let mut settings: Self = sqlx::query_as(
            "SELECT revision,enabled,policy,profiles FROM geetest_settings WHERE singleton",
        )
        .fetch_one(conn)
        .await
        .map_err(pg::Error::from)?;
        // Policies saved before the check-in scene was added keep it disabled.
        settings.policy.scenes.entry(Scene::Checkin).or_insert(None);
        Ok(settings)
    }

    fn mode(&self, scene: Scene) -> Result<Option<Mode>, Problem> {
        if !self.enabled {
            return Ok(None);
        }
        self.policy.scenes.get(&scene).copied().ok_or(CONFIGURATION)
    }

    // Retain the original key slot as AES-GCM associated data. A verified
    // installation has exactly one ID shared by every method. Older active
    // installations keep their bindings until an administrator revalidates.
    fn binding(&self, mode: Mode) -> Result<(Mode, &Profile), Problem> {
        if let Some((&slot, provider)) = self.profiles.first_key_value()
            && provider.verified
        {
            return Ok((slot, provider));
        }
        Ok((mode, self.profiles.get(&mode).ok_or(CONFIGURATION)?))
    }

    pub(super) fn public(&self) -> Result<Option<Value>, Problem> {
        if !self.enabled {
            return Ok(None);
        }
        let p = &self.policy;
        let mut scenes = BTreeMap::new();
        for (&scene, &mode) in &p.scenes {
            if let Some(mode) = mode {
                let (_, profile) = self.binding(mode)?;
                scenes.insert(
                    scene,
                    json!({
                        "mode":mode, "captcha_id":profile.captcha_id, "after":p.after(scene)
                    }),
                );
            }
        }
        Ok(Some(json!({
            "scenes":scenes, "language":p.language, "timeout_ms":p.timeout_ms,
            "hide_success":p.hide_success, "outside_close":p.outside_close
        })))
    }
}

const CONFIGURATION: Problem = Problem::Domain(
    StatusCode::SERVICE_UNAVAILABLE,
    "GEETEST_CONFIGURATION",
    "人机验证配置不可用，请联系站点管理员",
);
const REQUIRED: Problem = Problem::Domain(
    StatusCode::FORBIDDEN,
    "GEETEST_REQUIRED",
    "请先完成人机验证",
);
const INVALID: Problem = Problem::Domain(
    StatusCode::FORBIDDEN,
    "GEETEST_FAILED",
    "人机验证未通过或已过期，请重新验证",
);

pub(super) struct Service {
    key: Option<aead::LessSafeKey>,
    client: reqwest::Client,
}

#[derive(PartialEq, Eq)]
pub(super) enum Verification {
    NotRequired,
    Passed,
}

impl Service {
    pub(super) fn new(invite_secret: Option<&[u8; 32]>) -> anyhow::Result<Arc<Self>> {
        // An installation can provide a separate wrapping key. Otherwise derive
        // a domain-separated key from the API-only persistent installation secret.
        // Never derive from the ephemeral key generated for legacy installations.
        let key = crate::config::secret_key("AB_GEETEST_KEY_FILE")?;
        let key = key
            .as_ref()
            .or(invite_secret)
            .map(|raw| {
                let derived = hmac::sign(
                    &hmac::Key::new(hmac::HMAC_SHA256, raw),
                    b"audnext:geetest:wrapping-key:v1",
                );
                aead::UnboundKey::new(&aead::AES_256_GCM, derived.as_ref())
                    .map(aead::LessSafeKey::new)
                    .map_err(|_| anyhow::anyhow!("could not initialize GeeTest key"))
            })
            .transpose()?;
        let client = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()?;
        Ok(Arc::new(Self { key, client }))
    }
}

impl Api {
    pub(super) async fn guard(
        &self,
        scene: Scene,
        lane: &str,
        identity: &str,
        proof: Option<Proof>,
    ) -> Result<Verification, Problem> {
        let mut conn = self.runtime.pg().acquire().await?;
        let attempts = pg::accounts::auth_budget(&mut conn, lane, identity).await?;
        let settings = Settings::read(&mut conn).await?;
        drop(conn); // Never hold a pool slot while waiting for the vendor.
        let Some(mode) = settings.mode(scene)? else {
            return Ok(Verification::NotRequired);
        };
        if proof.is_none() && attempts <= i32::from(settings.policy.after(scene)) {
            return Ok(Verification::NotRequired);
        }
        self.validate_captcha(&settings, mode, proof.ok_or(REQUIRED)?, None)
            .await?;
        Ok(Verification::Passed)
    }

    pub(super) async fn verify_checkin(
        &self,
        mut conn: PoolConnection<Postgres>,
        proof: Option<Proof>,
    ) -> Result<PoolConnection<Postgres>, Problem> {
        let settings = Settings::read(&mut conn).await?;
        let Some(mode) = settings.mode(Scene::Checkin)? else {
            return Ok(conn);
        };
        drop(conn);
        self.validate_captcha(&settings, mode, proof.ok_or(REQUIRED)?, None)
            .await?;
        Ok(self.runtime.pg().acquire().await?)
    }

    pub(super) async fn authorize_avatar(
        &self,
        principal: &Principal,
        proof: Option<Proof>,
    ) -> Result<Option<String>, Problem> {
        if principal.is_operator {
            return Ok(None);
        }
        let mut conn = self.runtime.pg().acquire().await?;
        let settings = Settings::read(&mut conn).await?;
        drop(conn);
        let Some(mode) = settings.mode(Scene::Avatar)? else {
            return Ok(None);
        };
        let proof = proof.ok_or(REQUIRED)?;
        let token = identity::token()?;
        let hash = upload_hash(principal, settings.revision, &token);
        self.validate_captcha(&settings, mode, proof, Some(hash))
            .await?;
        Ok(Some(token))
    }
}

// A proof authorizes just one upload from the same signed-in session and
// policy revision. Store only a one-way digest of the random bearer value.
fn upload_hash(principal: &Principal, revision: i64, token: &str) -> [u8; 32] {
    identity::digest(&format!(
        "avatar:{}:{}:{revision}:{token}",
        principal.user_id, principal.family_id
    ))
}

pub(super) async fn consume_avatar(
    conn: &mut PgConnection,
    principal: &Principal,
    token: Option<&str>,
) -> Result<(), Problem> {
    if principal.is_operator {
        return Ok(());
    }
    let settings = Settings::read(conn).await?;
    if settings.mode(Scene::Avatar)?.is_none() {
        return Ok(());
    }
    let token = token.filter(|t| t.len() == 43).ok_or(REQUIRED)?;
    let hash = upload_hash(principal, settings.revision, token);
    let consumed = sqlx::query(
        "UPDATE geetest_receipts SET upload_hash=NULL
         WHERE upload_hash=$1 AND upload_until>statement_timestamp()
           AND EXISTS(SELECT FROM geetest_settings WHERE singleton AND revision=$2)",
    )
    .bind(hash.as_slice())
    .bind(settings.revision)
    .execute(conn)
    .await
    .map_err(pg::Error::from)?;
    if consumed.rows_affected() != 1 {
        return Err(INVALID);
    }
    Ok(())
}
