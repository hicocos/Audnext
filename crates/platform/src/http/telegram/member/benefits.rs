//! User choices always apply to the current binding. No points can be spent,
//! referral issued, or subscription started by rendering a menu.
use super::*;
use pg::identity;

#[derive(sqlx::FromRow)]
struct Referral {
    invite_id: Uuid,
    legacy_until: DateTime<Utc>,
    membership_days: i32,
    reward: i32,
    token_hash: Vec<u8>,
}

impl Panel<'_> {
    pub(super) async fn points(&self, conn: &mut PgConnection) -> Result<Value, pg::Error> {
        let (earned,last):(String,Option<NaiveDate>)=sqlx::query_as(
            "SELECT coalesce(sum(delta) FILTER(WHERE delta>0),0)::text,max(reward_date) FILTER(WHERE kind='checkin')
             FROM membership_point_events WHERE user_id=$1"
        ).bind(self.user).fetch_one(&mut *conn).await?;
        let progress = membership::rewards::progress(conn, self.user, None).await?;
        let mut text = format!(
            "💎 我的积分\n\n可用余额   {} 分\n累计获得   {earned} 分\n连续签到   {} 天",
            self.view.person.balance, progress.streak
        );
        if let Some(day) = last {
            text.push_str(&format!("\n最近签到   {day}"))
        }
        let events:Vec<(String,i64,DateTime<Utc>)>=sqlx::query_as(
            "SELECT CASE WHEN EXISTS (SELECT FROM telegram_referrals r WHERE r.invite_id=e.idempotency_key AND r.referrer=e.user_id)
                         THEN 'referral' ELSE kind END,delta,created_at FROM membership_point_events e WHERE user_id=$1 AND delta<>0
             ORDER BY created_at DESC,idempotency_key DESC LIMIT 5"
        ).bind(self.user).fetch_all(conn).await?;
        if !events.is_empty() {
            text.push_str("\n\n近期明细")
        }
        for (kind, amount, at) in events {
            let label = match kind.as_str() {
                "checkin" => "签到",
                "listening" => "听书任务",
                "renew" => "积分续期",
                "referral" => "好友邀请",
                _ => "积分调整",
            };
            text.push_str(&format!("\n{}  {label}  {amount:+}", local_time(at)));
        }
        let mut row = vec![];
        if self.enabled(Checkin) && !progress.checked_in {
            row.push(
                self.buttons
                    .action("每日签到", &format!("checkin:{}", self.view.day)),
            )
        }
        if self.enabled(Renew) {
            row.push(self.buttons.action("积分续期", "renew"))
        }
        let rows = if row.is_empty() { vec![] } else { vec![row] };
        Ok(self.answer(text, rows))
    }

    pub(super) async fn news(
        &self,
        conn: &mut PgConnection,
        name: &str,
    ) -> Result<Value, pg::Error> {
        let mut on = self.view.announcements;
        if name != "news" {
            on = name == "news_on";
            Preference::Announcements(on)
                .apply(conn, self.user, self.flow)
                .await?;
        }
        let rows = if on {
            vec![vec![self.buttons.action("退订通知", "news_off")]]
        } else if self.menu.services.announcements
            && self.view.active
            && !self.view.site.maintenance
        {
            vec![vec![self.buttons.action("订阅站点通知", "news_on")]]
        } else {
            vec![]
        };
        let status = if on { "已订阅" } else { "未订阅" };
        let tip = if !self.menu.services.announcements {
            "站点已暂停发送公告，仍可退订。"
        } else if on {
            "可在下方退订，或发送「退订通知」。到期提醒和工单回复不受影响。"
        } else {
            "已关闭站点公告。需要时可在下方重新订阅。"
        };
        Ok(self.answer(format!("站点通知 · {status}\n\n{tip}"), rows))
    }

    pub(super) async fn board(
        &self,
        conn: &mut PgConnection,
        name: &str,
    ) -> Result<Value, pg::Error> {
        let mut joined = self.view.leaderboard;
        if name != "board" {
            joined = name == "board_on";
            Preference::Leaderboard(joined)
                .apply(conn, self.user, self.flow)
                .await?;
            if !joined {
                return Ok(self.info("已退出匿名积分榜。"));
            }
        }
        let available = self.view.active
            && !self.view.site.maintenance
            && self.view.policy.enabled
            && self.menu.services.leaderboard;
        let mut text =
            String::from("🏆 匿名积分榜\n\n按累计获得积分排序，只显示自愿参与的读者和匿名编号。");
        if available {
            let entries:Vec<(Uuid,String)>=sqlx::query_as(
                "SELECT b.flow_id,coalesce(sum(e.delta) FILTER(WHERE e.delta>0),0)::text
                 FROM telegram_registrations b JOIN users u USING(user_id)
                 LEFT JOIN membership_point_events e USING(user_id)
                 WHERE b.bot_id=$1 AND b.leaderboard AND b.community_frozen_at IS NULL AND b.community_grace_until IS NULL AND NOT u.is_operator
                   AND u.erased_at IS NULL AND u.disabled_at IS NULL
                   AND (u.membership_expires_at IS NULL OR u.membership_expires_at>now())
                 GROUP BY b.flow_id ORDER BY coalesce(sum(e.delta) FILTER(WHERE e.delta>0),0) DESC,b.flow_id LIMIT $2"
            ).bind(self.buttons.binding.bot).bind(self.menu.services.leaderboard_limit).fetch_all(conn).await?;
            if entries.is_empty() {
                text.push_str("\n\n暂无参与者。");
            }
            for (index, (id, total)) in entries.iter().enumerate() {
                let tag = hmac::sign(&self.buttons.key.signing, format!("board:{id}").as_bytes());
                let who = if *id == self.flow {
                    "我".into()
                } else {
                    format!(
                        "读者 {:02X}{:02X}{:02X}",
                        tag.as_ref()[0],
                        tag.as_ref()[1],
                        tag.as_ref()[2]
                    )
                };
                text.push_str(&format!("\n{}.  {who}   {total} 分", index + 1));
            }
        } else {
            text.push_str("\n\n排行榜已暂停。")
        }
        let button = if joined {
            self.buttons.action("退出排行榜", "board_off")
        } else {
            self.buttons.action("自愿加入排行榜", "board_on")
        };
        Ok(self.answer(text, vec![vec![button]]))
    }

    pub(super) async fn referral(&self, conn: &mut PgConnection) -> Result<Value, pg::Error> {
        let s = &self.menu.services;
        let existing:Option<Referral>=sqlx::query_as(
            "SELECT i.invite_id,i.legacy_until,i.membership_days,r.reward,i.token_hash
             FROM telegram_referrals r JOIN invite_state i USING(invite_id) WHERE r.referrer=$1 AND i.status='active'
             ORDER BY r.created_at DESC LIMIT 1"
        ).bind(self.user).fetch_optional(&mut *conn).await?;
        let key = &self.buttons.key.invites;
        let (code, until, days, reward) = if let Some(Referral {
            invite_id: id,
            legacy_until: until,
            membership_days: days,
            reward,
            token_hash: stored,
        }) = existing
        {
            let code = identity::invitation_code(key, id);
            if stored != identity::digest(&code) {
                return Ok(self.info("当前邀请码无法重新显示，请联系管理员。"));
            }
            (code, until, days, reward)
        } else {
            let count:i64=sqlx::query_scalar(
                "SELECT count(*) FROM telegram_referrals WHERE referrer=$1 AND created_at>=
                (date_trunc('month',now() AT TIME ZONE 'Asia/Shanghai') AT TIME ZONE 'Asia/Shanghai')"
            ).bind(self.user).fetch_one(&mut *conn).await?;
            if count >= i64::from(s.referral_limit) {
                return Ok(self.info(format!("本月已达到 {} 次邀请上限。", s.referral_limit)));
            }
            let id = Uuid::new_v4();
            let group = self.view.site.default_group_id;
            accounts::groups::require_reader_group(
                conn,
                group,
                accounts::groups::Enrollment::RegistrationDefault,
            )
            .await?;
            let code = identity::invitation_code(key, id);
            let reward = if self.view.policy.enabled {
                s.referral_reward
            } else {
                0
            };
            sqlx::query(
                "INSERT INTO invite_batches(batch_id,created_by,note,quantity,generated,group_id,membership_days)
                 VALUES($1,$2,'读者邀请',1,1,$3,$4)"
            ).bind(id).bind(self.user).bind(group).bind(s.referral_days).execute(&mut *conn).await?;
            let until=sqlx::query_scalar(
                "INSERT INTO invitations(invite_id,token_hash,created_by,batch_id,position,group_id,membership_days,can_download,max_uses,legacy_until)
                 VALUES($1,$2,$3,$1,1,$4,$5,false,1,now()+make_interval(days=>$6)) RETURNING legacy_until"
            ).bind(id).bind(identity::digest(&code).as_slice()).bind(self.user).bind(group).bind(s.referral_days).bind(s.referral_valid_days).fetch_one(&mut *conn).await?;
            sqlx::query(
                "INSERT INTO telegram_referrals(invite_id,referrer,reward) VALUES($1,$2,$3)",
            )
            .bind(id)
            .bind(self.user)
            .bind(reward)
            .execute(&mut *conn)
            .await?;
            accounts::groups::touch(conn, group).await?;
            accounts::audit(
                &mut *conn,
                Some(self.user),
                Some(self.user),
                "telegram_referral_created",
                json!({"invite_id":id,"reward":reward}),
            )
            .await?;
            (code, until, s.referral_days, reward)
        };
        let mut text = format!(
            "🎁 好友邀请\n\n邀请码  {code}\n截止时间  {}\n好友会员期限  {days} 天\n\n限用一次。未使用前再次领取会显示同一个码。",
            local_time(until)
        );
        if reward > 0 {
            text.push_str(&format!(
                "\n好友注册时同时绑定 Telegram，可获得 {reward} 分邀请奖励。"
            ));
        }
        let mut rows = vec![vec![
            json!({"text":"复制邀请码","copy_text":{"text":code}}),
            json!({"text":"复制网页邀请","copy_text":{"text":format!("{}/app/#invite={code}",self.view.origin)}}),
        ]];
        if self.menu.on(Register) {
            let bot: String =
                sqlx::query_scalar("SELECT username FROM telegram_settings WHERE singleton")
                    .fetch_one(conn)
                    .await?;
            rows.push(vec![json!({"text":"复制机器人邀请","copy_text":{"text":format!("https://t.me/{bot}?start=invite_{code}")}})]);
        }
        Ok(self.answer(text, rows))
    }
}
