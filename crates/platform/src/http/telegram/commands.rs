//! Private chat state only. A draft never creates an account or spends an
//! invitation. Final acceptance is part of the website's normal join or login.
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
    Callback(&'a str),
}

pub(super) fn parse<'a>(raw: &'a str, username: &str) -> Option<Input<'a>> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 2048 || raw.contains('\0') {
        return None;
    }
    let Some(command) = raw.strip_prefix('/') else {
        return Some(match raw {
            "注册" | "注册新账号" => Input::Register,
            "绑定" | "绑定已有账号" => Input::Bind,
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
        ("start", "bind") | ("bind", _) => Input::Bind,
        ("cancel", _) => Input::Cancel,
        _ => Input::Start,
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

const NAME: &str = "请输入网站用户名（6 至 128 个字符，不能含中文）。请勿发送密码。";
const INVITE: &str = "请发送本站邀请码或邀请链接。还没有邀请码？请先向管理员索取。";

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
            Input::Start => return Ok(menu.guest(self, &site, None)),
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
            Input::Text(text) => Some(text),
            Input::Register => None,
            Input::Callback(_) => unreachable!(),
        };
        if !open {
            return Ok(home("本站暂时关闭注册。"));
        }
        if !menu.on(menu::Feature::Register) {
            return Ok(home("私聊注册已关闭，请获取绑定码后到网页注册或登录。"));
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
                Ok(self.prompt(&format!("请在最后一步通过网页验证邀请码。\n{NAME}"), id))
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
                match invites::validate(conn, &hash).await {
                    Ok(()) => (),
                    Err(JoinError::Store(other)) => return Err(other),
                    Err(_) => {
                        return Ok(self.prompt("邀请码无效、已失效或已用完。请核对后重试。", id));
                    }
                }
                sqlx::query("UPDATE telegram_registrations SET invite_hash=$1,stage='username',expires_at=now()+interval '15 minutes' WHERE flow_id=$2")
                    .bind(hash.as_slice()).bind(id).execute(conn).await?;
                Ok(self.prompt(&format!("邀请码已验证。\n{NAME}"), id))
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
            _ => Ok(home("请在本站登录或注册时输入绑定码。不要把密码发进聊天。")),
        }
    }
}
