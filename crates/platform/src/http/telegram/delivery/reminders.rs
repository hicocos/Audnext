//! Readers explicitly subscribe in their own private chat. A marker on the
//! binding deduplicates the current expiry across restarts and operator edits.
use super::*;
use chrono::DateTime;

#[derive(sqlx::FromRow)]
struct Reminder {
    flow_id: Uuid,
    chat_id: i64,
    username: String,
    expiry: DateTime<Utc>,
    balance: i64,
    points: bool,
}

impl Poll<'_> {
    pub(super) async fn remind(&self, state: &mut State) -> Result<bool, Error> {
        let menu = self.settings.menu();
        let mut conn = self.runtime.pg().acquire().await?;
        let row:Option<Reminder>=sqlx::query_as(
            "WITH item AS (
                SELECT b.flow_id,u.username,u.membership_expires_at AS expiry,u.points_balance AS balance,
                       s.points_enabled AS points
                FROM telegram_registrations b JOIN users u USING(user_id) CROSS JOIN site_rules s
                WHERE b.bot_id=$1 AND b.expiry_opt_in AND b.community_frozen_at IS NULL AND NOT s.maintenance
                  AND NOT u.is_operator AND u.disabled_at IS NULL AND u.erased_at IS NULL
                  AND u.membership_expires_at>now() AND u.membership_expires_at<=now()+make_interval(days=>$4)
                  AND u.membership_expires_at IS DISTINCT FROM b.reminded_for
                  AND extract(hour FROM now() AT TIME ZONE 'Asia/Shanghai')::int BETWEEN $5 AND $6
                  AND EXISTS (SELECT FROM telegram_settings WHERE enabled AND poller=$2 AND revision=$3 AND lease_until>now())
                ORDER BY u.membership_expires_at,b.flow_id LIMIT 1 FOR UPDATE OF b SKIP LOCKED
             )
             UPDATE telegram_registrations b SET reminded_for=i.expiry FROM item i WHERE i.flow_id=b.flow_id
             RETURNING b.flow_id,b.chat_id,i.username,i.expiry,i.balance,i.points"
        ).bind(self.binding.bot).bind(self.id).bind(self.settings.revision)
            .bind(menu.lead_days).bind(menu.hour).bind(menu.end_hour-1)
            .fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
        let Some(r) = row else { return Ok(false) };
        let site = pg::accounts::rules(&mut conn).await?;
        drop(conn);
        if !self.check_delivery(state, r.chat_id, r.flow_id).await? {
            let mut conn = self.runtime.pg().acquire().await?;
            sqlx::query("UPDATE telegram_registrations SET reminded_for=NULL WHERE flow_id=$1 AND reminded_for=$2")
                .bind(r.flow_id).bind(r.expiry).execute(&mut *conn).await.map_err(pg::Error::from)?;
            return Ok(false);
        }
        let buttons = self.bound_buttons(r.flow_id, r.chat_id)?;
        let person = menu::Person {
            name: &r.username,
            expiry: Some(r.expiry),
            balance: r.balance,
        };
        let mut actions = vec![];
        if r.points && menu.on(menu::Feature::Renew) {
            actions.push(buttons.action("积分续期", "renew"));
        }
        actions.push(buttons.action("打开菜单", "home"));
        let card = cards::card(
            format!("{}\n（北京时间）", menu.reminder(&site, &person, r.points)),
            vec![actions, vec![buttons.action("退订提醒", "unsubscribe")]],
        );
        state.pace(r.chat_id).await;
        let result = self
            .send(
                state,
                r.chat_id,
                None,
                card,
                Some(r.flow_id),
                Kind::Reminder(r.expiry),
            )
            .await;
        // Retry an explicit rejection after the upstream's backoff. Do not
        // duplicate a reminder when delivery is ambiguous (e.g. timeout).
        if let Err(Error::Api(failure)) = &result
            && failure.retry_after.is_some()
        {
            let mut conn = self.runtime.pg().acquire().await?;
            sqlx::query("UPDATE telegram_registrations SET reminded_for=NULL WHERE flow_id=$1 AND reminded_for=$2")
                .bind(r.flow_id).bind(r.expiry).execute(&mut *conn).await.map_err(pg::Error::from)?;
        }
        result?;
        Ok(true)
    }
}
