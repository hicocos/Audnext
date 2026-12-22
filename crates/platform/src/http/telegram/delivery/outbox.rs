//! Store recipient and event references. Claim one row without holding a
//! connection during Telegram I/O. Recheck membership, audience, authorization,
//! ticket revision and the poll lease before constructing the actual message.
use super::*;
use chrono::DateTime;

#[derive(sqlx::FromRow)]
struct Job {
    delivery_id: Uuid,
    flow_id: Uuid,
    chat_id: i64,
    kind: String,
    attempts: i16,
}

#[derive(sqlx::FromRow)]
struct Content {
    body: Option<String>,
    feedback_id: Option<Uuid>,
    feedback_revision: Option<i64>,
    message: Option<String>,
    status: Option<String>,
    reply: Option<String>,
    username: Option<String>,
    renewed_until: Option<DateTime<Utc>>,
    reward: Option<i32>,
}

impl Job {
    async fn claim(poll: &Poll<'_>, conn: &mut PgConnection) -> Result<Option<Self>, pg::Error> {
        Ok(sqlx::query_as(
            "WITH item AS (
                SELECT d.delivery_id,b.chat_id FROM telegram_outbox d JOIN telegram_registrations b USING(flow_id)
                JOIN telegram_settings t USING(bot_id)
                WHERE t.running AND t.revision=$1 AND t.poller=$2 AND t.lease_until>now()
                  AND d.state='queued' AND d.attempts<6 AND d.due_at<=now()
                ORDER BY d.due_at,d.delivery_id LIMIT 1 FOR UPDATE OF d SKIP LOCKED
             )
             UPDATE telegram_outbox d SET state='sending',attempts=d.attempts+1,due_at=now()+interval '2 minutes'
             FROM item i WHERE i.delivery_id=d.delivery_id
             RETURNING d.delivery_id,d.flow_id,d.kind,d.attempts,i.chat_id"
        ).bind(poll.settings.revision).bind(poll.id).fetch_optional(conn).await?)
    }

    async fn content(
        &self,
        poll: &Poll<'_>,
        conn: &mut PgConnection,
    ) -> Result<Option<Content>, pg::Error> {
        let services = &poll.settings.menu().services;
        let allowed = match self.kind.as_str() {
            "reader" => services.requests,
            "operator" => services.ticket_admin && services.requests,
            "broadcast" => services.announcements,
            "renewed" | "referral" => true,
            _ => false,
        };
        if !allowed {
            return Ok(None);
        }
        Ok(sqlx::query_as(
            "SELECT d.feedback_id,d.feedback_revision,d.renewed_until,r.reward,c.body,f.message,f.status,f.reply,author.username
             FROM telegram_outbox d JOIN telegram_registrations b USING(flow_id)
             JOIN users u ON u.user_id=b.user_id JOIN telegram_settings t ON t.bot_id=b.bot_id
             LEFT JOIN telegram_referrals r ON r.invite_id=d.referral_id AND r.referrer=b.user_id
             LEFT JOIN feedback f ON f.feedback_id=d.feedback_id AND f.category='request' AND f.revision=d.feedback_revision
             LEFT JOIN users author ON author.user_id=f.user_id
             LEFT JOIN telegram_broadcasts c ON c.broadcast_id=d.broadcast_id AND c.confirmed_at IS NOT NULL
             WHERE d.delivery_id=$1 AND d.state='sending' AND d.attempts=$2 AND d.created_at>now()-interval '7 days'
               AND b.flow_id=$3 AND t.running AND t.revision=$4 AND t.poller=$5 AND t.lease_until>clock_timestamp()
               AND b.community_frozen_at IS NULL AND b.community_grace_until IS NULL AND u.disabled_at IS NULL AND u.erased_at IS NULL
               AND CASE WHEN d.kind='operator' THEN
                   u.is_operator AND EXISTS(SELECT FROM telegram_operators o WHERE o.flow_id=b.flow_id)
                   AND f.status='open' AND f.admin_hidden_revision IS DISTINCT FROM f.revision
                 ELSE NOT u.is_operator AND (u.membership_expires_at IS NULL OR u.membership_expires_at>now()) AND
                   CASE d.kind
                    WHEN 'reader' THEN f.user_id=u.user_id AND f.reader_hidden_revision IS DISTINCT FROM f.revision
                    WHEN 'broadcast' THEN b.announcements AND CASE c.audience
                        WHEN 'active' THEN true WHEN 'permanent' THEN u.membership_expires_at IS NULL
                        WHEN 'expiring' THEN u.membership_expires_at<=now()+interval '7 days' ELSE false END
                    WHEN 'referral' THEN r.reward>0
                    WHEN 'renewed' THEN d.renewed_until=u.membership_expires_at ELSE false END
                 END"
        ).bind(self.delivery_id).bind(self.attempts).bind(self.flow_id).bind(poll.settings.revision)
            .bind(poll.id).fetch_optional(conn).await?)
    }

    fn card(&self, poll: &Poll<'_>, item: Content) -> Result<Value, Error> {
        let buttons = poll.bound_buttons(self.flow_id, self.chat_id)?;
        let mut rows = vec![];
        let text = match self.kind.as_str() {
            "broadcast" => {
                rows.push(vec![buttons.action("退订通知", "news_off")]);
                format!("📢 站点通知\n\n{}", item.body.ok_or(pg::Error::Schema)?)
            }
            "referral" => format!(
                "🎁 你的好友已完成注册和绑定，邀请奖励 {} 分已到账。",
                item.reward.ok_or(pg::Error::Schema)?
            ),
            "renewed" => format!(
                "✅ 已使用积分自动续期 30 天\n\n新有效期至 {}（北京时间）。",
                menu::local_time(item.renewed_until.ok_or(pg::Error::Schema)?)
            ),
            "operator" => {
                rows = member::tickets::actions(
                    &buttons,
                    item.feedback_id.ok_or(pg::Error::Schema)?,
                    item.feedback_revision.ok_or(pg::Error::Schema)?,
                    true,
                );
                format!(
                    "📮 收到新的求书工单\n读者  {}\n\n{}",
                    cards::clip(&item.username.unwrap_or_default(), 60),
                    item.message.unwrap_or_default()
                )
            }
            _ => {
                let id = item.feedback_id.ok_or(pg::Error::Schema)?;
                let state = match item.status.as_deref() {
                    Some("resolved") => "已完成",
                    Some("working") => "已受理",
                    _ => "待处理",
                };
                rows.push(vec![
                    buttons.action("查看工单", &format!("ticket:{}", id.simple())),
                    cards::link(
                        "网页查看",
                        format!("{}/app/#/reader/personal?tab=feedback", poll.origin),
                    ),
                ]);
                let mut text = format!(
                    "📮 求书工单 · {state}\n\n《{}》",
                    cards::clip(
                        item.message
                            .as_deref()
                            .unwrap_or("")
                            .lines()
                            .next()
                            .unwrap_or(""),
                        120
                    )
                );
                if let Some(reply) = item.reply {
                    text.push_str(&format!("\n\n管理员回复\n{}", cards::clip(&reply, 1000)))
                }
                text
            }
        };
        rows.push(vec![buttons.action("返回首页", "home")]);
        Ok(cards::card(text, rows))
    }

    async fn finish(
        &self,
        poll: &Poll<'_>,
        status: &str,
        code: Option<&str>,
        wait: u32,
    ) -> Result<(), pg::Error> {
        let mut conn = poll.runtime.pg().acquire().await?;
        sqlx::query(
            "UPDATE telegram_outbox SET state=$1,error_code=$2,due_at=now()+make_interval(secs=>$3)
             WHERE delivery_id=$4 AND state='sending' AND attempts=$5",
        )
        .bind(status)
        .bind(code)
        .bind(f64::from(wait))
        .bind(self.delivery_id)
        .bind(self.attempts)
        .execute(&mut *conn)
        .await?;
        Ok(())
    }
}

