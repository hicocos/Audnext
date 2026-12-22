//! Lease a single long poller across API replicas. Process each update in a
//! short transaction, with no database connection held while contacting Telegram.
mod checks;
mod limits;
mod outbox;
pub(super) mod reminders;
pub(super) mod renewals;
use std::time::Instant;

use super::*;
use cards::Buttons;
use chrono::Utc;
use commands::Input;
use sqlx::{Connection, PgConnection};
use std::collections::HashMap;
use tokio::{sync::watch, time::sleep};

const IDLE: Duration = Duration::from_secs(8);
const PACE: Duration = Duration::from_millis(1050);

pub(crate) async fn run(
    runtime: Runtime,
    origin: String,
    mut closed: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let id = Uuid::new_v4();
    let mut state = State::default();
    let service = runtime.telegram();
    loop {
        let delay = tokio::select! {
            biased;
            _=closed.changed()=>break,
            _=service.changed.notified()=>continue,
            result=poll(&runtime,&origin,id,&mut state)=>match result {
                Ok(delay)=>delay,
                Err(pg::Error::Missing|pg::Error::Conflict)=>IDLE,
                Err(err)=>{
                    tracing::warn!(event="telegram_unavailable",cause=err.category());
                    IDLE
                }
            },
        };
        if !delay.is_zero() {
            tokio::select! {
                _=closed.changed()=>break,
                _=service.changed.notified()=>{},
                _=sleep(delay)=>{},
            }
        }
    }
    // A crash leaves at most a short lease. Normal restarts release it now.
    if let Ok(mut conn) = runtime.pg().acquire().await {
        let _ = sqlx::query(
            "UPDATE telegram_settings SET poller=NULL,lease_until=NULL WHERE poller=$1",
        )
        .bind(id)
        .execute(&mut *conn)
        .await;
    }
    Ok(())
}

#[derive(Default)]
struct State {
    revision: i64,
    chats: HashMap<i64, Instant>,
    traffic: limits::Traffic,
    last_send: Option<Instant>,
    errors: u32,
    cleanup: Option<Instant>,
    reminders: Option<Instant>,
    renewals: Option<Instant>,
    deliveries_pending: bool,
    review_backlog: bool,
    probe_after: Option<Instant>,
}

enum Kind {
    Regular,
    Suspension,
    Grace,
}

struct Poll<'a> {
    runtime: &'a Runtime,
    origin: &'a str,
    id: Uuid,
    binding: Binding,
    settings: Settings,
    token: String,
}

