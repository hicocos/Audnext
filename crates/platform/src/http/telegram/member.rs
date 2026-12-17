//! Self-service is private to the currently bound reader. Feature availability
//! is re-evaluated at the time of the click, even for a valid signed keyboard.
mod listening;
mod points;
mod quiz;

use super::{
    cards::{Buttons, card, clip, link},
    commands::Input,
    menu::{Feature::*, MemberMenu, Menu, Person, local_time},
    *,
};
use chrono::{DateTime, NaiveDate, Utc};
use pg::accounts::{self, membership};
use sqlx::PgConnection;

#[derive(sqlx::FromRow)]
struct Reader {
    username: String,
    membership_expires_at: Option<DateTime<Utc>>,
    points_balance: i64,
    active: bool,
    renewable: bool,
    subscribed: bool,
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
            "SELECT u.username,u.membership_expires_at,u.points_balance,b.expiry_opt_in AS subscribed,
                    u.membership_expires_at IS NULL OR u.membership_expires_at>statement_timestamp() AS active,
                    u.membership_expires_at IS NOT NULL AND u.membership_expires_at+interval '168 hours'>statement_timestamp() AS renewable,
                    (statement_timestamp() AT TIME ZONE 'Asia/Shanghai')::date AS day
             FROM telegram_registrations b JOIN users u USING(user_id)
             WHERE b.user_id=$1 AND b.flow_id=$2 AND b.bot_id=$3 AND b.chat_id=$4
               AND u.disabled_at IS NULL AND u.erased_at IS NULL AND NOT u.is_operator AND b.community_frozen_at IS NULL"
        ).bind(user).bind(flow).bind(self.binding.bot).bind(self.binding.chat).fetch_optional(&mut *conn).await?;
        let Some(reader) = reader else {
            return Ok(card("账号当前不可用，请联系站点管理员。", vec![]));
        };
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
            },
        };
        let action = match input {
            Input::Callback(raw) => self.decode(raw).unwrap_or("expired"),
            Input::Text("退订" | "退订提醒") => "unsubscribe",
            Input::Cancel => "cancel",
            _ => "home",
        };
        panel.respond(conn, action).await
    }
}

impl Panel<'_> {
    fn enabled(&self, id: menu::Feature) -> bool {
        self.menu.on(id) && self.view.available(id)
    }

    fn answer(&self, text: impl Into<String>, mut rows: Vec<Vec<Value>>) -> Value {
        rows.push(vec![self.buttons.action("返回菜单", "home")]);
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

    async fn respond(&self, conn: &mut PgConnection, action: &str) -> Result<Value, pg::Error> {
        let (name, arg) = action.split_once(':').unwrap_or((action, ""));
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
            "account" if self.enabled(Account) => self.account(conn).await,
            "help" if self.enabled(Help) => Ok(self.info(self.menu.help(self.view.site))),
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
            "subscribe"
                if self.enabled(Remind)
                    && self.view.active
                    && self.view.person.expiry.is_some()
                    && !self.view.site.maintenance =>
            {
                self.subscription(conn, true).await
            }
            // A reader may withdraw consent even while the operator has paused alerts.
            "unsubscribe" if self.view.subscribed => self.subscription(conn, false).await,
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
        Ok(self.answer(text, rows))
    }

    fn remind(&self) -> Value {
        let (state, button) = if self.view.subscribed {
            ("已订阅", self.buttons.action("退订提醒", "unsubscribe"))
        } else {
            ("未订阅", self.buttons.action("订阅提醒", "subscribe"))
        };
        self.answer(format!(
            "到期提醒 · {state}\n\n会员到期前 {} 天内，北京时间 {:02}:00 至 {:02}:00 私聊提醒一次。续期后以新到期时间为准。可随时发送「退订」。",
            self.menu.lead_days,self.menu.hour,self.menu.end_hour
        ),vec![vec![button]])
    }

    async fn subscription(
        &self,
        conn: &mut PgConnection,
        enabled: bool,
    ) -> Result<Value, pg::Error> {
        pg::telegram::subscription(conn, self.user, self.flow, enabled).await?;
        Ok(self.info(if enabled {
            "已订阅到期提醒。发送「退订」可随时关闭。"
        } else {
            "已退订到期提醒。"
        }))
    }
}
