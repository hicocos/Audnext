use super::*;
use axum::http::StatusCode;
use reqwest::Client;
use std::fmt::Write as _;

const VALIDATE: &str = "https://gcaptcha4.geetest.com/validate";
const UNAVAILABLE: Problem = Problem::Domain(
    StatusCode::SERVICE_UNAVAILABLE,
    "GEETEST_UNAVAILABLE",
    "人机验证服务暂时不可用，请稍后重试",
);
const WRONG_MODE: Problem = Problem::Domain(
    StatusCode::UNPROCESSABLE_ENTITY,
    "GEETEST_MODE",
    "极验返回的验证方式或风险字段与设置不符，请联系管理员检查极验控制台",
);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::http) struct Proof {
    lot_number: String,
    captcha_output: String,
    pass_token: String,
    gen_time: String,
}

impl Proof {
    fn valid(&self, now: i64) -> bool {
        fn bounded(s: &str, max: usize) -> bool {
            !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_graphic())
        }
        bounded(&self.lot_number, 128)
            && bounded(&self.captcha_output, 16384)
            && bounded(&self.pass_token, 2048)
            && self.gen_time.len() == 10
            && self
                .gen_time
                .parse::<i64>()
                .is_ok_and(|seconds| (now - 900..=now + 120).contains(&seconds))
    }
}

fn signature(key: &hmac::Key, lot: &str) -> String {
    let mut hex = String::with_capacity(64);
    for b in hmac::sign(key, lot.as_bytes()).as_ref() {
        write!(hex, "{b:02x}").unwrap();
    }
    hex
}

pub(super) fn risk_type(key: &hmac::Key, mode: Mode) -> Option<String> {
    let kind = match mode {
        Mode::Smart => return None, // Keep GeeTest's adaptive console policy.
        Mode::Slide => "slide",
        Mode::Invisible => "ai", // Risk flags are mandatory at validate time.
    };
    let now = chrono::Utc::now();
    let msg = format!(
        "{kind}|{}.{:03}|{}",
        now.timestamp(),
        now.timestamp_subsec_millis(),
        uuid::Uuid::new_v4().simple()
    );
    Some(format!("{msg}|{}", signature(key, &msg)))
}

