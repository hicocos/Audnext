//! Do not propagate reqwest errors, URLs, input bodies or Telegram descriptions:
//! the token forms part of the URL and the response may echo private data.
use super::*;
use axum::http::StatusCode;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(6);
const LONG_POLL: u64 = 6;
const MAX_RESPONSE: usize = 1024 * 1024;

pub(super) struct Client {
    http: reqwest::Client,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Failure {
    pub code: &'static str,
    pub retry_after: Option<u32>,
}

impl Failure {
    pub const fn new(code: &'static str) -> Self {
        Self {
            code,
            retry_after: None,
        }
    }

    fn from_http(err: reqwest::Error) -> Self {
        Self::new(if err.is_timeout() {
            "timeout"
        } else {
            "network"
        })
    }

    fn response(status: u16, body: &Value) -> Self {
        let description = body["description"].as_str().unwrap_or("");
        match status {
            401 | 404 => Self::new("token"),
            403 => Self::new("blocked"),
            409 => Self::new("conflict"),
            429 => Self {
                code: "limited",
                retry_after: Some(
                    body["parameters"]["retry_after"]
                        .as_u64()
                        .unwrap_or(30)
                        .clamp(1, 86400) as u32,
                ),
            },
            400 if description.contains("BUTTON_TYPE_INVALID")
                || description.contains("BUTTON_STYLE_INVALID")
                || description.contains("BUTTON_URL_INVALID")
                || description.contains("inline keyboard button URL")
                || description.contains("Web App URL") =>
            {
                Self::new("button")
            }
            400 if description.contains("chat not found") => Self::new("chat"),
            400 if description.contains("message is not modified") => Self::new("unchanged"),
            400 if description.contains("message to edit not found")
                || description.contains("message can't be edited") =>
            {
                Self::new("message_gone")
            }
            500..=599 => Self::new("upstream"),
            _ => Self::new("rejected"),
        }
    }

