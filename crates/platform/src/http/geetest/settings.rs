use super::*;
use crate::http::{
    accounts::{admin, lock_admin_write},
    input::typed_input,
};
use axum::{
    Json as Reply,
    extract::{Request, State},
    http::{HeaderMap, header},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::rand::{SecureRandom, SystemRandom};
use sqlx::Connection;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/admin/geetest", get(read).put(save))
        .route("/api/v1/admin/geetest/test", post(test))
        .route(
            "/api/v1/admin/geetest/credential",
            post(credential).delete(remove),
        )
        .route("/api/v1/admin/geetest/challenge", post(admin_challenge))
        .route("/api/v1/geetest/challenge", post(challenge))
}

fn aad(mode: Mode, id: &str) -> Vec<u8> {
    json!(["audnext:geetest:v1", mode, id])
        .to_string()
        .into_bytes()
}

impl Profile {
    fn seal(
        key: &aead::LessSafeKey,
        mode: Mode,
        captcha_id: String,
        secret: String,
    ) -> Result<Self, Problem> {
        let mut nonce = [0; aead::NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| pg::Error::Entropy)?;
        let mut data = secret.into_bytes();
        key.seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(aad(mode, &captcha_id)),
            &mut data,
        )
        .map_err(|_| pg::Error::Entropy)?;
        let sealed = URL_SAFE_NO_PAD.encode([nonce.as_slice(), &data].concat());
        Ok(Self {
            captcha_id,
            sealed,
            verified: false,
        })
    }

    pub(super) fn signing_key(
        &self,
        key: &aead::LessSafeKey,
        mode: Mode,
    ) -> Result<hmac::Key, Problem> {
        let mut data = URL_SAFE_NO_PAD
            .decode(&self.sealed)
            .map_err(|_| CONFIGURATION)?;
        let (nonce, data) = data
            .split_at_mut_checked(aead::NONCE_LEN)
            .ok_or(CONFIGURATION)?;
        let raw = key
            .open_in_place(
                aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| CONFIGURATION)?,
                aead::Aad::from(aad(mode, &self.captcha_id)),
                data,
            )
            .map_err(|_| CONFIGURATION)?;
        Ok(hmac::Key::new(hmac::HMAC_SHA256, raw))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    revision: i64,
    enabled: bool,
    policy: Policy,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credential {
    revision: i64,
    captcha_id: String,
    captcha_key: Option<String>,
    geetest: Proof,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Removal {
    revision: i64,
}

const CONFLICT: Problem = Problem::Domain(
    StatusCode::CONFLICT,
    "GEETEST_CHANGED",
    "验证设置已被修改，请刷新后再试",
);
const NO_PROFILE: Problem = Problem::Domain(
    StatusCode::UNPROCESSABLE_ENTITY,
    "GEETEST_CREDENTIALS_REQUIRED",
    "请先验证并保存极验行为验 4.0",
);

impl Input {
    fn apply(self, mut current: Settings, service: &Service) -> Result<Settings, Problem> {
        current.expect_revision(self.revision)?;
        let p = self.policy;
        if p.scenes.len() != 7
            || p.login_after > 5
            || p.invite_after > 5
            || !(3000..=15000).contains(&p.timeout_ms)
            || !matches!(
                p.language.as_str(),
                "auto" | "zho" | "zho-tw" | "zho-hk" | "eng" | "jpn" | "kor"
            )
        {
            return Err(Problem::InvalidFields);
        }
        let selected = p.scenes.values().any(Option::is_some);
        if self.enabled && !selected {
            return Err(Problem::Domain(
                StatusCode::UNPROCESSABLE_ENTITY,
                "GEETEST_NO_SCENES",
                "请至少开启一个验证场景",
            ));
        }
        // Keep emergency shutdown available even if the wrapping key is lost.
        if (self.enabled || (selected && p.scenes != current.policy.scenes))
            && !current.ready(service)
        {
            return Err(NO_PROFILE);
        }
        current.enabled = self.enabled;
        current.policy = Json(p);
        Ok(current)
    }
}

impl Settings {
    fn expect_revision(&self, revision: i64) -> Result<(), Problem> {
        if self.revision != revision {
            return Err(CONFLICT);
        }
        Ok(())
    }

    fn ready(&self, service: &Service) -> bool {
        self.profiles
            .first_key_value()
            .is_some_and(|(&slot, provider)| {
                provider.verified
                    && service
                        .key
                        .as_ref()
                        .is_some_and(|key| provider.signing_key(key, slot).is_ok())
            })
    }

    fn admin_view(&self, service: &Service) -> Reply<Value> {
        let provider = self
            .profiles
            .values()
            .next()
            .map(|p| json!({"captcha_id":p.captcha_id,"verified":self.ready(service)}));
        Reply(
            json!({"revision":self.revision,"enabled":self.enabled,"policy":self.policy,
            "provider":provider,"key_available":service.key.is_some()}),
        )
    }

    fn challenge(&self, service: &Service, mode: Mode) -> Result<Reply<Value>, Problem> {
        let (slot, provider) = self.binding(mode)?;
        let key = provider.signing_key(service.key.as_ref().ok_or(CONFIGURATION)?, slot)?;
        Ok(Reply(json!({"captcha_id":provider.captcha_id,"mode":mode,
            "risk_type":verification::risk_type(&key,mode)})))
    }
}

async fn read(State(api): State<Api>, headers: HeaderMap) -> Result<Reply<Value>, Problem> {
    if headers.contains_key(header::ORIGIN) {
        api.check_origin(&headers)?;
    }
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Settings::read(&mut conn).await?.admin_view(&api.geetest))
}

