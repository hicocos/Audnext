mod presentation;

use std::collections::BTreeMap;

use serde::Serialize;
use sqlx::{Executor, Postgres};

pub(crate) use presentation::Rendered;

pub(crate) struct Template {
    pub kind: &'static str,
    label: &'static str,
    subject: &'static str,
    body: &'static str,
    variables: &'static [&'static str],
}

pub(crate) const TEMPLATES: &[Template] = &[
    Template {
        kind: "signup",
        label: "注册验证码",
        subject: "你的 Audnext 注册验证码",
        body: "你的注册验证码是 {{code}}，15 分钟内有效。\n\n请在注册页面输入，完成账号创建。如果你没有申请注册，可以忽略这封邮件。",
        variables: &["code"],
    },
    Template {
        kind: "verify",
        label: "邮箱验证",
        subject: "验证你的 Audnext 邮箱",
        body: "你好，{{username}}！\n\n你的邮箱验证码是 {{code}}，15 分钟内有效。请在书库的邮箱设置中输入验证码。如果你没有申请验证，可以忽略这封邮件。",
        variables: &["username", "code"],
    },
    Template {
        kind: "welcome",
        label: "欢迎使用书库",
        subject: "欢迎使用 Audnext",
        body: "你好，{{username}}！\n\n你的邮箱已验证。登录书库后就可以浏览已授权的有声书。你可以随时在账号设置中调整邮件通知。",
        variables: &["username"],
    },
    Template {
        kind: "renewed",
        label: "续期成功",
        subject: "你的书库会员已续期",
        body: "你好，{{username}}！\n\n本次续期已增加 {{days}} 天，新到期时间为 {{expires_at}}。",
        variables: &["username", "days", "expires_at"],
    },
    Template {
        kind: "expiring",
        label: "即将到期",
        subject: "你的书库会员即将到期",
        body: "你好，{{username}}！\n\n你的会员将于 {{expires_at}} 到期。如需继续使用，请在账号页办理续期，或联系书库管理员。",
        variables: &["username", "expires_at"],
    },
    Template {
        kind: "expired",
        label: "会员已到期",
        subject: "你的书库会员已到期",
        body: "你好，{{username}}！\n\n你的服务期已于 {{expires_at}} 结束。账号和收听记录保留至 {{grace_ends_at}}。请在此之前续期，或联系管理员延期。",
        variables: &["username", "expires_at", "grace_ends_at"],
    },
    Template {
        kind: "grace_ending",
        label: "账号注销前提醒",
        subject: "书库账号保留期即将结束",
        body: "你好，{{username}}！\n\n你的账号保留期将于 {{grace_ends_at}} 结束。请在此之前续期。如未续期，系统将注销账号并清理个人收听记录。",
        variables: &["username", "expires_at", "grace_ends_at"],
    },
    Template {
        kind: "feedback",
        label: "反馈进展",
        subject: "你的书库反馈有更新",
        body: "你好，{{username}}！\n\n你的反馈有了新的处理进展，请登录书库查看。",
        variables: &["username"],
    },
    Template {
        kind: "test",
        label: "测试邮件",
        subject: "Audnext 测试邮件",
        body: "你好！\n\n这是一封来自 Audnext 的测试邮件。收到它，说明书库的发信设置已生效。\n\n如果你没有发起这次测试，可以忽略这封邮件。",
        variables: &[],
    },
];

#[derive(Serialize)]
pub(crate) struct Item<'a> {
    kind: &'static str,
    label: &'static str,
    subject: &'a str,
    body: &'a str,
    default_subject: &'static str,
    default_body: &'static str,
    customized: bool,
    variables: &'static [&'static str],
    samples: BTreeMap<&'static str, &'static str>,
}

impl Template {
    pub(crate) fn item<'a>(&self, saved: Option<(&'a str, &'a str)>) -> Item<'a> {
        let (subject, body) = saved.unwrap_or((self.subject, self.body));
        let examples = [
            ("username", "小林"),
            ("code", "123456"),
            ("days", "30"),
            ("expires_at", "2027-01-15 12:00 UTC"),
            ("grace_ends_at", "2027-01-22 12:00 UTC"),
        ];
        Item {
            kind: self.kind,
            label: self.label,
            subject,
            body,
            default_subject: self.subject,
            default_body: self.body,
            customized: (subject, body) != (self.subject, self.body),
            variables: self.variables,
            samples: examples
                .into_iter()
                .filter(|(k, _)| self.variables.contains(k))
                .collect(),
        }
    }

    pub(crate) fn validate(&self, subject: &str, body: &str) -> bool {
        !subject.trim().is_empty()
            && subject.chars().count() <= 160
            && !subject.chars().any(char::is_control)
            && !body.trim().is_empty()
            && body.chars().count() <= 4000
            && !body
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
            && (!matches!(self.kind, "verify" | "signup") || body.contains("{{code}}"))
            && [subject, body].iter().all(|text| {
                expand(
                    text,
                    |key| self.variables.contains(&key).then_some(""),
                    |_, _| {},
                )
                .is_some()
            })
    }
}

// Inserted values remain literal even when a username contains double braces.
fn expand<'a>(
    mut text: &str,
    value: impl Fn(&str) -> Option<&'a str>,
    mut write: impl FnMut(Option<&str>, &str),
) -> Option<()> {
    while let Some((before, after)) = text.split_once("{{") {
        if before.contains("}}") {
            return None;
        }
        let (key, tail) = after.split_once("}}")?;
        write(None, before);
        write(Some(key), value(key)?);
        text = tail;
    }
    if text.contains("}}") {
        return None;
    }
    write(None, text);
    Some(())
}

pub(crate) fn find(kind: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|t| t.kind == kind)
}

pub(crate) async fn render<'e>(
    executor: impl Executor<'e, Database = Postgres>,
    kind: &str,
    values: &BTreeMap<String, String>,
) -> Result<Rendered, sqlx::Error> {
    let template =
        find(kind).ok_or_else(|| sqlx::Error::Protocol("unknown mail template".into()))?;
    let saved: Option<(String, String)> =
        sqlx::query_as("SELECT subject, body FROM mail_templates WHERE kind=$1")
            .bind(kind)
            .fetch_optional(executor)
            .await?;
    let (subject, body) = saved
        .as_ref()
        .map(|(s, b)| (s.as_str(), b.as_str()))
        .unwrap_or((template.subject, template.body));
    let origin = crate::config::origin().ok();
    presentation::render(subject, body, values, origin.as_deref())
        .ok_or_else(|| sqlx::Error::Protocol("invalid mail template variable".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_render_and_values_stay_literal() {
        for t in TEMPLATES {
            assert!(t.validate(t.subject, t.body));
            let values = t
                .item(None)
                .samples
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect();
            let mail = presentation::render(t.subject, t.body, &values, None).unwrap();
            assert_eq!(mail.subject, t.subject);
            assert!(mail.html.contains(t.subject));
            assert!(!mail.plain.contains("{{"));
            assert!(!mail.html.contains("href="));
        }
        let verify = find("verify").unwrap();
        for bad in [
            "missing code",
            "{{code}} {{",
            "{{code}} }}",
            "{{code}} {{other}}",
        ] {
            assert!(!verify.validate("验证邮箱", bad));
        }
        assert!(!verify.validate("a\nb", "{{code}}"));
    }
}
