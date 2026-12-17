//! Operator-authored text is plain text. Only explicitly named fields expand,
//! once, and Telegram never receives account secrets or HTML from the renderer.
use super::{
    cards::{self, Buttons, clip},
    *,
};
use chrono::{DateTime, FixedOffset, Utc};
use pg::accounts::{Rules, membership::Policy};
use serde::Serialize;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub(super) enum Feature {
    Register,
    Bind,
    Account,
    Checkin,
    Listening,
    Renew,
    Report,
    Discover,
    Quiz,
    Remind,
    Feedback,
    Help,
    Site,
}

use Feature::*;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Style {
    Plain,
    Primary,
    Success,
    Danger,
}

impl Style {
    fn apply(self, mut button: Value) -> Value {
        if self != Self::Plain {
            button["style"] = json!(self);
        }
        button
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Button {
    id: Feature,
    enabled: bool,
    label: String,
    style: Style,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Audience {
    Guest,
    Member,
    All,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Link {
    label: String,
    style: Style,
    url: String,
    audience: Audience,
    enabled: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Menu {
    columns: usize,
    buttons: Vec<Button>,
    links: Vec<Link>,
    welcome: String,
    greeting: String,
    help: String,
    reminder: String,
    pub plans: Vec<i32>,
    pub quiz_mode: String,
    pub quiz_rounds: usize,
    pub lead_days: i32,
    pub hour: i32,
    pub end_hour: i32,
}

impl Default for Menu {
    fn default() -> Self {
        use Style::*;
        Self {
            columns: 2,
            buttons: [
                (Register, "注册新账号", true, Primary),
                (Bind, "绑定已有账号", true, Plain),
                (Account, "我的账号", true, Primary),
                (Checkin, "每日签到", false, Success),
                (Listening, "听书任务", false, Plain),
                (Renew, "积分续期", false, Plain),
                (Report, "听书周报", false, Plain),
                (Discover, "随机听一本", false, Plain),
                (Quiz, "猜书挑战", false, Plain),
                (Remind, "到期提醒", false, Plain),
                (Feedback, "消息与反馈", false, Plain),
                (Help, "公告与帮助", false, Plain),
                (Site, "打开网站", true, Plain),
            ]
            .into_iter()
            .map(|(id, label, enabled, style)| Button {
                id,
                label: label.into(),
                enabled,
                style,
            })
            .collect(),
            links: vec![],
            welcome: "欢迎来到 {站名}\n请选择注册或绑定。".into(),
            greeting: "{站名}\n已绑定  {用户名}".into(),
            help: "{站名}\n{公告}\n{帮助}\n{联系方式}".into(),
            reminder:
                "{用户名}，你的 {站名} 会员将在 {到期时间} 到期。\n如需继续收听，请及时续期。"
                    .into(),
            plans: vec![7, 30, 365],
            quiz_mode: "mixed".into(),
            quiz_rounds: 3,
            lead_days: 3,
            hour: 9,
            end_hour: 21,
        }
    }
}

pub(super) fn local_time(instant: DateTime<Utc>) -> String {
    instant
        .with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap())
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

pub(super) fn clean(text: &str, limit: usize, multiline: bool) -> bool {
    static TOKEN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"[1-9][0-9]{0,15}:[a-zA-Z0-9_-]{24,}").unwrap()
    });
    !text.trim().is_empty() && text.chars().count() <= limit && !text.chars().any(|c| {
        (c.is_control() && !(multiline && c == '\n'))
            || matches!(c, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{2028}'|'\u{2029}')
    }) && !TOKEN.is_match(text)
}

fn label(text: &str) -> bool {
    clean(text, 18, false) && text.trim() == text
}

fn safe_link(text: &str) -> bool {
    if !text.starts_with("https://")
        || !clean(text, 512, false)
        || text.contains(['\\', ' '])
        || text.chars().any(char::is_whitespace)
    {
        return false;
    }
    let Ok(url) = url::Url::parse(text) else {
        return false;
    };
    let Some(host) = url.domain() else {
        return false;
    };
    url.username().is_empty()
        && url.password().is_none()
        && host.contains('.')
        && host.split('.').all(|part| {
            !part.is_empty()
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        && !host.ends_with(".local")
        && !host.ends_with(".localhost")
}

// Check expanded length as well as input length. Repeating {公告} must not
// let a later edit to the public site rules overflow Telegram's text limit.
fn template(text: &str, fields: &[(&str, usize)]) -> bool {
    if !clean(text, 400, true) {
        return false;
    }
    let mut size = 0;
    let mut rest = text;
    while let Some((prefix, next)) = rest.split_once('{') {
        if prefix.contains('}') {
            return false;
        }
        let Some((field, tail)) = next.split_once('}') else {
            return false;
        };
        let Some((_, max)) = fields.iter().find(|(name, _)| *name == field) else {
            return false;
        };
        size += prefix.encode_utf16().count() + max;
        rest = tail;
    }
    !rest.contains('}') && size + rest.encode_utf16().count() <= 3200
}

const PUBLIC: &[(&str, usize)] = &[
    ("站名", 160),
    ("公告", 1000),
    ("帮助", 600),
    ("联系方式", 400),
];
const PERSONAL: &[(&str, usize)] = &[
    ("站名", 160),
    ("用户名", 120),
    ("到期时间", 20),
    ("积分", 20),
];

pub(super) struct Person<'a> {
    pub name: &'a str,
    pub expiry: Option<DateTime<Utc>>,
    pub balance: i64,
}

pub(super) fn render(
    text: &str,
    site: &Rules,
    reader: Option<&Person<'_>>,
    points: bool,
) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some((prefix, next)) = rest.split_once('{') {
        result.push_str(prefix);
        let Some((field, tail)) = next.split_once('}') else {
            break;
        };
        let value = match (field, reader) {
            ("站名", _) => clip(&site.name, 80),
            ("公告", _) => clip(&site.announcement, 500),
            ("帮助", _) => clip(&site.help, 300),
            ("联系方式", _) => clip(&site.contact, 200),
            ("用户名", Some(p)) => clip(p.name, 60),
            ("到期时间", Some(p)) => p
                .expiry
                .map(local_time)
                .unwrap_or_else(|| "长期有效".into()),
            ("积分", Some(p)) if points => p.balance.to_string(),
            ("积分", _) => "未开放".into(),
            _ => String::new(),
        };
        result.push_str(&value);
        rest = tail;
    }
    result.push_str(rest);
    let text = result.trim();
    if text.is_empty() {
        clip(&site.name, 80)
    } else {
        text.into()
    }
}

impl Menu {
    pub fn valid(&self) -> bool {
        let mut seen = HashSet::new();
        let mut plans = HashSet::new();
        (1..=2).contains(&self.columns)
            && self.buttons.len() == Self::default().buttons.len()
            && self
                .buttons
                .iter()
                .all(|b| seen.insert(b.id) && label(&b.label))
            && self.on(Bind)
            && self.links.len() <= 3
            && self
                .links
                .iter()
                .all(|l| label(&l.label) && safe_link(&l.url))
            && (1..=6).contains(&self.plans.len())
            && self
                .plans
                .iter()
                .all(|d| (1..=3650).contains(d) && plans.insert(*d))
            && (1..=5).contains(&self.quiz_rounds)
            && matches!(self.quiz_mode.as_str(), "mixed" | "authors" | "narrators")
            && (1..=30).contains(&self.lead_days)
            && (0..24).contains(&self.hour)
            && self.hour < self.end_hour
            && self.end_hour <= 24
            && template(&self.welcome, PUBLIC)
            && template(&self.help, PUBLIC)
            && template(&self.greeting, PERSONAL)
            && template(&self.reminder, PERSONAL)
            && self.reminder.contains("{到期时间}")
    }

    pub fn custom_link(&self, url: &str) -> bool {
        self.links
            .iter()
            .any(|link| link.enabled && link.url == url)
    }

    pub fn on(&self, id: Feature) -> bool {
        self.buttons.iter().any(|b| b.id == id && b.enabled)
    }

    fn rows(
        &self,
        guest: bool,
        button: impl Fn(Feature, &str) -> Option<Value>,
    ) -> Vec<Vec<Value>> {
        let mut all = self
            .buttons
            .iter()
            .filter(|b| b.enabled)
            .filter_map(|b| button(b.id, &b.label).map(|v| b.style.apply(v)))
            .collect::<Vec<_>>();
        for link in &self.links {
            if link.enabled
                && match link.audience {
                    Audience::Guest => guest,
                    Audience::Member => !guest,
                    Audience::All => true,
                }
            {
                all.push(link.style.apply(cards::link(&link.label, link.url.clone())));
            }
        }
        all.chunks(self.columns).map(<[Value]>::to_vec).collect()
    }

    pub fn guest(&self, buttons: &Buttons<'_>, site: &Rules, notice: Option<&str>) -> Value {
        let open = site.registration != "closed" && !site.maintenance;
        let text = match notice {
            Some(text) => text.to_owned(),
            None if !open => format!("{}\n暂时关闭注册，已有账号可以绑定。", clip(&site.name, 80)),
            None if !self.on(Register) => format!(
                "{}\n请先获取绑定码，再到网页注册或登录。",
                clip(&site.name, 80)
            ),
            None => render(&self.welcome, site, None, false),
        };
        let rows = self.rows(true, |id, label| {
            Some(buttons.action(
                label,
                match id {
                    Register if open => "register",
                    Bind => "bind",
                    Help => "help",
                    _ => return None,
                },
            ))
        });
        cards::card(text, rows)
    }

    pub fn help(&self, site: &Rules) -> String {
        render(&self.help, site, None, false)
    }

    pub fn reminder(&self, site: &Rules, person: &Person<'_>, points: bool) -> String {
        render(&self.reminder, site, Some(person), points)
    }
}

pub(super) struct MemberMenu<'a> {
    pub site: &'a Rules,
    pub person: Person<'a>,
    pub policy: Policy,
    pub active: bool,
    pub renewable: bool,
    pub subscribed: bool,
    pub day: chrono::NaiveDate,
    pub origin: &'a str,
}

impl MemberMenu<'_> {
    pub fn available(&self, id: Feature) -> bool {
        let online = !self.site.maintenance;
        let access = online && self.active;
        let points = access && self.policy.enabled;
        match id {
            Register | Bind => false,
            Account | Site | Help => true,
            Checkin => points && self.policy.rewards.checkin_points > 0,
            Listening => points && self.policy.rewards.listen_points > 0,
            Renew => online && self.renewable && self.policy.enabled,
            Report | Discover | Quiz | Feedback => access,
            Remind => self.subscribed || (access && self.person.expiry.is_some()),
        }
    }

    pub fn home(&self, menu: &Menu, buttons: &Buttons<'_>, notice: Option<&str>) -> Value {
        let mut text = render(
            &menu.greeting,
            self.site,
            Some(&self.person),
            self.policy.enabled,
        );
        if self.site.maintenance {
            text.push_str("\n站点维护中，部分操作已暂停。");
        } else if !self.active {
            text.push_str(if self.renewable {
                "\n会员已到期，请及时续期。"
            } else {
                "\n会员已到期，请联系管理员。"
            });
        }
        if let Some(hint) = notice {
            text = format!("{hint}\n\n{text}")
        }
        let rows = menu.rows(false, |id, label| {
            if !self.available(id) {
                return None;
            }
            let action = match id {
                Account => "account",
                Checkin => return Some(buttons.action(label, &format!("checkin:{}", self.day))),
                Listening => "listening",
                Renew => "renew",
                Report => "report",
                Discover => "discover",
                Quiz => "quiz",
                Remind => "remind",
                Feedback => {
                    return Some(cards::link(
                        label,
                        format!("{}/app/#/reader/personal?tab=feedback", self.origin),
                    ));
                }
                Help => "help",
                Site => return Some(cards::link(label, format!("{}/app/", self.origin))),
                _ => return None,
            };
            Some(buttons.action(label, action))
        });
        cards::card(text, rows)
    }
}