async fn validate(
    client: &Client,
    url: &str,
    id: &str,
    key: &hmac::Key,
    proof: &Proof,
) -> Result<Value, Problem> {
    let signature = signature(key, &proof.lot_number);
    let mut response = client
        .post(url)
        .query(&[("captcha_id", id)])
        .form(&[
            ("lot_number", &proof.lot_number),
            ("captcha_output", &proof.captcha_output),
            ("pass_token", &proof.pass_token),
            ("gen_time", &proof.gen_time),
            ("sign_token", &signature),
        ])
        .send()
        .await
        .map_err(|_| UNAVAILABLE)?;
    if response.status() != StatusCode::OK {
        return Err(UNAVAILABLE);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
        if bytes.len() + chunk.len() > 65536 {
            return Err(UNAVAILABLE);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)
}

// Risk flags can be returned at the top level or under captcha_args.
// Unknown and missing values never mean "low risk".
fn require_clear(result: &Value, flag: &str) -> Result<(), Problem> {
    let mut present = false;
    for value in [result.get(flag), result["captcha_args"].get(flag)]
        .into_iter()
        .flatten()
    {
        present = true;
        if value == 1 || value == "1" {
            return Err(INVALID);
        }
        if value != 0 && value != "0" {
            return Err(WRONG_MODE);
        }
    }
    if !present {
        return Err(WRONG_MODE);
    }
    Ok(())
}

fn assess(result: &Value, mode: Mode, check_ip: bool, lot: &str) -> Result<(), Problem> {
    // Successful validate responses may omit status. In that case the
    // documented verdict must carry the same lot in captcha_args.
    if result.get("status").is_some_and(|s| s != "success") {
        return Err(UNAVAILABLE);
    }
    if result["result"] != "success" {
        return Err(INVALID);
    }
    let args = &result["captcha_args"];
    if (result.get("status").is_none() && args["lot_number"] != lot)
        || args.get("lot_number").is_some_and(|n| n != lot)
    {
        return Err(INVALID);
    }
    match mode {
        Mode::Slide if args["used_type"] != "slide" => return Err(WRONG_MODE),
        Mode::Invisible => {
            if args
                .get("used_type")
                .is_some_and(|t| t != "ai" && t != "invisible")
            {
                return Err(WRONG_MODE);
            }
            require_clear(result, "model_probability")?;
            require_clear(result, "web_simulator")?;
            if check_ip {
                require_clear(result, "ip_overtime")?;
            }
        }
        _ => {}
    }
    Ok(())
}

impl Api {
    pub(super) async fn validate_captcha(
        &self,
        settings: &Settings,
        mode: Mode,
        proof: Proof,
        upload_hash: Option<[u8; 32]>,
    ) -> Result<(), Problem> {
        if !proof.valid(chrono::Utc::now().timestamp()) {
            return Err(INVALID);
        }
        let (slot, profile) = settings.binding(mode)?;
        let key = profile.signing_key(self.geetest.key.as_ref().ok_or(CONFIGURATION)?, slot)?;
        let result = validate(
            &self.geetest.client,
            VALIDATE,
            &profile.captcha_id,
            &key,
            &proof,
        )
        .await?;
        // The same ID can serve both invisible and smart scenes. Never
        // accept a one-click verdict under weaker rules in a different scene.
        let method = if mode == Mode::Smart
            && settings.enabled
            && settings
                .policy
                .scenes
                .values()
                .any(|m| *m == Some(Mode::Invisible))
            && result["captcha_args"]
                .get("used_type")
                .is_none_or(|t| t == "ai" || t == "invisible")
        {
            Mode::Invisible
        } else {
            mode
        };
        assess(&result, method, settings.policy.check_ip, &proof.lot_number)?;
        let digest = pg::identity::digest(&proof.lot_number);
        let mut conn = self.runtime.pg().acquire().await?;
        let accepted = sqlx::query(include_str!("../../../queries/geetest_receipt.sql"))
            .bind(digest.as_slice())
            .bind(settings.revision)
            .bind(upload_hash.as_ref().map(|hash| hash.as_slice()))
            .execute(&mut *conn)
            .await
            .map_err(pg::Error::from)?;
        if accepted.rows_affected() != 1 {
            return Err(INVALID);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_method_is_fresh_and_bound_to_type() {
        let key = hmac::Key::new(hmac::HMAC_SHA256, b"secret");
        assert!(risk_type(&key, Mode::Smart).is_none());
        for (mode, kind) in [(Mode::Slide, "slide"), (Mode::Invisible, "ai")] {
            let payload = risk_type(&key, mode).unwrap();
            let (msg, sign) = payload.rsplit_once('|').unwrap();
            assert!(msg.starts_with(&format!("{kind}|")));
            assert_eq!(sign, signature(&key, msg));
            assert_ne!(payload, risk_type(&key, mode).unwrap());
        }
    }
    #[test]
    fn signs_lot_and_limits_proof_lifetime() {
        let key = hmac::Key::new(hmac::HMAC_SHA256, b"secret");
        assert_eq!(
            signature(&key, "1234"),
            "55124a287e8ddc58a97eb3eea634a4d3185428d552de1a2b5bd49511355ababa"
        );
        let p = Proof {
            lot_number: "abc".into(),
            captcha_output: "o".into(),
            pass_token: "t".into(),
            gen_time: "1700000000".into(),
        };
        assert!(p.valid(1700000010));
        assert!(!p.valid(1700000901));
        assert!(!p.valid(1699999000));
    }
    #[test]
    fn checks_verdict_type_and_invisible_flags() {
        let mut result = json!({"status":"success","result":"success","captcha_args":{"lot_number":"abc","used_type":"slide"}});
        assert!(assess(&result, Mode::Slide, false, "abc").is_ok());
        assert!(assess(&result, Mode::Smart, false, "abc").is_ok());
        assert!(assess(&result, Mode::Smart, false, "another").is_err());
        assert!(assess(&result, Mode::Invisible, false, "abc").is_err());
        result["captcha_args"]["used_type"] = json!("ai");
        assert!(assess(&result, Mode::Slide, false, "abc").is_err());
        result["model_probability"] = json!(0);
        result["captcha_args"]["web_simulator"] = json!("0");
        assert!(assess(&result, Mode::Invisible, false, "abc").is_ok());
        assert!(assess(&result, Mode::Invisible, true, "abc").is_err());
        result["ip_overtime"] = json!(0);
        assert!(assess(&result, Mode::Invisible, true, "abc").is_ok());
        for flag in ["model_probability", "web_simulator", "ip_overtime"] {
            for bad in [json!(1), json!("1"), json!(null), json!("unknown")] {
                let mut risky = result.clone();
                risky[flag] = bad;
                assert!(assess(&risky, Mode::Invisible, true, "abc").is_err());
            }
        }
        result["result"] = json!("fail");
        assert!(assess(&result, Mode::Smart, false, "abc").is_err());
        assert!(assess(&json!({"result":"success"}), Mode::Smart, false, "abc").is_err());
        let documented =
            json!({"result":"success","captcha_args":{"lot_number":"abc","used_type":"slide"}});
        assert!(assess(&documented, Mode::Slide, false, "abc").is_ok());
        assert!(assess(&documented, Mode::Slide, false, "wrong").is_err());
        assert!(
            assess(
                &json!({"result":"success","status":"error","captcha_args":{"lot_number":"abc"}}),
                Mode::Smart,
                false,
                "abc"
            )
            .is_err()
        );
    }
    #[tokio::test]
    async fn validation_sends_only_form_proof_and_signature() {
        use axum::{Form, extract::Query, routing::post};
        let app = axum::Router::new().route(
            "/validate",
            post(
                |Query(q): Query<BTreeMap<String, String>>,
                 Form(f): Form<BTreeMap<String, String>>| async move {
                    assert_eq!(q["captcha_id"], "demo");
                    assert_eq!(f.len(), 5);
                    assert_eq!(f["captcha_output"], "a+b=c&d");
                    assert_eq!(
                        f["sign_token"],
                        "55124a287e8ddc58a97eb3eea634a4d3185428d552de1a2b5bd49511355ababa"
                    );
                    axum::Json(json!({"status":"success","result":"success"}))
                },
            ),
        );
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/validate", tcp.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(tcp, app).await.unwrap() });
        let p = Proof {
            lot_number: "1234".into(),
            captcha_output: "a+b=c&d".into(),
            pass_token: "t".into(),
            gen_time: "1700000000".into(),
        };
        let key = hmac::Key::new(hmac::HMAC_SHA256, b"secret");
        let client = Client::builder()
            .no_proxy()
            .timeout(TIMEOUT)
            .build()
            .unwrap();
        let reply = validate(&client, &url, "demo", &key, &p).await.unwrap();
        assert!(assess(&reply, Mode::Smart, false, "1234").is_ok());
        task.abort();
    }
}