async fn snapshot(api: &Api, headers: &HeaderMap) -> Result<Settings, Problem> {
    let (mut conn, _) = admin(api, headers, true).await?;
    Settings::read(&mut conn).await
}

async fn save(State(api): State<Api>, request: Request) -> Result<Reply<Value>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let input = typed_input::<Input>(request).await?;
    let current = snapshot(&api, &headers).await?;
    let next = input.apply(current, &api.geetest)?;
    persist(&api, &headers, next).await
}

async fn credential(State(api): State<Api>, request: Request) -> Result<Reply<Value>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let input = typed_input::<Credential>(request).await?;
    let mut next = snapshot(&api, &headers).await?;
    next.expect_revision(input.revision)?;
    let id = input.captcha_id;
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Problem::InvalidFields);
    }
    let (slot, mut candidate) = match input.captcha_key {
        Some(secret) => {
            if !(16..=128).contains(&secret.len()) || !secret.bytes().all(|b| b.is_ascii_graphic())
            {
                return Err(Problem::InvalidFields);
            }
            (
                Mode::Smart,
                Profile::seal(
                    api.geetest.key.as_ref().ok_or(CONFIGURATION)?,
                    Mode::Smart,
                    id,
                    secret,
                )?,
            )
        }
        None => next
            .profiles
            .pop_first()
            .filter(|(_, p)| p.captcha_id == id)
            .ok_or(NO_PROFILE)?,
    };
    candidate.verified = true;
    next.profiles = Json(BTreeMap::from([(slot, candidate)]));
    // The candidate exists only in this request. Do not write anything to
    // geetest_settings or hold a database connection during verification.
    api.validate_captcha(&next, Mode::Smart, input.geetest, None)
        .await?;
    persist(&api, &headers, next).await
}

async fn remove(State(api): State<Api>, request: Request) -> Result<Reply<Value>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let input = typed_input::<Removal>(request).await?;
    let mut next = snapshot(&api, &headers).await?;
    next.expect_revision(input.revision)?;
    next.enabled = false;
    next.profiles.clear();
    for scene in next.policy.scenes.values_mut() {
        *scene = None;
    }
    persist(&api, &headers, next).await
}

async fn persist(
    api: &Api,
    headers: &HeaderMap,
    mut next: Settings,
) -> Result<Reply<Value>, Problem> {
    let (mut conn, principal) = admin(api, headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(api, &mut tx, headers, &principal).await?;
    next.revision += 1;
    let result = sqlx::query(
        "UPDATE geetest_settings SET revision=revision+1,enabled=$1,policy=$2,profiles=$3
         WHERE singleton AND revision=$4",
    )
    .bind(next.enabled)
    .bind(&next.policy)
    .bind(&next.profiles)
    .bind(next.revision - 1)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if result.rows_affected() != 1 {
        return Err(CONFLICT);
    }
    pg::accounts::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "geetest_settings_updated",
        json!({"enabled":next.enabled,"scenes":next.policy.scenes,"revision":next.revision}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(next.admin_view(&api.geetest))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicChallenge {
    scene: Scene,
}

async fn challenge(State(api): State<Api>, request: Request) -> Result<Reply<Value>, Problem> {
    if request.headers().contains_key(header::ORIGIN) {
        api.check_origin(request.headers())?;
    }
    let input = typed_input::<PublicChallenge>(request).await?;
    let mut conn = api.runtime.pg().acquire().await?;
    let settings = Settings::read(&mut conn).await?;
    if !settings.enabled {
        return Err(Problem::Missing);
    }
    let mode = settings
        .policy
        .scenes
        .get(&input.scene)
        .copied()
        .flatten()
        .ok_or(Problem::Missing)?;
    settings.challenge(&api.geetest, mode)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdminChallenge {
    revision: i64,
    mode: Mode,
}

async fn admin_challenge(
    State(api): State<Api>,
    request: Request,
) -> Result<Reply<Value>, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let input = typed_input::<AdminChallenge>(request).await?;
    let settings = snapshot(&api, &headers).await?;
    settings.expect_revision(input.revision)?;
    if !settings.ready(&api.geetest) {
        return Err(NO_PROFILE);
    }
    settings.challenge(&api.geetest, input.mode)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Trial {
    revision: i64,
    mode: Mode,
    geetest: Proof,
}

async fn test(State(api): State<Api>, request: Request) -> Result<StatusCode, Problem> {
    let headers = request.headers().clone();
    api.check_origin(&headers)?;
    let input = typed_input::<Trial>(request).await?;
    let settings = snapshot(&api, &headers).await?;
    settings.expect_revision(input.revision)?;
    if !settings.ready(&api.geetest) {
        return Err(NO_PROFILE);
    }
    api.validate_captcha(&settings, input.mode, input.geetest, None)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ciphertext_is_bound_to_profile_and_id() {
        let key =
            aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &[9; 32]).unwrap());
        let mut p = Profile::seal(&key, Mode::Slide, "a".repeat(32), "s".repeat(32)).unwrap();
        assert!(!p.sealed.contains(&"s".repeat(32)));
        assert!(p.signing_key(&key, Mode::Slide).is_ok());
        assert!(p.signing_key(&key, Mode::Smart).is_err());
        p.captcha_id = "b".repeat(32);
        assert!(p.signing_key(&key, Mode::Slide).is_err());
    }
}
