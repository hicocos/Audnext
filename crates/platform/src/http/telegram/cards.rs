use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
pub(super) struct Buttons<'a> {
    pub relay: bool,
    pub key: &'a Key,
    pub revision: i64,
    pub binding: Binding,
    pub scope: Option<Uuid>,
}

impl Buttons<'_> {
    pub(super) fn encode(&self, data: &str) -> String {
        // 96-bit MAC, 16 URL-safe ASCII characters + '.' + up to 47 bytes.
        let mut mac = hmac::Context::with_key(&self.key.signing);
        mac.update(&self.binding.aad());
        mac.update(&self.revision.to_be_bytes());
        if let Some(id) = self.scope {
            mac.update(b"member\0");
            mac.update(id.as_bytes());
        }
        mac.update(data.as_bytes());
        let tag = mac.sign();
        format!("{}.{}", URL_SAFE_NO_PAD.encode(&tag.as_ref()[..12]), data)
    }

    pub fn decode<'a>(&self, raw: &'a str) -> Option<&'a str> {
        if !raw.is_ascii() || raw.len() > 64 {
            return None;
        }
        let (_, action) = raw.split_once('.')?;
        (self.encode(action) == raw).then_some(action)
    }
}

pub(super) fn clip(text: &str, limit: usize) -> String {
    let value = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = value.chars().filter(|c| {
        !c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
    });
    let mut result = chars.by_ref().take(limit).collect::<String>();
    if chars.next().is_some() {
        result.pop();
        result.push('…');
    }
    result
}

pub(super) fn card(text: impl Into<String>, rows: Vec<Vec<Value>>) -> Value {
    json!({"text":text.into(),"reply_markup":{"inline_keyboard":rows}})
}

pub(super) fn link(text: &str, url: String) -> Value {
    json!({"text":text,"url":url})
}

pub(super) fn receipt(origin: &str, message: &str, name: &str, home: Value) -> Value {
    card(
        format!(
            "{message}\n网站账号  {}\n\n站点通知和到期提醒默认开启，可在「账号与通知」中分别关闭。已退订的项目保持关闭。",
            clip(name, 60)
        ),
        vec![vec![link("登录网站", format!("{origin}/app/")), home]],
    )
}

impl Buttons<'_> {
    pub fn action(&self, text: &str, data: &str) -> Value {
        json!({"text":text,"callback_data":self.encode(data)})
    }
    pub fn cancel(&self, id: Uuid) -> Value {
        self.action("取消", &format!("cancel:{id}"))
    }
    pub fn prompt(&self, text: &str, id: Uuid) -> Value {
        card(text, vec![vec![self.cancel(id)]])
    }
    pub fn binding_code(&self, origin: &str, id: Uuid, code: &str) -> Value {
        let display = format!("{}-{}-{}", &code[..4], &code[4..8], &code[8..]);
        card(
            format!(
                "绑定码  {display}\n\n复制绑定码，打开绑定页，核对网站账号后输入网站密码和绑定码。已登录可直接绑定，无需退出或填写邀请码。\n\n10 分钟内有效。请勿转发绑定码，密码只在网站填写。"
            ),
            vec![
                vec![
                    json!({"text":"复制绑定码","copy_text":{"text":code}}),
                    link("前往绑定页", format!("{origin}/app/#tg-bind")),
                ],
                vec![self.cancel(id)],
            ],
        )
    }
    pub fn password(&self, origin: &str, id: Uuid, name: &str, ticket: &str) -> Value {
        let url = format!("{origin}/app/#tg-register={ticket}");
        let mut rows = Vec::new();
        if origin.starts_with("https://") {
            rows.push(vec![json!({"text":"设置密码并注册","web_app":{"url":url}})]);
        }
        rows.push(vec![link("在浏览器继续", url)]);
        rows.push(vec![
            self.action("重新注册", &format!("again:{id}")),
            self.cancel(id),
        ]);
        card(
            format!(
                "账号  {}\n\n请在 15 分钟内打开下方页面，设置密码后即可完成注册和绑定。请勿转发链接或在聊天中发送密码。",
                clip(name, 128)
            ),
            rows,
        )
    }
}
