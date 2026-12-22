//! Private chat state only. A draft never creates an account or spends an
//! invitation. The website accepts it at registration, login or authenticated binding.
use super::{
    cards::{self, Buttons},
    *,
};
use crate::http::accounts::{invites::digest, reject_han};
use pg::{
    accounts::{
        self,
        invites::{self, JoinError},
    },
    identity,
};
use sqlx::PgConnection;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Input<'a> {
    Start,
    Register,
    Bind,
    Cancel,
    Text(&'a str),
    Pair(&'a str),
    Invitation(&'a str),
    Command(&'static str, &'a str),
    Callback(&'a str),
}

pub(super) fn parse<'a>(raw: &'a str, username: &str) -> Option<Input<'a>> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().count() > 2048 || raw.contains('\0') {
        return None;
    }
    let Some(command) = raw.strip_prefix('/') else {
        return Some(match raw {
            "注册"
            | "注册新账号"
            | "👑 创建账户"
            | "创建账户"
            | "🎟️ 使用注册码"
            | "🎟 使用注册码"
            | "使用注册码" => Input::Register,
            "🏠 用户首页" | "用户首页" | "用户面板" | "👤 用户面板" | "首页" | "返回首页" => {
                Input::Start
            }
            "❓ 使用帮助" | "使用帮助" | "帮助" => Input::Command("help", ""),
            "🎯 签到" | "🎯 每日签到" | "每日签到" | "签到" => {
                Input::Command("checkin", "")
            }
            "💎 我的积分" | "我的积分" => Input::Command("points", ""),
            "🎧 最近收听" | "最近收听" => Input::Command("recent", ""),
            "📚 媒体库" | "媒体库" | "我的书库" => Input::Command("library", ""),
            "搜索有声书" | "🔍 搜索有声书" | "搜书" => Input::Command("search", ""),
            "📮 有声书工单" | "有声书工单" | "📮 求书工单" | "求书工单" | "我的工单" => {
                Input::Command("tickets", "")
            }
            "求有声书" | "求书" => Input::Command("request", ""),
            "🎁 邀请好友" | "邀请好友" => Input::Command("referral", ""),
            "🌐 网页控制台" | "网页控制台" => Input::Command("web", ""),
            "⭕ 换绑TG" | "换绑TG" => Input::Command("rebind", ""),
            "🔍 绑定TG" | "🔍 绑定 TG" | "🔗 绑定已有账号" | "绑定TG" => {
                Input::Bind
            }
            code if code.starts_with("TG-") => Input::Pair(code),
            "绑定" | "绑定已有账号" => Input::Bind,
            "退订" | "退订提醒" => Input::Command("unsubscribe", ""),
            "退订通知" => Input::Command("news_off", ""),
            "退出排行榜" | "退出积分榜" => Input::Command("board_off", ""),
            "关闭自动续期" => Input::Command("auto_off", ""),
            "取消" => Input::Cancel,
            _ => Input::Text(raw),
        });
    };
    let (name, arg) = command
        .split_once(char::is_whitespace)
        .unwrap_or((command, ""));
    let name = if let Some((name, bot)) = name.split_once('@') {
        if !bot.eq_ignore_ascii_case(username) {
            return None;
        }
        name
    } else {
        name
    };
    Some(match (name.to_ascii_lowercase().as_str(), arg.trim()) {
        ("start", "register") | ("register", _) => Input::Register,
        ("start", value)
            if value.starts_with("invite_")
                && value.len() == 19
                && identity::short_invitation_digest(&value[7..]).is_some() =>
        {
            Input::Invitation(&value[7..])
        }
        ("start", "bind") | ("bind", "") => Input::Bind,
        ("start", value) if value.starts_with("bind_") => Input::Pair(&value[5..]),
        ("bind", code) => Input::Pair(code),
        ("cancel", _) => Input::Cancel,
        ("start", _) => Input::Start,
        ("me", _) => Input::Command("account", ""),
        ("checkin", _) => Input::Command("checkin", ""),
        ("help", _) => Input::Command("help", ""),
        ("reset_password", _) => Input::Command("reset", ""),
        ("library", _) => Input::Command("library", ""),
        ("recent", _) => Input::Command("recent", ""),
        ("search", term) => Input::Command("search", term),
        ("points", _) => Input::Command("points", ""),
        ("renew", code) => Input::Command("voucher", code),
        ("redeem_points", _) => Input::Command("renew", ""),
        ("referral", _) => Input::Command("referral", ""),
        ("leaderboard", _) => Input::Command("board", ""),
        ("requests", _) => Input::Command("tickets", ""),
        ("request", text) => Input::Command("request", text),
        ("admin", _) => Input::Command("admin", ""),
        ("admin_requests", _) => Input::Command("queue", ""),
        ("unsubscribe", _) => Input::Command("unsubscribe", ""),
        _ => Input::Command("unknown", ""),
    })
}

