//! Process authoritative membership transitions in the same transaction as
//! the update offset. Reconcile missed events with a bounded queue of probes.
use super::*;
use community::{Check, Effect, Observation};

pub(super) struct Event {
    chat: i64,
    bit: i16,
    date: i64,
    joined: bool,
}

impl Event {
    pub(super) fn parse(update: &Value, settings: &Settings) -> Option<Self> {
        if !settings.enabled {
            return None;
        }
        let changed = update.get("chat_member")?;
        let date = changed["date"].as_i64()?;
        if date < settings.enabled_at?.timestamp() || date > Utc::now().timestamp() + 60 {
            return None;
        }
        let room = changed["chat"]["id"].as_i64()?;
        let [channel, group] = settings.community().ids();
        let bit = match changed["chat"]["type"].as_str()? {
            "channel" if channel == Some(room) => community::CHANNEL,
            "group" | "supergroup" if group == Some(room) => community::GROUP,
            _ => return None,
        };
        // 'from' may be an administrator. Only the subject of the update counts.
        let before = &changed["old_chat_member"];
        let after = &changed["new_chat_member"];
        let chat = after["user"]["id"].as_i64()?;
        if !(1..=MAX_TELEGRAM_ID).contains(&chat)
            || before["user"]["id"].as_i64() != Some(chat)
            || before["user"]["is_bot"] != false
            || after["user"]["is_bot"] != false
        {
            return None;
        }
        let joined = community::joined(after)?;
        (joined != community::joined(before)?).then_some(Self {
            chat,
            bit,
            date,
            joined,
        })
    }
}

// A recheck can resume registration/binding, never replay a purchase, daily
// reward or any other account action. Old keyboards keep their normal expiry.
pub(super) fn retry<'a>(buttons: &Buttons<'_>, input: Input<'a>) -> Input<'a> {
    let Input::Callback(raw) = input else {
        return input;
    };
    match buttons.decode(raw) {
        Some(data) if data.starts_with("join:invite:") => Input::Invitation(&data[12..]),
        Some("join:home") => Input::Start,
        Some("join:register" | "register") => Input::Register,
        Some("join:bind" | "bind") => Input::Bind,
        _ => input,
    }
}

impl State {
    async fn probe_wait(&self) -> Option<Duration> {
        self.probe_after
            .lock()
            .await
            .and_then(|at| at.checked_duration_since(Instant::now()))
    }

    // Only a fresh Telegram response can extend the deadline. Reusing the
    // rounded seconds from a deferred check would keep a busy bot waiting.
    async fn note_limit(&self, seconds: u32) {
        let until = Instant::now() + Duration::from_secs(seconds.into());
        let mut deadline = self.probe_after.lock().await;
        *deadline = (*deadline).max(Some(until));
    }
}