impl Poll<'_> {
    pub(super) async fn dispatch(&self, state: &mut State) -> Result<bool, Error> {
        let mut conn = self.runtime.pg().acquire().await?;
        let job = Job::claim(self, &mut conn).await?;
        drop(conn);
        let Some(job) = job else { return Ok(false) };
        if job.kind != "operator" && !self.check_delivery(state, job.chat_id, job.flow_id).await? {
            job.finish(
                self,
                if job.attempts < 6 {
                    "queued"
                } else {
                    "skipped"
                },
                Some("community"),
                300,
            )
            .await?;
            return Ok(true);
        }
        state.pace(job.chat_id).await;
        let mut conn = self.runtime.pg().acquire().await?;
        let card = if job.kind == "expiry" {
            self.reminder_card(&mut conn, job.delivery_id, job.flow_id, job.chat_id)
                .await?
        } else {
            job.content(self, &mut conn)
                .await?
                .map(|item| job.card(self, item))
                .transpose()?
        };
        drop(conn);
        let Some(card) = card else {
            job.finish(self, "skipped", None, 0).await?;
            return Ok(true);
        };
        match self
            .client()
            .deliver(&self.token, job.chat_id, None, card, self.settings.menu())
            .await
        {
            Ok(()) => {
                job.finish(self, "sent", None, 0).await?;
                self.record_sent(state, job.chat_id).await?;
            }
            Err(err) => {
                let retry =
                    job.attempts < 6 && matches!(err.code, "network" | "limited" | "upstream");
                let wait = err
                    .retry_after
                    .unwrap_or(10 * (1u32 << job.attempts.min(6)));
                job.finish(
                    self,
                    if retry { "queued" } else { "failed" },
                    Some(err.code),
                    wait,
                )
                .await?;
                if matches!(err.code, "token" | "limited" | "network" | "upstream") {
                    return Err(err.into());
                }
            }
        }
        Ok(true)
    }
}
