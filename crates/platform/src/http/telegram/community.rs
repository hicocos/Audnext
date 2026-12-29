//! Admission to the bot, and continued access for a bound reader. Telegram
//! usernames are resolved to a stable chat ID before they become a policy.
mod admin;
mod state;

use super::{
    cards::{self, Buttons},
    commands::Input,
    *,
};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::Serialize;

pub(super) use admin::{check, save, validate_active};
pub(super) use state::{Effect, Observation, apply, reset};

pub(super) const CHANNEL: i16 = 1;
pub(super) const GROUP: i16 = 2;
pub(crate) const QUERY_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Room {
    pub enabled: bool,
    pub chat_id: i64,
    pub title: String,
    pub label: String,
    pub url: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Policy {
    pub prompt: String,
    pub channel: Option<Room>,
    pub group: Option<Room>,
    pub delete_after_days: Option<i32>,
    #[serde(default)]
    pub grace_hours: i32,
    pub notify: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            prompt: "请先加入下方所有必选社群，再回来检查加入状态。".into(),
            channel: None,
            group: None,
            delete_after_days: None,
            grace_hours: 0,
            notify: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Check {
    pub missing: i16,
    pub unknown: i16,
    pub retry_after: Option<u32>,
}

impl Check {
    pub fn passed(self) -> bool {
        self.missing == 0 && self.unknown == 0
    }
    pub fn require(self) -> Result<(), Problem> {
        if self.unknown != 0 {
            Err(Problem::Domain(
                StatusCode::SERVICE_UNAVAILABLE,
                "TELEGRAM_COMMUNITY_UNAVAILABLE",
                "暂时无法向 Telegram 确认加入状态，请稍后重试。",
            ))
        } else if self.missing != 0 {
            Err(pg::Error::TelegramCommunity.into())
        } else {
            Ok(())
        }
    }
}

// Do not turn a malformed response, missing permissions or a transport error
// into a departure. Restricted members can still belong to a supergroup.
pub(super) fn joined(member: &Value) -> Option<bool> {
    match member["status"].as_str()? {
        "creator" | "administrator" | "member" => Some(true),
        "restricted" => member["is_member"].as_bool(),
        "left" | "kicked" => Some(false),
        _ => None,
    }
}

async fn member(client: &Client, token: &str, room: i64, peer: i64) -> Result<Value, Failure> {
    let data = client
        .request(
            token,
            "getChatMember",
            json!({"chat_id":room,"user_id":peer}),
        )
        .await?;
    if data["user"]["id"].as_i64() != Some(peer) {
        return Err(Failure::new("response"));
    }
    Ok(data)
}

async fn require_admin(client: &Client, token: &str, room: i64, bot: i64) -> Result<(), Failure> {
    let data = member(client, token, room, bot).await?;
    if data["user"]["is_bot"] != true
        || !matches!(data["status"].as_str(), Some("administrator" | "creator"))
    {
        return Err(Failure::new("not_admin"));
    }
    Ok(())
}

// Only the bot's own permissions are common to simultaneous checks. Each
// reader still gets a live lookup in every room, including on a recheck.
type AdminCheck = tokio::sync::OnceCell<Result<(), Failure>>;

#[derive(Default)]
pub(super) struct AdminChecks {
    channel: AdminCheck,
    group: AdminCheck,
}

async fn inspect(
    client: &Client,
    token: &str,
    bot: i64,
    peer: i64,
    target: Option<&Room>,
    bit: i16,
    admin: &AdminCheck,
) -> Check {
    let Some(room) = target.filter(|r| r.enabled) else {
        return Check::default();
    };
    let query = async {
        let (_, data) = tokio::try_join!(
            async {
                *admin
                    .get_or_init(|| require_admin(client, token, room.chat_id, bot))
                    .await
            },
            member(client, token, room.chat_id, peer)
        )?;
        if data["user"]["is_bot"] != false {
            return Err(Failure::new("response"));
        }
        joined(&data).ok_or(Failure::new("response"))
    };
    match tokio::time::timeout(QUERY_TIMEOUT, query).await {
        Ok(Ok(is_member)) => Check {
            missing: if is_member { 0 } else { bit },
            ..Check::default()
        },
        result => Check {
            unknown: bit,
            retry_after: result
                .ok()
                .and_then(Result::err)
                .and_then(|f| f.retry_after),
            ..Check::default()
        },
    }
}

impl Policy {
    pub fn ids(&self) -> [Option<i64>; 2] {
        [self.channel.as_ref(), self.group.as_ref()]
            .map(|slot| slot.filter(|r| r.enabled).map(|r| r.chat_id))
    }

    pub fn active(&self) -> bool {
        self.ids().iter().any(Option::is_some)
    }
    pub fn mask(&self) -> i16 {
        let [ch, g] = self.ids();
        i16::from(ch.is_some()) * CHANNEL + i16::from(g.is_some()) * GROUP
    }
    pub async fn verify(&self, client: &Client, token: &str, bot: i64, peer: i64) -> Check {
        self.verify_with(client, token, bot, peer, &AdminChecks::default())
            .await
    }

    pub(super) async fn verify_with(
        &self,
        client: &Client,
        token: &str,
        bot: i64,
        peer: i64,
        admin: &AdminChecks,
    ) -> Check {
        let (ch, g) = tokio::join!(
            inspect(
                client,
                token,
                bot,
                peer,
                self.channel.as_ref(),
                CHANNEL,
                &admin.channel
            ),
            inspect(
                client,
                token,
                bot,
                peer,
                self.group.as_ref(),
                GROUP,
                &admin.group
            ),
        );
        Check {
            missing: ch.missing | g.missing,
            unknown: ch.unknown | g.unknown,
            retry_after: ch.retry_after.max(g.retry_after),
        }
    }

    pub fn card(
        &self,
        buttons: &Buttons<'_>,
        check: Check,
        input: Input<'_>,
        effect: &Effect,
    ) -> Value {
        let mut text = self.prompt.clone();
        if let Some(until) = effect.grace_until {
            text.push_str(&format!("\n\n机器人自助已暂停，网站暂可使用。请在 {}（北京时间）前重新加入，逾期复查仍未加入将冻结网站账号。",menu::local_time(until)));
        } else if effect.missing != 0 {
            text.push_str("\n\n网站账号已冻结。重新加入并通过检查后，用原账号重新登录即可恢复。");
            if let Some(when) = effect.deadline {
                text.push_str(&format!(
                    "\n请在 {}（北京时间）前恢复，逾期仍未加入将删除账号和个人数据。",
                    menu::local_time(when)
                ));
            }
        }
        let mut rows = vec![];
        text.push('\n');
        for (entry, kind, bit) in [
            (&self.channel, "频道", CHANNEL),
            (&self.group, "群组", GROUP),
        ] {
            let Some(room) = entry.as_ref().filter(|r| r.enabled) else {
                continue;
            };
            let state = if check.unknown & bit != 0 {
                "暂无法核验"
            } else if check.missing & bit != 0 {
                "待加入"
            } else {
                "已加入"
            };
            text.push_str(&format!("\n{kind} · {}  {state}", room.title));
            if (check.unknown | check.missing) & bit != 0 {
                rows.push(vec![cards::link(&room.label, room.url.clone())]);
            }
        }
        text.push_str(if check.unknown != 0 {
            "\n\n暂时无法确认加入状态，请稍后重试。若持续失败，请联系站点管理员。"
        } else {
            "\n\n如需审核，请等管理员批准后再检查。"
        });
        let invite;
        let retry = match input {
            Input::Invitation(code) => {
                invite = format!("join:invite:{code}");
                &invite
            }
            Input::Register | Input::Callback("register") => "join:register",
            Input::Bind | Input::Callback("bind") => "join:bind",
            _ => "join:home",
        };
        rows.push(vec![buttons.action("我已加入，重新检查", retry)]);
        cards::card(text, rows)
    }
}