impl Poll<'_> {
    pub(super) async fn check_member(
        &self,
        state: &State,
        chat: i64,
        admin: &community::AdminChecks,
    ) -> Check {
        let policy = self.settings.community();
        if !self.settings.enabled || !policy.active() {
            return Check::default();
        }
        if let Some(wait) = state.probe_wait().await {
            return Check {
                unknown: policy.mask(),
                retry_after: Some(wait.as_secs() as u32 + 1),
                ..Check::default()
            };
        }
        let result = policy
            .verify_with(self.client(), &self.token, self.binding.bot, chat, admin)
            .await;
        if let Some(seconds) = result.retry_after {
            state.note_limit(seconds).await;
        }
        result
    }

    pub(super) async fn blocked(
        &self,
        conn: &mut PgConnection,
        buttons: &Buttons<'_>,
        input: Input<'_>,
        checked: Check,
        effect: &Effect,
    ) -> Result<Value, pg::Error> {
        // Withdrawing consent remains possible during a community hold.
        // Never replay another action or accept an unsigned callback here.
        if let (Some(user), Some(flow)) = (effect.user, effect.flow) {
            use pg::telegram::Preference;
            let scoped = Buttons {
                scope: Some(flow),
                ..*buttons
            };
            let action = match input {
                Input::Command(action, _) => Some(action),
                Input::Callback(raw) => scoped.decode(raw),
                _ => None,
            };
            let choice = match action {
                Some("unsubscribe") => Some((
                    Preference::Expiry {
                        enabled: false,
                        series: false,
                    },
                    "已退订到期提醒。",
                )),
                Some("news_off") => Some((Preference::Announcements(false), "已退订站点通知。")),
                Some("board_off") => Some((Preference::Leaderboard(false), "已退出匿名积分榜。")),
                Some("auto_off") => Some((Preference::AutoRenew(None), "已关闭到期自动续期。")),
                _ => None,
            };
            if let Some((choice, confirmation)) = choice {
                choice.apply(conn, user, flow).await?;
                return Ok(cards::card(confirmation, vec![]));
            }
        }
        Ok(self
            .settings
            .community()
            .card(buttons, checked, input, effect))
    }

    pub(super) async fn event(
        &self,
        state: &mut State,
        event: Event,
        next: i64,
    ) -> Result<(), Error> {
        let mut conn = self.runtime.pg().acquire().await?;
        let mut tx = conn.begin().await.map_err(pg::Error::from)?;
        self.advance(&mut tx, next, false).await?;
        let effect = if event.joined {
            // A return ends the old absence even if a second departure is
            // queued in this very batch. Do not restore access until every
            // required membership has been checked against the live API.
            sqlx::query(
                "UPDATE telegram_registrations SET community_next_at=now(),
                 community_delete_at=CASE WHEN community_missing<>$3 THEN community_delete_at END,
                 community_missing=CASE WHEN community_missing=3 THEN (3-$3)::smallint ELSE community_missing END
                 WHERE bot_id=$1 AND chat_id=$2 AND user_id IS NOT NULL AND telegram_binding_required(user_id)
                   AND date_trunc('second',coalesce(community_checked_at,registered_at))<=to_timestamp($4)",
            )
            .bind(self.binding.bot)
            .bind(event.chat)
            .bind(event.bit)
            .bind(event.date as f64)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
            Effect::default()
        } else {
            community::apply(
                &mut tx,
                &self.settings,
                event.chat,
                Observation::Departed {
                    bit: event.bit,
                    date: event.date,
                },
            )
            .await?
        };
        tx.commit().await.map_err(pg::Error::from)?;
        drop(conn);
        let check = Check {
            missing: effect.missing,
            ..Check::default()
        };
        self.notice(state, event.chat, &effect, check).await
    }

    async fn notice(
        &self,
        state: &mut State,
        chat: i64,
        effect: &Effect,
        check: Check,
    ) -> Result<(), Error> {
        let policy = self.settings.community();
        if policy.notify
            && effect.suspended
            && effect.verified
            && let Some(flow) = effect.flow
        {
            let mut buttons = self.bound_buttons(flow, chat)?;
            buttons.scope = None;
            let card = policy.card(&buttons, check, Input::Start, effect);
            let kind = if effect.grace_until.is_some() {
                Kind::Grace
            } else {
                Kind::Suspension
            };
            self.send(state, chat, None, card, Some(flow), kind).await?;
        }
        Ok(())
    }

    pub(super) async fn check_delivery(
        &self,
        state: &mut State,
        chat: i64,
        flow: Uuid,
    ) -> Result<bool, Error> {
        if !self.settings.enabled || !self.settings.community().active() {
            return Ok(true);
        }
        if self.settings.new_users_only {
            let mut conn = self.runtime.pg().acquire().await?;
            let exempt:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM telegram_registrations WHERE flow_id=$1 AND chat_id=$2 AND user_id IS NOT NULL AND NOT telegram_binding_required(user_id))")
                .bind(flow).bind(chat).fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
            if exempt {
                return Ok(true);
            }
        }
        self.probe(state, chat, flow, false).await
    }

    async fn probe(
        &self,
        state: &mut State,
        chat: i64,
        flow: Uuid,
        due: bool,
    ) -> Result<bool, Error> {
        let result = self
            .check_member(state, chat, &community::AdminChecks::default())
            .await;
        let mut conn = self.runtime.pg().acquire().await?;
        let mut tx = conn.begin().await.map_err(pg::Error::from)?;
        let locked=sqlx::query("UPDATE telegram_settings SET lease_until=clock_timestamp()+interval '45 seconds'
            WHERE singleton AND enabled AND poller=$1 AND revision=$2 AND lease_until>clock_timestamp()")
            .bind(self.id).bind(self.settings.revision).execute(&mut *tx).await.map_err(pg::Error::from)?;
        if locked.rows_affected() != 1 {
            return Err(pg::Error::Conflict.into());
        }
        let effect = community::apply(
            &mut tx,
            &self.settings,
            chat,
            Observation::Review { flow, result, due },
        )
        .await?;
        tx.commit().await.map_err(pg::Error::from)?;
        drop(conn);
        self.notice(state, chat, &effect, result).await?;
        Ok(effect.flow == Some(flow) && result.passed())
    }

    pub(super) async fn review(&self, state: &mut State) -> Result<bool, Error> {
        if state.probe_wait().await.is_some() {
            return Ok(false);
        }
        let mut conn = self.runtime.pg().acquire().await?;
        let rows:Vec<(Uuid,i64,bool)>=sqlx::query_as(
            "SELECT b.flow_id,b.chat_id,coalesce(b.community_delete_at<=statement_timestamp(),false)
             FROM telegram_registrations b JOIN users u USING(user_id)
             WHERE b.bot_id=$1 AND b.community_next_at<=statement_timestamp() AND u.disabled_at IS NULL
               AND u.erased_at IS NULL AND NOT u.is_operator AND telegram_binding_required(u.user_id)
             ORDER BY b.community_next_at,b.flow_id LIMIT 5")
             .bind(self.binding.bot).fetch_all(&mut *conn).await.map_err(pg::Error::from)?;
        drop(conn);
        let more = rows.len() > 4;
        for (flow, chat, due) in rows.into_iter().take(4) {
            self.probe(state, chat, flow, due).await?;
            if state.probe_wait().await.is_some() {
                return Ok(false);
            }
        }
        Ok(more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_limits_keep_the_longest_deadline_and_waiters_do_not_extend_it() {
        let state = State::default();
        assert_eq!(state.probe_wait().await, None);
        tokio::join!(
            state.note_limit(30),
            state.note_limit(60),
            state.note_limit(1)
        );
        let until = state.probe_after.lock().await.unwrap();
        assert!(until > Instant::now() + Duration::from_secs(50));
        for _ in 0..10 {
            assert!(state.probe_wait().await.is_some());
        }
        assert_eq!(*state.probe_after.lock().await, Some(until));
        *state.probe_after.lock().await = Some(Instant::now() - Duration::from_secs(1));
        assert_eq!(state.probe_wait().await, None);
    }
}
