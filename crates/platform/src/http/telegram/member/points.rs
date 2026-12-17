//! The bot shares the website's daily ledger, pricing, account locks, grace
//! period and audit trail. No independent balance or points schedule.
use super::*;
use membership::{
    ApplyError, Change, Operation,
    rewards::{self, Task},
};

impl Panel<'_> {
    pub(super) async fn goal(&self, conn: &mut PgConnection) -> Result<Value, pg::Error> {
        let p = rewards::progress(conn, self.user, None).await?;
        let rule = self.view.policy.rewards;
        let minutes = p.listened_ms / 60_000;
        let count = p.week.len();
        let mut text = format!(
            "听书任务 · {}\n今天已听 {minutes} / {} 分钟\n本周已领取 {count} 天",
            p.day, rule.listen_minutes
        );
        if rule.weekly_bonus > 0 && count < 5 {
            text.push_str(&format!("，第 5 天额外得 {} 分", rule.weekly_bonus));
        }
        let mut rows = vec![];
        if p.listening_claimed {
            text.push_str("\n今日奖励已领取。");
        } else if minutes >= i64::from(rule.listen_minutes) {
            let points = rule.listen_points + if count == 4 { rule.weekly_bonus } else { 0 };
            rows.push(vec![self.buttons.action(
                &format!("领取 {points} 积分"),
                &format!("claim:{}", p.day),
            )]);
        } else {
            text.push_str(&format!(
                "\n再听 {} 分钟即可领取奖励。",
                i64::from(rule.listen_minutes) - minutes
            ));
            rows.push(vec![
                link("继续听书", format!("{}/app/#/reader", self.view.origin)),
                self.buttons.action("刷新进度", "listening"),
            ]);
        }
        Ok(self.answer(text, rows))
    }

    pub(super) async fn claim(
        &self,
        conn: &mut PgConnection,
        task: Task,
        arg: &str,
    ) -> Result<Value, pg::Error> {
        let checkin = matches!(task, Task::Checkin);
        let day = self.view.day;
        if arg != day.to_string() {
            return Ok(self.info("已跨日，请返回菜单重新领取。"));
        }
        if checkin {
            let challenge:bool=sqlx::query_scalar(
                "SELECT enabled AND policy->'scenes'->>'checkin' IS NOT NULL FROM geetest_settings WHERE singleton FOR SHARE"
            ).fetch_one(&mut *conn).await?;
            if challenge {
                return Ok(self.answer(
                    "签到需要人机验证，请在网站的个人中心完成。",
                    vec![vec![self.personal("去网页签到", "")]],
                ));
            }
        }
        let kind = if checkin { "checkin" } else { "listening" };
        let already:bool=sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM membership_point_events WHERE user_id=$1 AND kind=$2 AND reward_date=$3)"
        ).bind(self.user).bind(kind).bind(day).fetch_one(&mut *conn).await?;
        match rewards::claim(conn, self.user, day, task, None).await {
            Ok(()) => (),
            Err(ApplyError::DayChanged) => return Ok(self.info("已跨日，请返回菜单重新领取。")),
            Err(ApplyError::BalanceLimit) => return Ok(self.info("积分已达上限。")),
            Err(ApplyError::GoalNotMet) => return self.goal(conn).await,
            Err(ApplyError::Store(e)) => return Err(e),
            Err(_) => return Ok(self.info("这项任务已暂停。")),
        }
        let (delta,step,bonus,balance):(i64,i32,i32,i64)=sqlx::query_as(
            "SELECT e.delta,e.reward_step,e.reward_bonus,u.points_balance FROM membership_point_events e
             JOIN users u USING(user_id) WHERE e.user_id=$1 AND e.kind=$2 AND e.reward_date=$3"
        ).bind(self.user).bind(kind).bind(day).fetch_one(conn).await?;
        let title = match (already, checkin) {
            (true, true) => "今日已签到",
            (true, false) => "今日奖励已领取",
            (false, true) => "签到成功",
            (false, false) => "领取成功",
        };
        let streak = if checkin {
            "连续签到"
        } else {
            "本周达标"
        };
        let extra = if bonus > 0 {
            format!("（含额外奖励 {bonus} 分）")
        } else {
            String::new()
        };
        Ok(self.info(format!("{title} · {day}\n{streak} {step} 天，今日获得 {delta} 分{extra}\n积分余额  {balance} 分")))
    }

    pub(super) async fn renew(
        &self,
        conn: &mut PgConnection,
        action: &str,
        arg: &str,
    ) -> Result<Value, pg::Error> {
        let Some(expiry) = self.view.person.expiry else {
            return Ok(self.info("会员长期有效，无需续期。"));
        };
        let balance = self.view.person.balance;
        let price = |days| self.view.policy.price(days);
        if action == "pay" {
            let Ok(key) = Uuid::parse_str(arg) else {
                return Ok(self.info("确认已失效，请重新选择。"));
            };
            // Consume the exact offer and debit in this update's transaction.
            // Another web renewal, a new quote or a price change invalidates it.
            let quote:Option<(i32,i64,DateTime<Utc>)>=sqlx::query_as(
                "DELETE FROM telegram_renewals WHERE flow_id=$1 AND confirmation=$2 AND valid_until>clock_timestamp()
                 RETURNING days,price,membership_expires_at"
            ).bind(self.flow).bind(key).fetch_optional(&mut *conn).await?;
            let Some((days, cost, old_expiry)) = quote else {
                return Ok(self.info("确认已失效或已使用，请查看当前会员状态。"));
            };
            if !self.menu.plans.contains(&days) || cost != price(days) || expiry != old_expiry {
                return Ok(self.info("价格或会员期限已变更，本次未扣分。请重新选择。"));
            }
            let op = Operation {
                user: self.user,
                actor: self.user,
                key,
                request_id: None,
                change: Change::Renew {
                    days,
                    max_points: cost,
                },
            };
            return Ok(match membership::apply(conn, op, None).await {
                Ok(receipt) => self.info(format!(
                    "续期成功 · {days} 天\n扣除 {cost} 分，剩余 {} 分\n到期时间  {}（北京时间）",
                    receipt.balance_after,
                    local_time(receipt.membership_expires_at.ok_or(pg::Error::Schema)?)
                )),
                Err(ApplyError::Insufficient) => self.info("积分余额不足，本次未扣分。"),
                Err(ApplyError::Store(pg::Error::Credentials)) => {
                    self.info("当前会员状态已变更，请返回菜单查看。")
                }
                Err(ApplyError::Store(e)) => return Err(e),
                Err(_) => self.info("续期条件已变更，本次未扣分。"),
            });
        }
        sqlx::query("DELETE FROM telegram_renewals WHERE flow_id=$1")
            .bind(self.flow)
            .execute(&mut *conn)
            .await?;
        if action == "plan" {
            let Some(days) = arg
                .parse::<i32>()
                .ok()
                .filter(|d| self.menu.plans.contains(d))
            else {
                return Ok(self.info("此方案已下架，请重新选择。"));
            };
            let cost = price(days);
            if cost > balance {
                return Ok(self.answer(
                    format!("积分余额不足，还差 {} 分。", cost - balance),
                    vec![vec![self.buttons.action("选择其他方案", "renew")]],
                ));
            }
            let key: Uuid = sqlx::query_scalar(
                "INSERT INTO telegram_renewals(flow_id,days,price,membership_expires_at)
                 VALUES ($1,$2,$3,$4) RETURNING confirmation",
            )
            .bind(self.flow)
            .bind(days)
            .bind(cost)
            .bind(expiry)
            .fetch_one(conn)
            .await?;
            let until = expiry.max(Utc::now()) + chrono::Duration::days(i64::from(days));
            return Ok(self.answer(
                format!("确认续期 {days} 天？\n扣除 {cost} 分，预计剩余 {} 分\n预计到期  {}（北京时间）\n\n5 分钟内有效，确认后立即扣分。",
                    balance-cost,local_time(until)),
                vec![vec![self.buttons.action(&format!("确认扣除 {cost} 分"),&format!("pay:{key}")),
                    self.buttons.action("取消","cancel")]]));
        }
        let rows = self
            .menu
            .plans
            .iter()
            .map(|&days| {
                vec![self.buttons.action(
                    &format!("{days} 天 · {} 分", price(days)),
                    &format!("plan:{days}"),
                )]
            })
            .collect();
        Ok(self.answer(format!(
            "积分续期\n当前余额  {balance} 分\n原到期时间  {}（北京时间）\n\n选择时长后再确认，价格已含网站折扣。",local_time(expiry)
        ),rows))
    }
}