    pub fn problem(self) -> Problem {
        use StatusCode as S;
        let (status, code, message) = match self.code {
            "token" => (
                S::UNPROCESSABLE_ENTITY,
                "TELEGRAM_TOKEN",
                "机器人令牌无效或已撤销，请在 BotFather 核对",
            ),
            "webhook" => (
                S::CONFLICT,
                "TELEGRAM_WEBHOOK",
                "这个机器人已接入 Webhook，请先在原服务解除，或换一个机器人",
            ),
            "conflict" => (
                S::CONFLICT,
                "TELEGRAM_CONFLICT",
                "其他服务正在接收该机器人的消息，请先停止冲突的服务",
            ),
            "blocked" => (
                S::UNPROCESSABLE_ENTITY,
                "TELEGRAM_BLOCKED",
                "机器人无法发送私信，请先解除对机器人的屏蔽",
            ),
            "chat" => (
                S::UNPROCESSABLE_ENTITY,
                "TELEGRAM_CHAT",
                "找不到私聊，请重新打开机器人发送 /start",
            ),
            "timeout" => (
                S::GATEWAY_TIMEOUT,
                "TELEGRAM_TIMEOUT",
                "Telegram 响应超时，请检查服务器网络",
            ),
            "limited" => return Problem::Quota("telegram_rate", 1, self.retry_after.unwrap_or(30)),
            "network" | "upstream" => (
                S::BAD_GATEWAY,
                "TELEGRAM_NETWORK",
                "无法连接 Telegram，请检查服务端网络和 TLS 证书",
            ),
            _ => (
                S::BAD_GATEWAY,
                "TELEGRAM_REJECTED",
                "Telegram 未接受请求，请检查机器人设置",
            ),
        };
        Problem::Domain(status, code, message)
    }
}

#[derive(Deserialize)]
pub(super) struct Identity {
    pub id: i64,
    pub username: String,
    is_bot: bool,
}

impl Client {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .https_only(true)
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(3))
                .retry(reqwest::retry::never())
                .build()?,
        })
    }

    fn post(&self, token: &str, method: &'static str) -> reqwest::RequestBuilder {
        let base = "https://api.telegram.org";
        self.http
            .post(format!("{base}/bot{token}/{method}"))
            .timeout(if method == "getUpdates" {
                REQUEST_TIMEOUT + Duration::from_secs(LONG_POLL)
            } else {
                REQUEST_TIMEOUT
            })
    }

    pub(super) async fn request(
        &self,
        token: &str,
        method: &'static str,
        payload: Value,
    ) -> Result<Value, Failure> {
        let request = self
            .post(token, method)
            .header("content-type", "application/json")
            .body(payload.to_string());
        Self::execute(request).await
    }

    async fn execute(request: reqwest::RequestBuilder) -> Result<Value, Failure> {
        let mut response = request.send().await.map_err(Failure::from_http)?;
        let status = response.status().as_u16();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(Failure::from_http)? {
            if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE {
                return Err(Failure::new("response"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let mut value: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        if status == 200 && value["ok"] == true && value.get("result").is_some() {
            Ok(value["result"].take())
        } else {
            Err(Failure::response(status, &value))
        }
    }

    pub async fn verify(&self, token: &str) -> Result<Identity, Failure> {
        let id = token_id(token).ok_or(Failure::new("token"))?;
        let me: Identity = serde_json::from_value(self.request(token, "getMe", json!({})).await?)
            .map_err(|_| Failure::new("response"))?;
        if !me.is_bot
            || me.id != id
            || !(1..=64).contains(&me.username.len())
            || !me
                .username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(Failure::new("response"));
        }
        let hook = self.request(token, "getWebhookInfo", json!({})).await?;
        match hook["url"].as_str() {
            Some("") => Ok(me),
            Some(_) => Err(Failure::new("webhook")),
            None => Err(Failure::new("response")),
        }
    }

    pub async fn updates(
        &self,
        token: &str,
        offset: Option<i64>,
        community: bool,
        backlog: bool,
    ) -> Result<Vec<Value>, Failure> {
        let mut body = json!({
            "limit": 8, "timeout": LONG_POLL, "allowed_updates": ["message","callback_query"]
        });
        if community {
            body["allowed_updates"] = json!(["message", "callback_query", "chat_member"]);
        }
        if backlog {
            body["timeout"] = json!(1);
        }
        if let Some(offset) = offset {
            body["offset"] = json!(offset);
        }
        let result = self.request(token, "getUpdates", body).await?;
        match result {
            Value::Array(items) => Ok(items),
            _ => Err(Failure::new("response")),
        }
    }

    pub async fn answer(
        &self,
        token: &str,
        id: &str,
        message: Option<&str>,
    ) -> Result<(), Failure> {
        let mut body = json!({"callback_query_id":id});
        if let Some(message) = message {
            body["text"] = json!(message);
        }
        self.request(token, "answerCallbackQuery", body)
            .await
            .map(|_| ())
    }

    pub async fn deliver(
        &self,
        token: &str,
        chat: i64,
        edit: Option<i64>,
        mut body: Value,
        menu: &menu::Menu,
    ) -> Result<(), Failure> {
        body["chat_id"] = json!(chat);
        let photo = body.as_object_mut().and_then(|obj| obj.remove("photo"));
        if let Some(photo) = photo.filter(|_| {
            edit.is_none()
                && body["text"]
                    .as_str()
                    .is_some_and(|s| s.encode_utf16().count() <= 1024)
        }) {
            let mut picture = json!({"photo":photo,"caption":body["text"],"chat_id":chat,
                "reply_markup":body["reply_markup"],"protect_content":true});
            loop {
                match self.request(token, "sendPhoto", picture.clone()).await {
                    Ok(_) => return Ok(()),
                    Err(err) if err.code == "button" && plain_buttons(&mut picture, menu) => (),
                    // A definitive image rejection is safe to retry as text.
                    Err(err) if matches!(err.code, "rejected" | "button") => break,
                    Err(err) => return Err(err),
                }
            }
        }
        body["link_preview_options"] = json!({"is_disabled":true});
        if let Some(message) = edit {
            body["message_id"] = json!(message);
        }
        loop {
            let editing = body.get("message_id").is_some();
            let method = if editing {
                "editMessageText"
            } else {
                body["protect_content"] = json!(true);
                "sendMessage"
            };
            match self.request(token, method, body.clone()).await {
                Ok(_) => return Ok(()),
                Err(err) if err.code == "unchanged" && editing => return Ok(()),
                Err(err) if err.code == "message_gone" && editing => {
                    body.as_object_mut().ok_or(err)?.remove("message_id");
                }
                // Only retry a definitive rejection. Keep the browser link and
                // visible code when the API rejects an optional button type.
                Err(err) if err.code == "button" && plain_buttons(&mut body, menu) => (),
                Err(err) => return Err(err),
            }
        }
    }

    pub async fn menu(
        &self,
        token: &str,
        chat: i64,
        menu: &menu::Menu,
        audience: ChatMenu,
    ) -> Result<(), Failure> {
        let commands = audience.commands(menu);
        self.request(
            token,
            "setMyCommands",
            json!({
                "scope":{"type":"chat","chat_id":chat},"commands":commands
            }),
        )
        .await
        .map(|_| ())
    }
}

/// Commands are scoped to a private chat, never published as global defaults.
/// Authorization is checked again when a command is actually received.
#[derive(Clone, Copy)]
pub(super) enum ChatMenu {
    Guest,
    Member,
    Operator,
}

impl ChatMenu {
    pub(super) fn commands(self, menu: &menu::Menu) -> Vec<Value> {
        let s = &menu.services;
        let mut commands = vec![json!({"command":"start","description":"返回首页"})];
        let mut add = |enabled: bool, command: &str, description: &str| {
            if enabled {
                commands.push(json!({"command":command,"description":description}));
            }
        };
        match self {
            Self::Member => {
                use menu::Feature;
                add(menu.on(Feature::Account), "me", "我的账号");
                add(menu.on(Feature::Checkin), "checkin", "每日签到");
                add(s.search, "search", "搜索有声书");
                add(s.recent, "recent", "最近收听");
                add(s.library, "library", "我的书库");
                add(s.requests, "request", "求有声书");
                add(s.requests, "requests", "我的工单");
                add(s.points, "points", "我的积分");
                add(menu.on(Feature::Renew), "redeem_points", "积分续期");
                add(s.vouchers, "renew", "使用续期码");
                add(s.referrals, "referral", "好友邀请");
                add(s.leaderboard, "leaderboard", "匿名积分榜");
                add(s.password_reset, "reset_password", "重置登录密码");
            }
            Self::Guest => {
                add(true, "bind", "绑定已有账号");
                add(menu.on(menu::Feature::Register), "register", "创建账户");
            }
            Self::Operator => {
                add(s.ticket_admin && s.requests, "admin", "工单管理");
                add(s.ticket_admin && s.requests, "admin_requests", "待处理工单");
            }
        }
        add(true, "help", "使用帮助");
        add(true, "cancel", "取消当前操作");
        commands
    }
}

fn plain_buttons(body: &mut Value, menu: &menu::Menu) -> bool {
    let Some(rows) = body
        .pointer_mut("/reply_markup/inline_keyboard")
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    let mut removed = false;
    rows.retain_mut(|row| {
        let Some(buttons) = row.as_array_mut() else {
            return false;
        };
        for button in buttons.iter_mut() {
            if let Some(obj) = button.as_object_mut() {
                removed |= obj.remove("style").is_some();
            }
        }
        let before = buttons.len();
        buttons.retain(|button| {
            button.get("web_app").is_none()
                && button.get("copy_text").is_none()
                && !button
                    .get("url")
                    .and_then(Value::as_str)
                    .is_some_and(|url| menu.custom_link(url))
        });
        removed |= buttons.len() != before;
        !buttons.is_empty()
    });
    removed
}
