//! Both renewal paths require a fresh quote, scoped to this reader and chat.
//! A voucher is distinct from registration and never creates library grants.
use super::*;
use pg::accounts::renewal::{self, Channel, Failure};

impl Panel<'_> {
    pub(super) async fn voucher(
        &self,
        conn: &mut PgConnection,
        name: &str,
        arg: &str,
    ) -> Result<Value, pg::Error> {
        let channel = Channel::Telegram(self.flow);
        if name == "redeem" {
            let Ok(id) = Uuid::parse_str(arg) else {
                return Ok(self.info(Failure::Stale.message()));
            };
            let receipt = match renewal::confirm(conn, self.user, None, channel, id, None).await {
                Ok(v) => v,
                Err(Failure::Store(e)) => return Err(e),
                Err(e) => return Ok(self.info(e.message())),
            };
            let text = match (receipt.days, receipt.membership_expires_at) {
                (Some(days), Some(until)) => format!(
                    "✅ 续期成功 · 增加 {days} 天\n新有效期至  {}（北京时间）",
                    local_time(until)
                ),
                _ => "✅ 续期成功 · 会员已长期有效。".into(),
            };
            return Ok(self.info(text));
        }
        if arg.is_empty() {
            return self.ask(conn,"voucher","🎟️ 使用续期码\n\n请发送管理员发放的 R- 续期码。预览后需要再次确认，邀请码无法续期。").await;
        }
        let q = match renewal::preview(conn, self.user, None, channel, arg).await {
            Ok(v) => v,
            Err(Failure::Store(e)) => return Err(e),
            Err(e) => return self.ask(conn, "voucher", e.message()).await,
        };
        let days = q
            .days
            .map(|d| format!("{d} 天"))
            .unwrap_or_else(|| "长期会员".into());
        let target = q
            .membership_expires_at
            .map(local_time)
            .unwrap_or_else(|| "长期有效".into());
        Ok(self.answer(
            format!("确认兑换{days}？\n\n原到期时间  {}\n预计到期时间  {target}\n\n请在 {} 前确认。确认后使用 1 次，不扣积分。",local_time(q.previous_expiry),local_time(q.valid_until)),
            vec![vec![self.buttons.action("确认续期",&format!("redeem:{}",q.preview_id)),self.buttons.action("取消","cancel")]]
        ))
    }

    pub(super) async fn automatic(
        &self,
        conn: &mut PgConnection,
        name: &str,
        arg: &str,
    ) -> Result<Value, pg::Error> {
        let price = self.view.policy.price(30);
        if name == "auto_off" || name == "auto_pay" {
            let enable = name == "auto_pay";
            if enable {
                let quote: Option<i64> = sqlx::query_scalar(
                    "DELETE FROM telegram_inputs WHERE flow_id=$1 AND prompt_id=$2 AND kind='auto'
                      AND valid_until>clock_timestamp() RETURNING price",
                )
                .bind(self.flow)
                .bind(Uuid::parse_str(arg).ok())
                .fetch_optional(&mut *conn)
                .await?;
                if quote != Some(price) {
                    return Ok(self.info("确认失效或价格有变，请重新查看价格。"));
                }
            }
            let limit = enable.then_some(price);
            Preference::AutoRenew(limit)
                .apply(conn, self.user, self.flow)
                .await?;
            return Ok(self.info(if enable {
                "已开启到期自动续期，可随时关闭。"
            } else {
                "已关闭到期自动续期。"
            }));
        }
        if let Some(limit) = self.view.auto_renew_limit {
            return Ok(self.answer(format!("到期自动续期 · 已开启\n\n每次延长 30 天，最多扣除 {limit} 分。积分不足、涨价或站点暂停时不会扣分。"),
                vec![vec![self.buttons.action("关闭自动续期","auto_off")]]));
        }
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO telegram_inputs(flow_id,kind,price,valid_until)
             VALUES($1,'auto',$2,now()+interval '5 minutes') RETURNING prompt_id",
        )
        .bind(self.flow)
        .bind(price)
        .fetch_one(conn)
        .await?;
        Ok(self.answer(format!("到期自动续期 · 未开启\n\n确认后，每次会员到期会自动用积分续期 30 天，每次最多扣 {price} 分。当前余额 {} 分。积分不足时宽限期内会重试，涨价后需重新授权。可随时关闭。",self.view.person.balance),
            vec![vec![self.buttons.action("同意并开启",&format!("auto_pay:{id}")),self.buttons.action("取消","cancel")]]))
    }
}