fn invite_value(raw: &str, origin: &str) -> Option<String> {
    if !raw.contains("://") {
        return Some(raw.to_owned());
    }
    let path = raw.strip_prefix(origin)?;
    let fragment = path
        .strip_prefix("/app/#")
        .or_else(|| path.strip_prefix("/app#"))?;
    let mut fields = url::form_urlencoded::parse(fragment.as_bytes());
    let (key, value) = fields.next()?;
    (key == "invite" && fields.next().is_none()).then(|| value.into_owned())
}

const NAME: &str =
    "创建账户 · 输入用户名\n\n请输入网站用户名（6 至 128 个字符，不能含中文）。请勿发送密码。";
const INVITE: &str =
    "创建账户 · 验证邀请\n\n请发送本站邀请码或邀请链接。还没有邀请码？请先向管理员索取。";

#[derive(sqlx::FromRow)]
struct Flow {
    flow_id: Uuid,
    stage: String,
    user_id: Option<Uuid>,
}

impl Buttons<'_> {
    async fn reset(&self, conn: &mut PgConnection) -> Result<(), pg::Error> {
        sqlx::query(
            "DELETE FROM telegram_registrations WHERE bot_id=$1 AND chat_id=$2 AND user_id IS NULL",
        )
        .bind(self.binding.bot)
        .bind(self.binding.chat)
        .execute(conn)
        .await?;
        Ok(())
    }

    async fn start(
        &self,
        conn: &mut PgConnection,
        stage: &str,
        code: Option<&[u8]>,
    ) -> Result<Uuid, pg::Error> {
        self.reset(conn).await?;
        Ok(sqlx::query_scalar(
            "INSERT INTO telegram_registrations(bot_id,chat_id,stage,code_hash,expires_at)
             VALUES ($1,$2,$3,$4,now()+CASE WHEN $3='bind' THEN interval '10 minutes' ELSE interval '15 minutes' END)
             RETURNING flow_id"
        ).bind(self.binding.bot).bind(self.binding.chat).bind(stage).bind(code).fetch_one(conn).await?)
    }

    // Called under the poller's revision lock. Nobody can finish an enrollment
    // between checking a chat and replacing its unfinished draft.
    pub async fn respond(
        &mut self,
        conn: &mut PgConnection,
        origin: &str,
        input: Input<'_>,
        menu: &menu::Menu,
    ) -> Result<Value, pg::Error> {
        let flow: Option<Flow> = sqlx::query_as(
            "SELECT flow_id,stage,user_id FROM telegram_registrations
             WHERE bot_id=$1 AND chat_id=$2 AND (user_id IS NOT NULL OR expires_at>now())",
        )
        .bind(self.binding.bot)
        .bind(self.binding.chat)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(row) = &flow
            && let Some(user) = row.user_id
        {
            return self
                .member(conn, origin, input, menu, user, row.flow_id)
                .await;
        }
        let site = accounts::rules(conn).await?;
        let open = site.registration != "closed" && !site.maintenance;
        let home = |text: &str| menu.guest(self, &site, Some(text));
        let action = match input {
            Input::Callback(raw) => Input::Callback(self.decode(raw).unwrap_or("expired")),
            other => other,
        };
        let action = match action {
            Input::Callback("help") if menu.on(menu::Feature::Help) => {
                return Ok(cards::card(
                    menu.help(&site),
                    vec![vec![self.action("返回菜单", "home")]],
                ));
            }
            Input::Callback("home") => Input::Start,
            Input::Callback("bind") => Input::Bind,
            Input::Callback("register") => Input::Register,
            Input::Callback(data) => {
                let selected = data.split_once(':').and_then(|(action, id)| {
                    let id = Uuid::parse_str(id).ok()?;
                    (id == flow.as_ref()?.flow_id).then_some(action)
                });
                match selected {
                    Some("cancel") => Input::Cancel,
                    Some("again") => Input::Register,
                    _ => return Ok(home("这个按钮已失效，请使用最新消息。")),
                }
            }
            other => other,
        };
        let text = match action {
            Input::Start => {
                // Visiting home leaves the current text input. Keep an already
                // issued login code or browser ticket until expiry or cancellation.
                if flow
                    .as_ref()
                    .is_some_and(|f| matches!(f.stage.as_str(), "invite" | "username"))
                {
                    self.reset(conn).await?;
                }
                return Ok(menu.guest(self, &site, None));
            }
            Input::Pair(code) => {
                return self.pair_reader(conn, origin, code, menu, &site).await;
            }
            Input::Command("help", _) => {
                let help = if menu.on(menu::Feature::Help) {
                    menu.help(&site)
                } else {
                    site.name.clone()
                };
                return Ok(home(&format!(
                    "{help}\n\n已有账号请获取绑定码，在网站绑定页完成绑定，无需退出登录。新账号按站点规则注册。发送 /cancel 退出当前步骤。"
                )));
            }
            Input::Command("web" | "rebind", _) => {
                return Ok(cards::card(
                    "已有网站账号可直接打开绑定页，使用网站密码和本人获取的绑定码完成绑定。",
                    vec![
                        vec![cards::link("前往绑定页", format!("{origin}/app/#tg-bind"))],
                        vec![self.action("返回首页", "home")],
                    ],
                ));
            }
            Input::Command(_, _) => {
                return Ok(home("请先绑定已有账号或创建账户。发送 /help 查看帮助。"));
            }
            Input::Cancel => {
                self.reset(conn).await?;
                return Ok(home("已取消，原链接和绑定码已失效。"));
            }
            Input::Bind => {
                let code = identity::invitation_code(&self.key.signing, Uuid::new_v4());
                let hash = handoff::code_digest(&code).ok_or(pg::Error::Schema)?;
                let id = self.start(conn, "bind", Some(&hash)).await?;
                return Ok(self.binding_code(origin, id, &code));
            }
            Input::Text(text) | Input::Invitation(text) => Some(text),
            Input::Register => None,
            Input::Callback(_) => unreachable!(),
        };
        if !open {
            return Ok(home("本站暂时关闭注册。"));
        }
        if !menu.on(menu::Feature::Register) {
            return Ok(home(
                "私聊注册已关闭，请获取绑定码后到网站绑定已有账号或注册新账号。",
            ));
        }
        // Never let a chat replace a configured website challenge.
        let challenge:bool=sqlx::query_scalar(
            "SELECT enabled AND policy->'scenes'->>'invite' IS NOT NULL FROM geetest_settings WHERE singleton"
        ).fetch_one(&mut *conn).await?;
        let need_invite = site.registration == "invite" && !challenge;
        let Some(raw) = text else {
            let stage = if need_invite { "invite" } else { "username" };
            let id = self.start(conn, stage, None).await?;
            return Ok(self.prompt(if need_invite { INVITE } else { NAME }, id));
        };
        // Deep links enter the ordinary invite-validation stage. If an
        // invite challenge is enabled, defer validation to the web form.
        let flow = if matches!(action, Input::Invitation(_)) {
            Some(Flow {
                flow_id: self.start(conn, "invite", None).await?,
                stage: "invite".into(),
                user_id: None,
            })
        } else {
            flow
        };
        let Some(row) = flow else {
            return Ok(home("请选择注册或绑定。请勿在聊天中发送密码。"));
        };
        let id = row.flow_id;
        match row.stage.as_str() {
            "invite" if challenge => {
                sqlx::query("UPDATE telegram_registrations SET stage='username' WHERE flow_id=$1")
                    .bind(id)
                    .execute(conn)
                    .await?;
                let note = if matches!(action, Input::Invitation(_)) {
                    format!("请保存邀请码 {raw}，在网页最后一步填写并通过验证。")
                } else {
                    "请在最后一步通过网页验证邀请码。".into()
                };
                Ok(self.prompt(&format!("{note}\n{NAME}"), id))
            }
            "invite" => {
                let Some(code) = invite_value(raw, origin) else {
                    return Ok(self.prompt(INVITE, id));
                };
                let Ok(hash) = digest(&code) else {
                    return Ok(self.prompt("邀请码格式有误。请重新发送本站邀请码。", id));
                };
                match accounts::auth_budget(conn, "invite", &code).await {
                    Ok(_) => (),
                    Err(pg::Error::Quota(..)) => {
                        return Ok(self.prompt("操作过于频繁，请稍后重试。", id));
                    }
                    Err(other) => return Err(other),
                }
                let duration = match invites::preview(conn, &hash).await {
                    Ok(days) => days
                        .map(|d| format!("{d} 天"))
                        .unwrap_or_else(|| "长期有效".into()),
                    Err(JoinError::Store(other)) => return Err(other),
                    Err(_) => {
                        return Ok(self.prompt("邀请码无效、已失效或已用完。请核对后重试。", id));
                    }
                };
                sqlx::query("UPDATE telegram_registrations SET invite_hash=$1,stage='username',expires_at=now()+interval '15 minutes' WHERE flow_id=$2")
                    .bind(hash.as_slice()).bind(id).execute(conn).await?;
                Ok(self.prompt(
                    &format!("邀请码可用，会员期限为 {duration}。完成注册后才消耗。\n\n{NAME}"),
                    id,
                ))
            }
            "username" => {
                if !(6..=128).contains(&raw.chars().count())
                    || raw.chars().any(char::is_control)
                    || reject_han(raw).is_err()
                    || token_id(raw).is_some()
                    || raw.contains("://")
                {
                    return Ok(self.prompt(NAME, id));
                }
                // Defer account existence checks to the guarded website
                // when the site requires an additional verification.
                let taken: bool = sqlx::query_scalar(
                    "SELECT NOT g.enabled AND NOT s.registration_email_required AND EXISTS(
                        SELECT FROM users WHERE username COLLATE library_name_order=$1
                     ) FROM geetest_settings g JOIN smtp_settings s USING(singleton)",
                )
                .bind(raw)
                .fetch_one(&mut *conn)
                .await?;
                if taken {
                    return Ok(self.prompt("这个用户名已被使用，请换一个。", id));
                }
                let ticket = identity::token()?;
                sqlx::query(
                    "UPDATE telegram_registrations SET stage='password',username=$1,
                    ticket_hash=$2,expires_at=now()+interval '15 minutes' WHERE flow_id=$3",
                )
                .bind(raw)
                .bind(identity::digest(&ticket).as_slice())
                .bind(id)
                .execute(conn)
                .await?;
                Ok(self.password(origin, id, raw, &ticket))
            }
            "password" => {
                Ok(self.prompt("请点上一条消息里的链接设置密码。不要把密码发进聊天。", id))
            }
            _ => Ok(home(
                "请在网站绑定页或注册页输入绑定码。不要把密码发进聊天。",
            )),
        }
    }
}
