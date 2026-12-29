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
    Lines,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    urls: Vec<String>,
    // Keep urls as real links for existing editors. Each optional prefix
    // contains the name and spacing directly before its corresponding URL.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    url_prefixes: Vec<String>,
}

impl Button {
    fn line_reply(&self) -> String {
        let mut reply = String::new();
        for (i, url) in self.urls.iter().enumerate() {
            if i > 0 {
                reply.push('\n');
            }
            if let Some(prefix) = self.url_prefixes.get(i) {
                reply.push_str(prefix);
            }
            reply.push_str(url);
        }
        reply
    }

    fn valid(&self) -> bool {
        if !label(&self.label) {
            return false;
        }
        if self.id != Lines {
            return self.urls.is_empty() && self.url_prefixes.is_empty();
        }
        (!self.enabled || !self.urls.is_empty())
            && (self.url_prefixes.is_empty() || self.url_prefixes.len() == self.urls.len())
            && self
                .url_prefixes
                .iter()
                .all(|prefix| valid_line_prefix(prefix))
            && self.urls.iter().all(|url| safe_link(url))
            && self.line_reply().encode_utf16().count() <= 4096
    }
}

// A name may occupy its own line or precede the link on the same line.
// Do not allow a second link, token or hidden control in the name.
fn valid_line_prefix(prefix: &str) -> bool {
    let name = prefix.trim_matches('\n');
    if name.is_empty() {
        return true;
    }
    if !prefix.ends_with(['\n', '：', ':', ' ']) || !clean(name, 80, false) {
        return false;
    }
    let name = name
        .trim_end()
        .strip_suffix(['：', ':'])
        .unwrap_or(name)
        .trim();
    !name.is_empty() && !name.contains(['/', '\\', '@', '.', '。', '．', '｡', ':', '：', '<', '>'])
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

// Old menus deserialize with conservative defaults. Higher-impact actions
// (password recovery, granting invites, automatic spending) are opt-in.
#[derive(Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Services {
    pub library: bool,
    pub recent: bool,
    pub search: bool,
    pub points: bool,
    pub requests: bool,
    pub ticket_admin: bool,
    pub password_reset: bool,
    pub vouchers: bool,
    pub auto_renew: bool,
    pub referrals: bool,
    pub referral_days: i32,
    pub referral_valid_days: i32,
    pub referral_limit: i32,
    pub referral_reward: i32,
    pub leaderboard: bool,
    pub leaderboard_limit: i32,
    pub announcements: bool,
    pub welcome_image: String,
    pub reminder_days: Vec<i32>,
    pub request_hint: String,
}

impl Default for Services {
    fn default() -> Self {
        Self {
            library: true,
            recent: true,
            search: true,
            points: true,
            requests: true,
            ticket_admin: false,
            password_reset: false,
            vouchers: false,
            auto_renew: false,
            referrals: false,
            referral_days: 30,
            referral_valid_days: 7,
            referral_limit: 3,
            referral_reward: 50,
            leaderboard: false,
            leaderboard_limit: 10,
            announcements: true,
            welcome_image: String::new(),
            reminder_days: vec![],
            request_hint:
                "请在第一行写下书名，另起一行补充作者、演播者、平台、版本、集数或作品链接。".into(),
        }
    }
}

