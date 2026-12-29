//! Self-service is private to the currently bound reader. Feature availability
//! is re-evaluated at the time of the click, even for a valid signed keyboard.
mod benefits;
mod catalog;
mod listening;
mod points;
mod prompts;
mod quiz;
mod renewal;
pub(super) mod tickets;

use super::{
    cards::{Buttons, card, clip, link},
    commands::Input,
    menu::{Feature::*, MemberMenu, Menu, Person, local_time},
    *,
};
use chrono::{DateTime, NaiveDate, Utc};
use pg::accounts::{self, membership};
use pg::telegram::Preference;
use sqlx::PgConnection;

#[derive(sqlx::FromRow)]
struct Reader {
    username: String,
    is_operator: bool,
    approved: bool,
    announcements: bool,
    leaderboard: bool,
    auto_renew_limit: Option<i64>,
    membership_expires_at: Option<DateTime<Utc>>,
    points_balance: i64,
    active: bool,
    renewable: bool,
    subscribed: bool,
    expiry_series: bool,
    day: NaiveDate,
}

struct Panel<'a> {
    buttons: &'a Buttons<'a>,
    menu: &'a Menu,
    view: MemberMenu<'a>,
    user: Uuid,
    flow: Uuid,
}

impl Buttons<'_> {
    pub(super) async fn member(
        &mut self,
        conn: &mut PgConnection,
        origin: &str,
        input: Input<'_>,
        menu: &Menu,
        user: Uuid,
        flow: Uuid,
    ) -> Result<Value, pg::Error> {
        // Match the website's lock order for account and points writes.
        accounts::lock_user(conn, user).await?;
        let policy = membership::locked_policy(conn).await?;
        let site = accounts::rules(conn).await?;
        let reader:Option<Reader>=sqlx::query_as(
            "SELECT u.username,u.is_operator,b.announcements,b.leaderboard,b.auto_renew_limit,
                    EXISTS(SELECT FROM telegram_operators o WHERE o.flow_id=b.flow_id) AS approved,u.membership_expires_at,u.points_balance,b.expiry_opt_in AS subscribed,b.expiry_series,
                    u.membership_expires_at IS NULL OR u.membership_expires_at>statement_timestamp() AS active,
                    u.membership_expires_at IS NOT NULL AND u.membership_expires_at+interval '168 hours'>statement_timestamp() AS renewable,
                    (statement_timestamp() AT TIME ZONE 'Asia/Shanghai')::date AS day
             FROM telegram_registrations b JOIN users u USING(user_id)
             WHERE b.user_id=$1 AND b.flow_id=$2 AND b.bot_id=$3 AND b.chat_id=$4
               AND u.disabled_at IS NULL AND u.erased_at IS NULL AND b.community_frozen_at IS NULL AND b.community_grace_until IS NULL"
        ).bind(user).bind(flow).bind(self.binding.bot).bind(self.binding.chat).fetch_optional(&mut *conn).await?;
        let Some(reader) = reader else {
            return Ok(card("账号当前不可用，请联系站点管理员。", vec![]));
        };
        if reader.is_operator && (!reader.approved || !menu.services.ticket_admin) {
            // This public notice must remain deliverable after an operator
            // grant or its service is revoked. It has no account fields.
            return Ok(card("工单管理暂未开放，请到网页管理后台核对授权。", vec![]));
        }
        self.scope = Some(flow);
        let panel = Panel {
            buttons: self,
            menu,
            user,
            flow,
            view: MemberMenu {
                site: &site,
                policy,
                origin,
                person: Person {
                    name: &reader.username,
                    expiry: reader.membership_expires_at,
                    balance: reader.points_balance,
                },
                active: reader.active,
                renewable: reader.renewable,
                day: reader.day,
                subscribed: reader.subscribed,
                expiry_series: reader.expiry_series,
                leaderboard: reader.leaderboard,
                announcements: reader.announcements,
                auto_renew_limit: reader.auto_renew_limit,
            },
        };
        let (name, arg) = match input {
            Input::Callback(raw) => match self.decode(raw) {
                Some(action) => action.split_once(':').unwrap_or((action, "")),
                None => return Ok(panel.info("这个按钮已失效，请打开新菜单。")),
            },
            Input::Command(name, arg) => (name, arg),
            Input::Text(text) => ("text", text),
            Input::Cancel => ("cancel", ""),
            Input::Start => ("home", ""),
            Input::Register | Input::Bind | Input::Pair(_) | Input::Invitation(_) => {
                ("already", "")
            }
        };
        if !matches!(name, "text" | "resetok" | "auto_pay" | "redeem" | "expired") {
            panel.leave_input(conn).await?;
        }
        if reader.is_operator {
            return panel.operator(conn, name, arg).await;
        }
        let today = reader.day.to_string();
        let arg = if name == "checkin" && matches!(input, Input::Command(..)) {
            &today
        } else {
            arg
        };
        panel.respond(conn, name, arg).await
    }
}

