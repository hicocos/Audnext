//! Overlap Telegram I/O for independent private chats. Only the poller commits
//! commands, in update order, so a failed transaction never leaves an offset gap.
use super::*;
use futures_util::future::join_all;
use limits::Decision;

const MAX_CHATS: usize = 4;

#[derive(Default)]
pub(super) struct Batch<'a>(Vec<Job<'a>>);

struct Job<'a> {
    incoming: Incoming<'a>,
    next: i64,
    decision: Decision,
    warning: &'static str,
}

impl<'a> Batch<'a> {
    pub(super) fn must_flush(&self, chat: i64) -> bool {
        self.0.len() >= MAX_CHATS || self.0.iter().any(|job| job.incoming.chat == chat)
    }

    pub(super) fn push(
        &mut self,
        incoming: Incoming<'a>,
        next: i64,
        traffic: &mut limits::Traffic,
    ) {
        debug_assert!(!self.must_flush(incoming.chat));
        let registration = matches!(incoming.input, Input::Register | Input::Invitation(_))
            || matches!(incoming.input,Input::Callback(data)
                if data.split_once('.').is_some_and(|(_,action)|action=="register"||action.starts_with("again:")));
        let decision = traffic.admit(incoming.chat, registration, Instant::now());
        let warning = if registration {
            "注册操作过于频繁，请稍后重试。"
        } else {
            "操作过于频繁，请稍后重试。"
        };
        self.0.push(Job {
            incoming,
            next,
            decision,
            warning,
        });
    }
}

impl Poll<'_> {
    async fn prepare(
        &self,
        state: &State,
        job: &Job<'_>,
        admin: &community::AdminChecks,
    ) -> (community::Check, Result<(), Failure>) {
        let limited = job.decision != Decision::Allow;
        let check = async {
            if limited {
                community::Check::default()
            } else {
                self.check_member(state, job.incoming.chat, admin).await
            }
        };
        let answer = async {
            if let Some((query, _)) = job.incoming.callback
                && let Err(err) = self
                    .client()
                    .answer(&self.token, query, limited.then_some(job.warning))
                    .await
                && err.retry_after.is_some()
            {
                return Err(err);
            }
            Ok(())
        };
        tokio::join!(check, answer)
    }

    async fn commit_job(
        &self,
        job: &Job<'_>,
        checked: community::Check,
    ) -> Result<Option<(Value, Option<Uuid>)>, Error> {
        let incoming = &job.incoming;
        if job.decision == Decision::Allow {
            return self
                .process(checked, incoming.chat, incoming.input, job.next)
                .await
                .map(Some);
        }
        let mut conn = self.runtime.pg().acquire().await?;
        self.advance(&mut conn, job.next, false).await?;
        Ok(
            (job.decision == Decision::Warn && incoming.callback.is_none())
                .then(|| (cards::card(job.warning, vec![]), None)),
        )
    }

    async fn reply(
        &self,
        state: &State,
        job: Job<'_>,
        card: Value,
        scope: Option<Uuid>,
    ) -> Result<(), Error> {
        let incoming = job.incoming;
        let edit = incoming.callback.and_then(|(_, message)| message);
        self.send(state, incoming.chat, edit, card, scope, Kind::Regular)
            .await?;
        if job.decision == Decision::Allow && incoming.input == Input::Start {
            self.commands(incoming.chat, scope).await?;
        }
        Ok(())
    }

    pub(super) async fn flush(
        &self,
        state: &mut State,
        batch: &mut Batch<'_>,
    ) -> Result<(), Error> {
        if batch.0.is_empty() {
            return Ok(());
        }
        let admin = community::AdminChecks::default();
        let prepared = join_all(batch.0.iter().map(|job| self.prepare(state, job, &admin))).await;
        let mut replies = Vec::new();
        let mut outcome = Ok(());
        for (job, (check, answer)) in batch.0.drain(..).zip(prepared) {
            if let Err(err) = answer {
                outcome = Err(err.into());
                break;
            }
            match self.commit_job(&job, check).await {
                Ok(Some((card, scope))) => replies.push(self.reply(state, job, card, scope)),
                Ok(None) => (),
                Err(err) => {
                    outcome = Err(err);
                    break;
                }
            }
        }
        // Always finish replies for committed commands, even if a later commit
        // or another chat's delivery fails. Never detach a task from its lease.
        for result in join_all(replies).await {
            outcome = outcome.and(result);
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    fn incoming(chat: i64, input: Input<'static>) -> Incoming<'static> {
        Incoming {
            chat,
            input,
            callback: None,
        }
    }

    #[test]
    fn batches_stop_before_a_repeat_chat_or_the_concurrency_limit() {
        let mut batch = Batch::default();
        let mut traffic = limits::Traffic::default();
        for chat in 1..=MAX_CHATS as i64 {
            assert!(!batch.must_flush(chat));
            batch.push(incoming(chat, Input::Start), chat + 10, &mut traffic);
            assert!(batch.must_flush(1));
        }
        assert!(batch.must_flush(99));
        assert!(batch.0.windows(2).all(|pair| pair[0].next < pair[1].next));
    }

    #[test]
    fn admission_spans_batches_and_keeps_other_chats_independent() {
        let mut traffic = limits::Traffic::default();
        for (n, expected) in [
            Decision::Allow,
            Decision::Allow,
            Decision::Allow,
            Decision::Warn,
            Decision::Ignore,
        ]
        .into_iter()
        .enumerate()
        {
            let mut batch = Batch::default();
            batch.push(
                incoming(7, Input::Callback("signature.register")),
                n as i64 + 1,
                &mut traffic,
            );
            batch.push(
                incoming(20 + n as i64, Input::Register),
                n as i64 + 2,
                &mut traffic,
            );
            assert_eq!(batch.0[0].decision, expected);
            assert_eq!(batch.0[1].decision, Decision::Allow);
        }
    }

    #[tokio::test]
    async fn a_chat_on_cooldown_does_not_reserve_the_next_global_slot() {
        let state = State::default();
        state.pacing.lock().await.chats.insert(1, Instant::now());
        let mut waiting = Box::pin(state.pace(1));
        assert!(waiting.as_mut().now_or_never().is_none());
        assert!(state.pace(2).now_or_never().is_some());
        assert!(state.pace(3).now_or_never().is_none());
    }
}