async fn poll(
    runtime: &Runtime,
    origin: &str,
    id: Uuid,
    state: &mut State,
) -> Result<Duration, pg::Error> {
    let mut conn = runtime.pg().acquire().await?;
    let current: Option<Settings> = sqlx::query_as(
        "UPDATE telegram_settings s SET poller=$1,lease_until=now()+interval '45 seconds'
         WHERE s.singleton AND s.running
           AND (s.retry_at IS NULL OR s.retry_at<=now())
           AND (s.poller IS NULL OR s.poller=$1 OR s.lease_until<=now())
         RETURNING s.*",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    drop(conn);
    let Some(settings) = current else {
        *state = State::default();
        return Ok(IDLE);
    };
    let binding = settings.binding().ok_or(pg::Error::Schema)?;
    if state.revision != settings.revision {
        *state = State {
            revision: settings.revision,
            review_backlog: settings.enabled && settings.community().active(),
            ..State::default()
        };
    }
    let token = settings.token(runtime.telegram()).unwrap_or_default();
    let poll = Poll {
        runtime,
        origin,
        id,
        binding,
        settings,
        token,
    };
    match poll.cycle(state).await {
        Ok(()) => {
            state.errors = 0;
            Ok(Duration::ZERO)
        }
        Err(Error::Db(err)) => Err(err),
        Err(Error::Api(failure)) => {
            state.errors = state.errors.saturating_add(1);
            let delay = failure.retry_after.unwrap_or(match failure.code {
                "key" | "token" => 120,
                "conflict" => 60,
                "blocked" | "chat" => 30,
                _ => (1u32 << state.errors.min(6)).min(60),
            });
            poll.failed(failure, delay).await?;
            Ok(Duration::from_secs(delay.into()))
        }
    }
}

enum Error {
    Db(pg::Error),
    Api(Failure),
}
impl From<pg::Error> for Error {
    fn from(e: pg::Error) -> Self {
        Self::Db(e)
    }
}
impl From<Failure> for Error {
    fn from(e: Failure) -> Self {
        Self::Api(e)
    }
}

struct Incoming<'a> {
    chat: i64,
    input: Input<'a>,
    callback: Option<(&'a str, Option<i64>)>,
}
impl<'a> Incoming<'a> {
    fn parse(update: &'a Value, bot: i64, username: &str, enabled_at: i64) -> Option<Self> {
        let q = update.get("callback_query");
        let msg = if let Some(q) = q {
            &q["message"]
        } else {
            update.get("message")?
        };
        let sender = &q.unwrap_or(msg)["from"];
        let chat = msg["chat"]["id"]
            .as_i64()
            .filter(|n| (1..=MAX_TELEGRAM_ID).contains(n))?;
        if msg["chat"]["type"] != "private"
            || sender["is_bot"] != false
            || sender["id"].as_i64() != Some(chat)
            || chat == bot
            || [
                "forward_origin",
                "via_bot",
                "sender_chat",
                "business_connection_id",
                "sender_business_bot",
                "forward_from",
                "forward_date",
            ]
            .iter()
            .any(|field| msg.get(field).is_some())
        {
            return None;
        }
        if let Some(q) = q {
            if msg["from"]["id"].as_i64() != Some(bot) || msg["from"]["is_bot"] != true {
                return None;
            }
            let query = q["id"].as_str().filter(|s| (1..=256).contains(&s.len()))?;
            let message = msg["message_id"].as_i64().filter(|n| *n > 0)?;
            let data = q["data"].as_str().filter(|s| (1..=64).contains(&s.len()))?;
            Some(Self {
                chat,
                input: Input::Callback(data),
                callback: Some((query, msg.get("photo").is_none().then_some(message))),
            })
        } else {
            if msg["date"].as_i64()? < enabled_at {
                return None;
            }
            Some(Self {
                chat,
                input: commands::parse(msg["text"].as_str()?, username)?,
                callback: None,
            })
        }
    }
}

impl State {
    async fn pace(&mut self, chat: i64) {
        if let Some(last) = self.chats.get(&chat) {
            sleep(PACE.saturating_sub(last.elapsed())).await
        }
        if let Some(last) = self.last_send {
            sleep(Duration::from_millis(45).saturating_sub(last.elapsed())).await
        }
        self.chats.retain(|_, last| last.elapsed() < PACE);
    }
}

impl Poll<'_> {
    fn client(&self) -> &Client {
        &self.runtime.telegram().client
    }

    async fn cycle(&self, state: &mut State) -> Result<(), Error> {
        if self.token.is_empty() {
            return Err(Failure::new("key").into());
        }
        if state
            .cleanup
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
        {
            let mut conn = self.runtime.pg().acquire().await?;
            sqlx::query(
                "DELETE FROM telegram_registrations WHERE user_id IS NULL AND expires_at<=now()",
            )
            .execute(&mut *conn)
            .await
            .map_err(pg::Error::from)?;
            sqlx::query("DELETE FROM telegram_renewals WHERE valid_until<=now()")
                .execute(&mut *conn)
                .await
                .map_err(pg::Error::from)?;
            sqlx::query("DELETE FROM telegram_quizzes WHERE valid_until<=now()")
                .execute(&mut *conn)
                .await
                .map_err(pg::Error::from)?;
            for statement in [
                "DELETE FROM telegram_inputs WHERE valid_until<=now()",
                "UPDATE telegram_outbox SET state='failed',error_code='unconfirmed' WHERE state='sending' AND due_at<=now()",
                "DELETE FROM telegram_pair_codes WHERE expires_at<=now()",
                "DELETE FROM telegram_outbox WHERE created_at<now()-interval '30 days'",
                "DELETE FROM telegram_broadcasts WHERE created_at<now()-interval '30 days' OR (confirmed_at IS NULL AND created_at<now()-interval '10 minutes')",
            ] {
                sqlx::query(statement)
                    .execute(&mut *conn)
                    .await
                    .map_err(pg::Error::from)?;
            }
            state.cleanup = Some(Instant::now());
        }
        // Send confirmations only after the regular web transaction commits.
        for _ in 0..4 {
            if !self.confirm(state).await? {
                break;
            }
        }
        let menu = self.settings.menu();
        if menu.services.auto_renew
            && menu.on(menu::Feature::Renew)
            && state
                .renewals
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(60))
        {
            for _ in 0..4 {
                if !self.renew_due(state).await? {
                    state.renewals = Some(Instant::now());
                    break;
                }
            }
        }
        if menu.on(menu::Feature::Remind)
            && state
                .reminders
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(60))
        {
            let mut conn = self.runtime.pg().acquire().await?;
            if reminders::enqueue(
                &mut conn,
                self.binding.bot,
                self.id,
                self.settings.revision,
                menu,
            )
            .await?
                < 64
            {
                state.reminders = Some(Instant::now());
            }
        }
        // Bound each batch so readers can still interact during a broadcast.
        for _ in 0..4 {
            state.deliveries_pending = self.dispatch(state).await?;
            if !state.deliveries_pending {
                break;
            }
        }
        // Telegram can reset update IDs after a week of inactivity.
        let mut offset = self.settings.next_update.filter(|_| {
            self.settings
                .last_update_at
                .is_some_and(|at| Utc::now() - at < chrono::Duration::days(6))
        });
        let enforce = self.settings.enabled && self.settings.community().active();
        let updates = self
            .client()
            .updates(
                &self.token,
                offset,
                enforce,
                state.review_backlog || state.deliveries_pending,
            )
            .await?;
        self.heartbeat().await?;
        let mut ignored = None;
        for update in &updates {
            let Some(id) = update["update_id"]
                .as_i64()
                .filter(|id| *id >= offset.unwrap_or(0) && *id < i64::MAX)
            else {
                continue;
            };
            offset = Some(id + 1);
            if let Some(event) = checks::Event::parse(update, &self.settings) {
                self.event(state, event, id + 1).await?;
                ignored = None;
                continue;
            }
            let Some(incoming) = Incoming::parse(
                update,
                self.binding.bot,
                self.settings.username.as_deref().unwrap_or(""),
                self.settings
                    .enabled_at
                    .map_or(i64::MAX, |at| at.timestamp()),
            ) else {
                ignored = offset;
                continue;
            };
            let chat = incoming.chat;
            let registration = matches!(incoming.input, Input::Register | Input::Invitation(_))
                || matches!(incoming.input,Input::Callback(data)
                    if data.split_once('.').is_some_and(|(_,action)|action=="register"||action.starts_with("again:")));
            let decision = state.traffic.admit(chat, registration, Instant::now());
            let limited = decision != limits::Decision::Allow;
            let warning = if registration {
                "注册操作过于频繁，请稍后重试。"
            } else {
                "操作过于频繁，请稍后重试。"
            };
            if let Some((query, _)) = incoming.callback
                && let Err(err) = self
                    .client()
                    .answer(&self.token, query, limited.then_some(warning))
                    .await
                && err.retry_after.is_some()
            {
                return Err(err.into());
            }
            if limited {
                ignored = offset;
                if decision == limits::Decision::Warn && incoming.callback.is_none() {
                    state.pace(chat).await;
                    self.send(
                        state,
                        chat,
                        None,
                        cards::card(warning, vec![]),
                        None,
                        Kind::Regular,
                    )
                    .await?;
                }
                continue;
            }
            state.pace(chat).await;
            let (card, scope) = self.process(state, chat, incoming.input, id + 1).await?;
            ignored = None;
            self.send(
                state,
                chat,
                incoming.callback.and_then(|(_, msg)| msg),
                card,
                scope,
                Kind::Regular,
            )
            .await?;
            if incoming.input == Input::Start {
                self.commands(chat, scope).await?;
            }
        }
        if let Some(next) = ignored {
            let mut conn = self.runtime.pg().acquire().await?;
            self.advance(&mut conn, next, false).await?;
        }
        if enforce {
            state.review_backlog = self.review(state).await?;
        }
        Ok(())
    }
    async fn heartbeat(&self) -> Result<(), pg::Error> {
        let mut conn = self.runtime.pg().acquire().await?;
        let updated=sqlx::query(
            "UPDATE telegram_settings SET last_poll_at=now(),lease_until=now()+interval '45 seconds',
               retry_at=NULL WHERE singleton AND poller=$1 AND revision=$2 AND lease_until>now()"
        ).bind(self.id).bind(self.settings.revision).execute(&mut *conn).await?.rows_affected();
        if updated == 0 {
            return Err(pg::Error::Conflict);
        }
        Ok(())
    }

    async fn failed(&self, error: Failure, delay: u32) -> Result<(), pg::Error> {
        let mut conn = self.runtime.pg().acquire().await?;
        sqlx::query(
            "UPDATE telegram_settings SET last_error=$1,last_failure_at=now(),
            retry_at=now()+make_interval(secs=>$2),lease_until=now()
            WHERE singleton AND poller=$3 AND revision=$4",
        )
        .bind(error.code)
        .bind(f64::from(delay))
        .bind(self.id)
        .bind(self.settings.revision)
        .execute(&mut *conn)
        .await?;
        tracing::warn!(event = "telegram_retry", cause = error.code, delay);
        Ok(())
    }

    async fn advance(
        &self,
        conn: &mut PgConnection,
        next: i64,
        command: bool,
    ) -> Result<(), pg::Error> {
        let changed=sqlx::query(
            "UPDATE telegram_settings SET next_update=$1,last_update_at=now(),
                commands=commands+(CASE WHEN $2 THEN 1 ELSE 0 END),
                last_command_at=CASE WHEN $2 THEN now() ELSE last_command_at END,
                lease_until=now()+interval '45 seconds'
             WHERE poller=$3 AND revision=$4 AND lease_until>clock_timestamp()
             AND (next_update IS NULL OR next_update<$1 OR last_update_at<=now()-interval '6 days')"
        ).bind(next).bind(command).bind(self.id).bind(self.settings.revision)
            .execute(conn).await?.rows_affected();
        if changed != 1 {
            return Err(pg::Error::Conflict);
        }
        Ok(())
    }

    async fn commands(&self, chat: i64, scope: Option<Uuid>) -> Result<(), Error> {
        use transport::ChatMenu;
        let audience = if let Some(flow) = scope {
            let mut conn = self.runtime.pg().acquire().await?;
            let status:Option<(bool,bool)>=sqlx::query_as(
                "SELECT u.is_operator,o.flow_id IS NOT NULL FROM telegram_registrations b
                 JOIN users u USING(user_id) LEFT JOIN telegram_operators o USING(flow_id)
                 WHERE b.flow_id=$1 AND b.bot_id=$2 AND b.chat_id=$3 AND u.disabled_at IS NULL AND u.erased_at IS NULL"
            ).bind(flow).bind(self.binding.bot).bind(chat).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
            match status {
                Some((true, true)) => ChatMenu::Operator,
                Some((false, _)) => ChatMenu::Member,
                _ => ChatMenu::Guest,
            }
        } else {
            ChatMenu::Guest
        };
        if let Err(err) = self
            .client()
            .menu(&self.token, chat, self.settings.menu(), audience)
            .await
            && err.retry_after.is_some()
        {
            return Err(err.into());
        }
        Ok(())
    }

    async fn exempt(
        &self,
        conn: &mut PgConnection,
        chat: i64,
        input: Input<'_>,
    ) -> Result<bool, pg::Error> {
        // A browser proof is checked again against the authenticated account
        // (or new registration) before it can grant access. Never bypass a
        // reader's actual membership check for a normal private-chat action.
        if matches!(input, Input::Bind)
            || (self.settings.new_users_only && matches!(input, Input::Pair(_)))
        {
            // The user may be an operator enrolling their own chat. Only a
            // draft is allowed. Bound readers still need a live check.
            return Ok(sqlx::query_scalar(
                "SELECT NOT EXISTS(SELECT FROM telegram_registrations b
                 WHERE b.bot_id=$1 AND b.chat_id=$2 AND b.user_id IS NOT NULL AND telegram_binding_required(b.user_id))"
            ).bind(self.binding.bot).bind(chat).fetch_one(conn).await?);
        }
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM telegram_registrations b JOIN users u USING(user_id)
               WHERE b.bot_id=$1 AND b.chat_id=$2 AND (NOT telegram_binding_required(b.user_id)
                 OR (u.is_operator AND EXISTS(SELECT FROM telegram_operators o WHERE o.flow_id=b.flow_id))))"
        ).bind(self.binding.bot).bind(chat).fetch_one(conn).await?)
    }

    async fn process(
        &self,
        state: &mut State,
        chat: i64,
        input: Input<'_>,
        next: i64,
    ) -> Result<(Value, Option<Uuid>), Error> {
        let checked = self.check_member(state, chat).await;
        let mut buttons = Buttons {
            relay: self.runtime.notification_relay().is_some(),
            scope: None,
            key: self
                .runtime
                .telegram()
                .key
                .as_ref()
                .ok_or(Failure::new("key"))?,
            binding: Binding {
                chat,
                ..self.binding
            },
            revision: self.settings.revision,
        };
        let mut conn = self.runtime.pg().acquire().await?;
        let mut tx = conn.begin().await.map_err(pg::Error::from)?;
        // Advance first to acquire the policy lock, then commit together.
        self.advance(&mut tx, next, true).await?;
        let effect = community::apply(
            &mut tx,
            &self.settings,
            chat,
            community::Observation::Interaction(checked),
        )
        .await?;
        let input = checks::retry(&buttons, input);
        if !checked.passed() && !self.exempt(&mut tx, chat, input).await? {
            let card = self
                .blocked(&mut tx, &buttons, input, checked, &effect)
                .await?;
            tx.commit().await.map_err(pg::Error::from)?;
            return Ok((card, None));
        }
        let mut work = sqlx::Acquire::begin(&mut tx)
            .await
            .map_err(pg::Error::from)?;
        let mut card = match buttons
            .respond(&mut work, self.origin, input, self.settings.menu())
            .await
        {
            Ok(card) => {
                work.commit().await.map_err(pg::Error::from)?;
                card
            }
            Err(err) => {
                work.rollback().await.map_err(pg::Error::from)?;
                tracing::warn!(event = "telegram_command_failed", cause = err.category());
                cards::card("本次操作未完成，请稍后重新发送 /start。", vec![])
            }
        };
        tx.commit().await.map_err(pg::Error::from)?;
        if effect.restored
            && let Some(body) = card["text"].as_str()
        {
            card["text"] = json!(format!(
                "加入验证通过，网站账号已解冻，请重新登录。\n\n{body}"
            ));
        }
        Ok((card, buttons.scope))
    }

    async fn confirm(&self, state: &mut State) -> Result<bool, Error> {
        let mut conn = self.runtime.pg().acquire().await?;
        // Claim with bounded retries. A permanent private chat rejection does
        // not disrupt other readers or undo the account registration.
        let row:Option<(Uuid,i64,String,bool)>=sqlx::query_as(
            "WITH item AS (
                SELECT t.flow_id,u.username FROM telegram_registrations t
                JOIN users u USING(user_id)
                WHERE t.bot_id=$1 AND t.community_frozen_at IS NULL AND t.notify_after<=now() AND t.expires_at>now()
                  AND u.erased_at IS NULL AND u.disabled_at IS NULL
                  AND EXISTS (SELECT FROM telegram_settings WHERE running AND poller=$2 AND revision=$3 AND lease_until>now())
                ORDER BY t.notify_after LIMIT 1 FOR UPDATE OF t SKIP LOCKED
             )
             UPDATE telegram_registrations t SET notify_attempts=t.notify_attempts+1,
                notify_after=CASE WHEN t.notify_attempts<3 THEN now()+interval '45 seconds' END
             FROM item i WHERE i.flow_id=t.flow_id
             RETURNING t.flow_id,t.chat_id,i.username,t.created_here"
        ).bind(self.binding.bot).bind(self.id).bind(self.settings.revision).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
        drop(conn);
        let Some((flow, chat, name, new)) = row else {
            return Ok(false);
        };
        if !self.check_delivery(state, chat, flow).await? {
            return Ok(true);
        }
        let buttons = self.bound_buttons(flow, chat)?;
        let card = cards::receipt(
            self.origin,
            if new {
                "注册并绑定成功"
            } else {
                "绑定成功"
            },
            &name,
            buttons.action("打开菜单", "home"),
        );
        state.pace(chat).await;
        self.send(state, chat, None, card, Some(flow), Kind::Regular)
            .await?;
        let mut conn = self.runtime.pg().acquire().await?;
        sqlx::query("UPDATE telegram_registrations SET notify_after=NULL WHERE flow_id=$1")
            .bind(flow)
            .execute(&mut *conn)
            .await
            .map_err(pg::Error::from)?;
        Ok(true)
    }
    fn bound_buttons(&self, flow: Uuid, chat: i64) -> Result<Buttons<'_>, Error> {
        Ok(Buttons {
            relay: self.runtime.notification_relay().is_some(),
            key: self
                .runtime
                .telegram()
                .key
                .as_ref()
                .ok_or(Failure::new("key"))?,
            binding: Binding {
                chat,
                ..self.binding
            },
            revision: self.settings.revision,
            scope: Some(flow),
        })
    }

    async fn send(
        &self,
        state: &mut State,
        chat: i64,
        edit: Option<i64>,
        card: Value,
        scope: Option<Uuid>,
        kind: Kind,
    ) -> Result<(), Error> {
        let mut retry = true;
        loop {
            let mut conn = self.runtime.pg().acquire().await?;
            let active:bool=sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM telegram_settings WHERE singleton AND running AND poller=$1
                  AND revision=$2 AND lease_until>now() AND ($3::uuid IS NULL OR EXISTS(
                    SELECT FROM telegram_registrations r JOIN users u USING(user_id)
                    WHERE r.flow_id=$3 AND r.chat_id=$4 AND r.bot_id=telegram_settings.bot_id
                        AND u.disabled_at IS NULL AND u.erased_at IS NULL
                        AND (NOT u.is_operator OR ($5 AND EXISTS (SELECT FROM telegram_operators o WHERE o.flow_id=r.flow_id)))
                        AND (r.community_frozen_at IS NOT NULL)=$6 AND (r.community_grace_until IS NOT NULL)=$7)))"
            ).bind(self.id).bind(self.settings.revision).bind(scope).bind(chat)
                .bind(self.settings.menu().services.ticket_admin && matches!(kind,Kind::Regular))
                .bind(matches!(kind,Kind::Suspension)).bind(matches!(kind,Kind::Grace))
                .fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
            drop(conn);
            if !active {
                return Ok(());
            }
            match self
                .client()
                .deliver(&self.token, chat, edit, card.clone(), self.settings.menu())
                .await
            {
                Ok(()) => break,
                Err(Failure {
                    code: "chat" | "blocked",
                    ..
                }) => return Ok(()),
                Err(Failure {
                    retry_after: Some(seconds @ 1..=12),
                    ..
                }) if retry => {
                    retry = false;
                    sleep(Duration::from_secs(seconds.into())).await;
                }
                Err(err) => return Err(err.into()),
            }
        }
        self.record_sent(state, chat).await
    }

    async fn record_sent(&self, state: &mut State, chat: i64) -> Result<(), Error> {
        state.last_send = Some(Instant::now());
        state.chats.insert(chat, Instant::now());
        let mut conn = self.runtime.pg().acquire().await?;
        sqlx::query("UPDATE telegram_settings SET last_sent_at=now(),sent=sent+1,last_error=NULL,retry_at=NULL
             WHERE singleton AND poller=$1 AND revision=$2")
            .bind(self.id).bind(self.settings.revision).execute(&mut *conn).await.map_err(pg::Error::from)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_require_fresh_unforwarded_private_messages_from_the_chat_owner() {
        let original = json!({"message":{
            "from":{"id":17,"is_bot":false},"chat":{"id":17,"type":"private"},
            "date":200,"message_id":1,"text":"/start"
        }});
        let parse = |data: &Value| Incoming::parse(data, 42, "reader_bot", 200).is_some();
        assert!(parse(&original));
        for (key, value) in [
            ("date", json!(199)),
            ("from", json!({"id":18,"is_bot":false})),
            ("from", json!({"id":17,"is_bot":true})),
            ("chat", json!({"id":17,"type":"group"})),
            ("forward_origin", json!({"type":"user"})),
            ("forward_from", json!({"id":17})),
            ("via_bot", json!({"id":42})),
            ("sender_chat", json!({"id":17})),
            ("business_connection_id", json!("other")),
            ("text", json!("/start@another_bot")),
        ] {
            let mut data = original.clone();
            data["message"][key] = value;
            assert!(!parse(&data), "accepted {key}");
        }
    }

    #[test]
    fn callbacks_require_the_bots_own_message_and_an_eligible_sender() {
        let original = json!({"callback_query":{
            "id":"query","data":"button","from":{"id":17,"is_bot":false},
            "message":{"chat":{"id":17,"type":"private"},"message_id":9,"from":{"id":42,"is_bot":true}}
        }});
        let parse = |data: &Value| {
            Incoming::parse(data, 42, "reader_bot", 200).map(|input| input.callback.unwrap().1)
        };
        assert_eq!(parse(&original), Some(Some(9)));
        let mut photo = original.clone();
        photo["callback_query"]["message"]["photo"] = json!([]);
        assert_eq!(parse(&photo), Some(None));
        for (path, value) in [
            ("/from/id", json!(18)),
            ("/message/from/id", json!(43)),
            ("/message/from/is_bot", json!(false)),
            ("/message/message_id", json!(0)),
            ("/data", json!("x".repeat(65))),
            ("/data", json!("")),
            ("/id", json!("")),
        ] {
            let mut data = original.clone();
            *data["callback_query"].pointer_mut(path).unwrap() = value;
            assert_eq!(parse(&data), None, "accepted {path}");
        }
    }
}
