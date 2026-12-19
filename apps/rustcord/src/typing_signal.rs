//! When to tell Discord you're typing.

use discord::model::Id;
use std::time::{Duration, Instant};

/// Others see "is typing" for about ten seconds: say it again a little before.
const REPEAT: Duration = Duration::from_secs(8);
/// A message you send ends it for them, so the next one says it again sooner.
/// Not right away: with many short messages in a row that was one request per
/// message, which Discord answers with "too many requests".
const AFTER_MESSAGE: Duration = Duration::from_secs(3);

/// The last "is typing" sent: where, when, and how long it holds.
#[derive(Default)]
pub struct TypingSignal(Option<(Id, Instant, Duration)>);

impl TypingSignal {
    /// You typed in `channel`: whether to say so now (and noted as said).
    pub fn typed(&mut self, channel: Id, now: Instant) -> bool {
        if self.0.is_some_and(|(c, at, holds)| c == channel && now.saturating_duration_since(at) < holds) {
            return false;
        }
        self.0 = Some((channel, now, REPEAT));
        true
    }

    /// You sent a message.
    pub fn message_sent(&mut self) {
        if let Some((_, _, holds)) = &mut self.0 {
            *holds = AFTER_MESSAGE;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_short_messages_in_a_row_say_it_now_and_then() {
        let (mut signal, t0) = (TypingSignal::default(), Instant::now());
        // Twenty messages, one every half second, each typed then sent.
        let said: Vec<u64> = (0..20u64)
            .filter(|i| {
                let said = signal.typed(Id(1), t0 + Duration::from_millis(i * 500));
                signal.message_sent();
                said
            })
            .collect();
        assert_eq!(said, [0, 6, 12, 18]);
    }

    #[test]
    fn one_long_message_says_it_every_eight_seconds() {
        let (mut signal, t0) = (TypingSignal::default(), Instant::now());
        let said: Vec<u64> = (0..20).filter(|s| signal.typed(Id(1), t0 + Duration::from_secs(*s))).collect();
        assert_eq!(said, [0, 8, 16]);
    }

    #[test]
    fn another_channel_says_it_at_once() {
        let (mut signal, t0) = (TypingSignal::default(), Instant::now());
        assert!(signal.typed(Id(1), t0));
        assert!(signal.typed(Id(2), t0));
    }
}
