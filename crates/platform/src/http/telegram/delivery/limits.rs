//! Keep one busy private chat from occupying the whole poller. This is
//! additional admission control, not the account and invitation budgets.
use super::*;
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Traffic {
    chats: HashMap<i64, History>,
    swept: Option<Instant>,
}

#[derive(Default)]
struct History {
    recent: VecDeque<Instant>,
    registration: VecDeque<Instant>,
    warned: Option<Instant>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Decision {
    Allow,
    Warn,
    Ignore,
}

const MINUTE: Duration = Duration::from_secs(60);
const WINDOW: Duration = Duration::from_secs(600);

fn prune(events: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while events
        .front()
        .is_some_and(|time| now.duration_since(*time) >= window)
    {
        events.pop_front();
    }
}

impl Traffic {
    pub(super) fn admit(&mut self, chat: i64, registration: bool, now: Instant) -> Decision {
        if self
            .swept
            .is_none_or(|time| now.duration_since(time) >= MINUTE)
        {
            self.chats.retain(|_, history| {
                prune(&mut history.recent, now, MINUTE);
                prune(&mut history.registration, now, WINDOW);
                !history.recent.is_empty() || !history.registration.is_empty()
            });
            self.swept = Some(now);
        }
        // Hard bound independent of how quickly a backlog can be drained.
        if self.chats.len() >= 16384 && !self.chats.contains_key(&chat) {
            return Decision::Ignore;
        }
        let history = self.chats.entry(chat).or_default();
        prune(&mut history.recent, now, MINUTE);
        prune(&mut history.registration, now, WINDOW);
        if history.recent.len() >= 30 || (registration && history.registration.len() >= 3) {
            if history
                .warned
                .is_some_and(|time| now.duration_since(time) < MINUTE)
            {
                return Decision::Ignore;
            }
            history.warned = Some(now);
            return Decision::Warn;
        }
        history.recent.push_back(now);
        if registration {
            history.registration.push_back(now);
        }
        Decision::Allow
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limit_one_chat_without_blocking_another_or_remembering_text() {
        let mut traffic = Traffic::default();
        let now = Instant::now();
        for _ in 0..30 {
            assert_eq!(traffic.admit(1, false, now), Decision::Allow)
        }
        assert_eq!(traffic.admit(1, false, now), Decision::Warn);
        assert_eq!(traffic.admit(1, false, now), Decision::Ignore);
        for _ in 0..3 {
            assert_eq!(traffic.admit(2, true, now), Decision::Allow)
        }
        assert_eq!(traffic.admit(2, true, now), Decision::Warn);
        assert_eq!(traffic.admit(2, false, now), Decision::Allow);
        assert_eq!(traffic.admit(1, false, now + MINUTE), Decision::Allow);
        assert_eq!(traffic.admit(2, true, now + WINDOW), Decision::Allow);
        assert_eq!(traffic.chats.len(), 1);
    }
}