impl Services {
    fn valid(&self) -> bool {
        self.reminder_days.len() <= 6
            && self.reminder_days.iter().all(|day| (0..=30).contains(day))
            && self.reminder_days.windows(2).all(|pair| pair[0] > pair[1])
            && (1..=3650).contains(&self.referral_days)
            && (1..=365).contains(&self.referral_valid_days)
            && (1..=100).contains(&self.referral_limit)
            && (0..=1_000_000).contains(&self.referral_reward)
            && (3..=30).contains(&self.leaderboard_limit)
            && (self.welcome_image.is_empty() || safe_link(&self.welcome_image))
            && clean(&self.request_hint, 500, true)
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Menu {
    #[serde(default)]
    pub services: Services,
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
            services: Services::default(),
            columns: 2,
            buttons: [
                (Register, "👑 创建账户", true, Primary),
                (Bind, "🔗 绑定已有账号", true, Plain),
                (Account, "👤 我的账号", true, Primary),
                (Checkin, "🎯 每日签到", true, Success),
                (Listening, "听书任务", false, Plain),
                (Renew, "积分续期", true, Plain),
                (Report, "听书周报", false, Plain),
                (Discover, "随机听一本", false, Plain),
                (Quiz, "猜书挑战", false, Plain),
                (Remind, "到期提醒", true, Plain),
                (Feedback, "消息与反馈", false, Plain),
                (Help, "使用帮助", true, Plain),
                (Site, "🌐 网页控制台", true, Plain),
                (Lines, "线路", false, Plain),
            ]
            .into_iter()
            .map(|(id, label, enabled, style)| Button {
                id,
                label: label.into(),
                enabled,
                style,
                urls: vec![],
                url_prefixes: vec![],
            })
            .collect(),
            links: vec![],
            welcome: "👋 欢迎来到 {站名}\n\n第一次来？按提示创建账户。已有网站账号可以直接绑定，无需重复注册。".into(),
            greeting: "👋 {用户名}，欢迎回到 {站名}".into(),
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
    // Menus saved before the lines button have exactly 13 entries. Preserve a
    // configured button (including its position) when older editors omit it.
    pub fn needs_lines_button(&self) -> bool {
        self.buttons.len() == 13 && !self.buttons.iter().any(|b| b.id == Lines)
    }

    pub fn include_lines_button(&mut self, source: &Self) {
        if let Some((i, button)) = source
            .buttons
            .iter()
            .enumerate()
            .find(|(_, b)| b.id == Lines)
        {
            self.buttons
                .insert(i.min(self.buttons.len()), button.clone());
        }
    }

    pub fn line_reply(&self) -> Option<String> {
        self.buttons
            .iter()
            .find(|b| b.id == Lines && b.enabled && !b.urls.is_empty())
            .map(Button::line_reply)
    }

    pub(super) fn or_default(value: Option<&Self>) -> &Self {
        static DEFAULT: std::sync::LazyLock<Menu> = std::sync::LazyLock::new(Menu::default);
        value.unwrap_or(&DEFAULT)
    }

    pub fn valid(&self) -> bool {
        let mut seen = HashSet::new();
        let mut plans = HashSet::new();
        self.services.valid()
            && (1..=2).contains(&self.columns)
            && self.buttons.len() == Self::default().buttons.len()
            && self.buttons.iter().all(|b| seen.insert(b.id) && b.valid())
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
        with_links: bool,
        button: impl Fn(Feature, &str) -> Option<Value>,
    ) -> Vec<Vec<Value>> {
        let mut all = self
            .buttons
            .iter()
            .filter(|b| b.enabled)
            .filter_map(|b| button(b.id, &b.label).map(|v| b.style.apply(v)))
            .collect::<Vec<_>>();
        for link in &self.links {
            if with_links
                && link.enabled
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
                "{}\n请先获取绑定码，再到网站绑定已有账号或注册新账号。",
                clip(&site.name, 80)
            ),
            None => render(&self.welcome, site, None, false),
        };
        let rows = self.rows(true, true, |id, label| {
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
        self.home_card(text, rows, notice.is_none())
    }

    fn home_card(&self, text: String, rows: Vec<Vec<Value>>, photo: bool) -> Value {
        let mut body = cards::card(text, rows);
        if photo
            && !self.services.welcome_image.is_empty()
            && body["text"]
                .as_str()
                .unwrap_or_default()
                .encode_utf16()
                .count()
                <= 1024
        {
            body["photo"] = json!(self.services.welcome_image);
        }
        body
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
    pub expiry_series: bool,
    pub announcements: bool,
    pub leaderboard: bool,
    pub auto_renew_limit: Option<i64>,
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
            Account | Site | Help | Lines => true,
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
        text.push_str(&format!(
            "\n\n{}   {}\n有效期   {}",
            if self.active { "🟢" } else { "🟠" },
            if self.active {
                "账号正常"
            } else {
                "会员到期"
            },
            self.person
                .expiry
                .map(local_time)
                .unwrap_or_else(|| "长期有效".into())
        ));
        if self.policy.enabled {
            text.push_str(&format!("\n积分   {} 分", self.person.balance));
        }
        let mut rows = self.rows(menu, buttons, Section::Home);
        let mut sections = Vec::new();
        for (section, caption, action) in [
            (Section::Books, "🎧 书库与收听", "books"),
            (Section::Rewards, "💎 积分与邀请", "rewards"),
            (Section::Support, "📮 求书与工单", "support"),
            (Section::Settings, "🔐 账号与通知", "settings"),
        ] {
            if !self.rows(menu, buttons, section).is_empty() {
                sections.push(buttons.action(caption, action));
            }
        }
        rows.extend(sections.chunks(menu.columns).map(<[Value]>::to_vec));
        menu.home_card(text, rows, notice.is_none())
    }

    pub fn rows(&self, menu: &Menu, buttons: &Buttons<'_>, section: Section) -> Vec<Vec<Value>> {
        let mut rows = menu.rows(false, section == Section::Home, |id, label| {
            if !self.available(id) || Section::for_feature(id) != section {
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
                Lines => "lines",
                Site => return Some(cards::link(label, format!("{}/app/", self.origin))),
                _ => return None,
            };
            Some(buttons.action(label, action))
        });
        let s = &menu.services;
        let online = !self.site.maintenance;
        let access = online && self.active;
        let points = online && self.policy.enabled && (self.active || self.renewable);
        let mut more = vec![];
        let mut add = |on, label: &str, action: &str| {
            if on {
                more.push(buttons.action(label, action))
            }
        };
        match section {
            Section::Home => {}
            Section::Books => {
                add(access && s.search, "🔍 搜索有声书", "search");
                add(access && s.recent, "最近收听", "recent");
                add(access && s.library, "我的书库", "library");
            }
            Section::Rewards => {
                add(points && s.points, "我的积分", "points");
                add(
                    access && s.referrals && self.site.registration != "closed",
                    "邀请好友",
                    "referral",
                );
                add(
                    (points && self.active && s.leaderboard) || self.leaderboard,
                    "匿名积分榜",
                    "board",
                );
                add(
                    (points && self.renewable && s.auto_renew && menu.on(Renew))
                        || self.auto_renew_limit.is_some(),
                    "到期自动续期",
                    "auto",
                );
            }
            Section::Support => {
                add(access && s.requests, "求有声书", "request");
                add(access && s.requests, "我的工单", "tickets");
            }
            Section::Settings => {
                add(
                    online && s.password_reset && (self.active || self.renewable),
                    "重置登录密码",
                    "reset",
                );
                add(
                    online && s.vouchers && self.renewable,
                    "使用续期码",
                    "voucher",
                );
                add(
                    (access && s.announcements) || self.announcements,
                    "站点通知",
                    "news",
                );
                add(
                    self.subscribed && !menu.on(Remind),
                    "退订到期提醒",
                    "unsubscribe",
                );
            }
        }
        rows.extend(more.chunks(menu.columns).map(<[Value]>::to_vec));
        rows
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Section {
    Home,
    Books,
    Rewards,
    Support,
    Settings,
}

impl Section {
    fn for_feature(feature: Feature) -> Self {
        match feature {
            Report | Discover | Quiz => Self::Books,
            Listening | Renew => Self::Rewards,
            Feedback => Self::Support,
            Remind => Self::Settings,
            _ => Self::Home,
        }
    }
}
