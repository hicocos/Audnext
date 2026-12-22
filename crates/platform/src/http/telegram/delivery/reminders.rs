//! A single reminder remains the default for all existing subscribers. A
//! separate choice allows several notices, keyed by both expiry and day.
use super::*;
use chrono::DateTime;

pub(in crate::http::telegram) async fn enqueue(
    conn: &mut PgConnection,
    bot: i64,
    poller: Uuid,
    revision: i64,
    menu: &menu::Menu,
) -> Result<u64, pg::Error> {
    let result=sqlx::query(
        "WITH candidates AS (
           SELECT b.flow_id,u.membership_expires_at AS expiry,
             CASE WHEN b.expiry_series THEN ceil(extract(epoch FROM (u.membership_expires_at-now()))/86400)::int ELSE -1 END AS day
           FROM telegram_registrations b JOIN users u USING(user_id)
           JOIN telegram_settings t USING(bot_id) CROSS JOIN site_rules s
           WHERE t.running AND t.revision=$3 AND t.poller=$2 AND t.lease_until>now() AND t.bot_id=$1
             AND b.expiry_opt_in AND b.community_frozen_at IS NULL AND b.community_grace_until IS NULL AND NOT s.maintenance
             AND u.disabled_at IS NULL AND u.erased_at IS NULL AND NOT u.is_operator
             AND u.membership_expires_at>now()-interval '24 hours'
             AND u.membership_expires_at<=now()+interval '30 days'
             AND extract(hour FROM now() AT TIME ZONE 'Asia/Shanghai')::int BETWEEN $5 AND $6
             AND (b.expiry_series OR (u.membership_expires_at IS DISTINCT FROM b.reminded_for AND
                u.membership_expires_at>now() AND u.membership_expires_at<=now()+make_interval(days=>$4)))
         ), due AS (
           SELECT * FROM candidates c WHERE (c.day=-1 OR c.day=ANY($7))
             AND NOT EXISTS (SELECT FROM telegram_outbox d WHERE d.flow_id=c.flow_id
                AND d.reminder_for=c.expiry AND d.reminder_day=c.day)
           ORDER BY expiry,flow_id LIMIT 64
         ), queued AS (
           INSERT INTO telegram_outbox(flow_id,kind,reminder_for,reminder_day)
           SELECT flow_id,'expiry',expiry,day FROM due ON CONFLICT DO NOTHING
           RETURNING flow_id,reminder_for
         )
         UPDATE telegram_registrations b SET reminded_for=q.reminder_for
         FROM queued q WHERE b.flow_id=q.flow_id"
    ).bind(bot).bind(poller).bind(revision).bind(menu.lead_days)
        .bind(menu.hour).bind(menu.end_hour-1).bind(&menu.services.reminder_days).execute(conn).await?;
    Ok(result.rows_affected())
}

#[derive(sqlx::FromRow)]
struct Reminder {
    username: String,
    expiry: DateTime<Utc>,
    balance: i64,
    points: bool,
    day: i32,
}

impl Poll<'_> {
    pub(super) async fn reminder_card(
        &self,
        conn: &mut PgConnection,
        delivery: Uuid,
        flow: Uuid,
        chat: i64,
    ) -> Result<Option<Value>, Error> {
        let menu = self.settings.menu();
        if !menu.on(menu::Feature::Remind) {
            return Ok(None);
        }
        let item:Option<Reminder>=sqlx::query_as(
            "SELECT u.username,d.reminder_for AS expiry,u.points_balance AS balance,s.points_enabled AS points,d.reminder_day AS day
             FROM telegram_outbox d JOIN telegram_registrations b USING(flow_id) JOIN users u USING(user_id)
             JOIN telegram_settings t USING(bot_id) CROSS JOIN site_rules s
             WHERE d.delivery_id=$1 AND d.state='sending' AND b.flow_id=$2 AND b.chat_id=$3
               AND t.running AND t.poller=$4 AND t.revision=$5 AND t.lease_until>clock_timestamp()
               AND b.expiry_opt_in AND b.community_frozen_at IS NULL AND b.community_grace_until IS NULL
               AND NOT s.maintenance AND u.disabled_at IS NULL AND u.erased_at IS NULL AND NOT u.is_operator
               AND u.membership_expires_at=d.reminder_for
               AND extract(hour FROM now() AT TIME ZONE 'Asia/Shanghai')::int BETWEEN $6 AND $7
               AND CASE WHEN b.expiry_series THEN d.reminder_day=ANY($8)
                 AND d.reminder_day=ceil(extract(epoch FROM (d.reminder_for-now()))/86400)
                 ELSE d.reminder_day=-1 AND d.reminder_for>now() AND d.reminder_for<=now()+make_interval(days=>$9) END"
        ).bind(delivery).bind(flow).bind(chat).bind(self.id).bind(self.settings.revision)
            .bind(menu.hour).bind(menu.end_hour-1).bind(&menu.services.reminder_days).bind(menu.lead_days)
            .fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
        let Some(r) = item else { return Ok(None) };
        let site = pg::accounts::rules(conn).await?;
        let text = if r.day == 0 {
            format!(
                "{}，你的 {} 会员已于 {} 到期。请及时续期或联系管理员。",
                cards::clip(&r.username, 60),
                cards::clip(&site.name, 80),
                menu::local_time(r.expiry)
            )
        } else {
            menu.reminder(
                &site,
                &menu::Person {
                    name: &r.username,
                    expiry: Some(r.expiry),
                    balance: r.balance,
                },
                r.points,
            )
        };
        let buttons = self.bound_buttons(flow, chat)?;
        let mut actions = vec![];
        if r.points && menu.on(menu::Feature::Renew) {
            actions.push(buttons.action("积分续期", "renew"));
        }
        if menu.services.vouchers {
            actions.push(buttons.action("使用续期码", "voucher"));
        }
        let mut rows = vec![];
        if !actions.is_empty() {
            rows.push(actions);
        }
        rows.push(vec![
            buttons.action("打开菜单", "home"),
            buttons.action("退订提醒", "unsubscribe"),
        ]);
        Ok(Some(cards::card(format!("{text}\n（北京时间）"), rows)))
    }
}