impl Panel<'_> {
    fn enabled(&self, id: menu::Feature) -> bool {
        self.menu.on(id) && self.view.available(id)
    }

    fn answer(&self, text: impl Into<String>, mut rows: Vec<Vec<Value>>) -> Value {
        rows.push(vec![self.buttons.action("‹ 返回首页", "home")]);
        card(text, rows)
    }

    fn info(&self, text: impl Into<String>) -> Value {
        self.answer(text, vec![])
    }

    fn personal(&self, caption: &str, suffix: &str) -> Value {
        link(
            caption,
            format!("{}/app/#/reader/personal{suffix}", self.view.origin),
        )
    }

    async fn respond(
        &self,
        conn: &mut PgConnection,
        name: &str,
        arg: &str,
    ) -> Result<Value, pg::Error> {
        let online = !self.view.site.maintenance;
        let access = online && self.view.active;
        let eligible = online && (self.view.active || self.view.renewable);
        let points = eligible && self.view.policy.enabled;
        let services = &self.menu.services;
        let home = |text| self.view.home(self.menu, self.buttons, text);
        match name {
            "home" | "cancel" => {
                sqlx::query("DELETE FROM telegram_quizzes WHERE flow_id=$1")
                    .bind(self.flow)
                    .execute(&mut *conn)
                    .await?;
                sqlx::query("DELETE FROM telegram_renewals WHERE flow_id=$1")
                    .bind(self.flow)
                    .execute(conn)
                    .await?;
                Ok(home((name == "cancel").then_some("已取消。")))
            }
            "already" => Ok(home(Some("当前 Telegram 已绑定，请勿重复注册。"))),
            "web" | "rebind" => Ok(self.answer(
                "在网站的设备安全中管理绑定。强制绑定期间如需换绑，请联系管理员。",
                vec![vec![self.personal("设备安全", "?tab=security")]],
            )),
            "books" | "rewards" | "support" | "settings" => {
                use menu::Section;
                let (section, title) = match name {
                    "books" => (Section::Books, "🎧 书库与收听"),
                    "rewards" => (Section::Rewards, "💎 积分与邀请"),
                    "support" => (Section::Support, "📮 求书与工单"),
                    _ => (Section::Settings, "🔐 账号与通知"),
                };
                let rows = self.view.rows(self.menu, self.buttons, section);
                if rows.is_empty() {
                    return Ok(self.info("当前没有可用的操作。"));
                }
                Ok(self.answer(title, rows))
            }
            "text" => self.reply_to_prompt(conn, arg).await,
            "search" if access && services.search => self.search(conn, arg).await,
            "recent" if access && services.recent => self.recent(conn).await,
            "library" if access && services.library => self.library(conn).await,
            "request" if access && services.requests => {
                self.request(conn, tickets::command_body(arg)).await
            }
            "tickets" | "ticket" if access && services.requests => self.tickets(conn, arg).await,
            "points" if points && services.points => self.points(conn).await,
            "referral"
                if access && services.referrals && self.view.site.registration != "closed" =>
            {
                self.referral(conn).await
            }
            "board" | "board_on" if points && access && services.leaderboard => {
                self.board(conn, name).await
            }
            "board_off" if self.view.leaderboard => self.board(conn, name).await,
            "reset" | "resetok" if eligible && services.password_reset => {
                self.reset_password(conn, name, arg).await
            }
            "voucher" | "redeem" if self.view.renewable && online && services.vouchers => {
                self.voucher(conn, name, arg).await
            }
            "auto" | "auto_pay" if self.enabled(Renew) && services.auto_renew => {
                self.automatic(conn, name, arg).await
            }
            "auto" | "auto_off" if self.view.auto_renew_limit.is_some() => {
                self.automatic(conn, name, arg).await
            }
            "news" | "news_on" if access && services.announcements => self.news(conn, name).await,
            "news" | "news_off" if self.view.announcements => self.news(conn, name).await,
            "account" if self.enabled(Account) => self.account(conn).await,
            "lines" => Ok(self.info(
                self.menu
                    .line_reply()
                    .unwrap_or_else(|| "暂无可用线路。".into()),
            )),
            "help" | "unknown" => {
                let mut text = String::from("使用帮助\n\n/start 返回首页，/cancel 退出当前操作。");
                if services.search && access {
                    text.push_str("\n/search 书名、作者或演播者");
                }
                if services.requests && access {
                    text.push_str("\n/request 求有声书 · /requests 查看工单");
                }
                if self.enabled(Checkin) {
                    text.push_str("\n/checkin 每日签到");
                }
                if services.password_reset && eligible {
                    text.push_str("\n/reset_password 领取一次性密码重置链接");
                }
                if self.enabled(Help) {
                    text.push_str(&format!("\n\n{}", self.menu.help(self.view.site)))
                }
                Ok(self.info(text))
            }
            "checkin" if self.enabled(Checkin) => {
                self.claim(conn, membership::rewards::Task::Checkin, arg)
                    .await
            }
            "listening" if self.enabled(Listening) => self.goal(conn).await,
            "claim" if self.enabled(Listening) => {
                self.claim(conn, membership::rewards::Task::Listening, arg)
                    .await
            }
            "renew" | "plan" | "pay" if self.enabled(Renew) => self.renew(conn, name, arg).await,
            "report" if self.enabled(Report) => self.report(conn).await,
            "discover" if self.enabled(Discover) => {
                self.discover(conn, Uuid::parse_str(arg).ok()).await
            }
            "quiz" | "pick" if self.enabled(Quiz) => self.quiz(conn, name, arg).await,
            "remind" if self.enabled(Remind) => Ok(self.remind()),
            "subscribe" | "series"
                if self.enabled(Remind)
                    && (name == "subscribe" || !services.reminder_days.is_empty())
                    && self.view.active
                    && self.view.person.expiry.is_some()
                    && !self.view.site.maintenance =>
            {
                self.subscription(conn, true, name == "series").await
            }
            // A reader may withdraw consent even while the operator has paused alerts.
            "unsubscribe" => self.subscription(conn, false, false).await,
            "expired" => Ok(home(Some("这个按钮已失效，请使用新菜单。"))),
            _ => Ok(home(Some("这项功能暂不可用，请使用新菜单。"))),
        }
    }

    async fn account(&self, conn: &mut PgConnection) -> Result<Value, pg::Error> {
        let view = &self.view;
        let mut text = format!(
            "我的账号  {}\nTelegram 已绑定\n",
            clip(view.person.name, 60)
        );
        match view.person.expiry {
            None => text.push_str("会员长期有效"),
            Some(expiry) if view.active => {
                text.push_str(&format!("到期时间  {}（北京时间）", local_time(expiry)))
            }
            Some(expiry) if view.renewable => text.push_str(&format!(
                "会员已到期\n可在 {} 前续期（北京时间）",
                local_time(expiry + chrono::Duration::hours(168))
            )),
            Some(_) => text.push_str("会员已过续期宽限期，请联系管理员。"),
        }
        if view.policy.enabled {
            text.push_str(&format!("\n积分余额  {} 分", view.person.balance));
        }
        let mut rows = vec![];
        if view.active && !view.site.maintenance {
            let (devices,limit):(i64,i32)=sqlx::query_as(
                "SELECT (SELECT count(*) FROM devices WHERE user_id=$1 AND revoked_at IS NULL),device_limit FROM account_limits($1)"
            ).bind(self.user).fetch_one(conn).await?;
            text.push_str(&format!("\n已用设备  {devices} / {limit}"));
            rows.push(vec![
                self.personal("个人中心", ""),
                self.personal("设备安全", "?tab=security"),
            ]);
        }
        if self.enabled(Renew) {
            rows.push(vec![self.buttons.action("积分续期", "renew")]);
        }
        if self.menu.services.password_reset
            && (view.active || view.renewable)
            && !view.site.maintenance
        {
            rows.push(vec![self.buttons.action("重置登录密码", "reset")]);
        }
        if self.menu.services.vouchers && view.renewable && !view.site.maintenance {
            rows.push(vec![self.buttons.action("使用续期码", "voucher")]);
        }
        Ok(self.answer(text, rows))
    }

    fn remind(&self) -> Value {
        let days = &self.menu.services.reminder_days;
        let state = match (self.view.subscribed, self.view.expiry_series) {
            (false, _) => "未订阅",
            (true, true) => "已订阅多次提醒",
            _ => "已订阅单次提醒",
        };
        let mut text = format!(
            "到期提醒 · {state}\n\n北京时间 {:02}:00 至 {:02}:00 处理。\n单次提醒在会员到期前 {} 天内发送。",
            self.menu.hour, self.menu.end_hour, self.menu.lead_days
        );
        let mut buttons = vec![];
        if !self.view.subscribed || self.view.expiry_series {
            buttons.push(self.buttons.action("订阅单次提醒", "subscribe"));
        }
        if !days.is_empty() {
            let labels = days
                .iter()
                .map(|day| {
                    if *day == 0 {
                        "到期后".into()
                    } else {
                        format!("提前 {day} 天")
                    }
                })
                .collect::<Vec<_>>()
                .join("、");
            text.push_str(&format!("\n多次提醒会在{labels}分别发送。"));
            if !self.view.expiry_series {
                buttons.push(self.buttons.action("订阅多次提醒", "series"))
            }
        }
        if self.view.subscribed {
            buttons.push(self.buttons.action("退订提醒", "unsubscribe"))
        }
        text.push_str("\n可随时发送「退订」关闭。");
        self.answer(text, vec![buttons])
    }

    async fn subscription(
        &self,
        conn: &mut PgConnection,
        enabled: bool,
        series: bool,
    ) -> Result<Value, pg::Error> {
        Preference::Expiry { enabled, series }
            .apply(conn, self.user, self.flow)
            .await?;
        Ok(self.info(if series {
            "已订阅多次到期提醒。发送「退订」可随时关闭。"
        } else if enabled {
            "已订阅单次到期提醒。发送「退订」可随时关闭。"
        } else {
            "已退订到期提醒。"
        }))
    }
}
