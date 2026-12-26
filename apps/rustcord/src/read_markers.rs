//! When the channels you read are told to Discord, as Discord web does: a
//! channel read while you look at it 3 seconds after its first new message
//! (up to the newest one by then), one you were mentioned in at once.

use discord::model::Id;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const DELAY: Duration = Duration::from_secs(3);

/// Per channel: the newest message read, and when that is told.
#[derive(Default)]
pub struct ReadMarkers {
    waiting: HashMap<Id, (Id, Instant)>,
}

impl ReadMarkers {
    /// `channel` was read up to `msg`; `at_once`: there were mentions in it,
    /// or you asked for it yourself ("Mark As Read").
    pub fn read(&mut self, channel: Id, msg: Id, at_once: bool, now: Instant) {
        let due = if at_once { now } else { now + DELAY };
        let slot = self.waiting.entry(channel).or_insert((msg, due));
        // (Already waiting: the time stays, only what is read moves on.)
        slot.0 = msg;
        if at_once {
            slot.1 = now;
        }
    }

    /// `channel` was marked unread, or read some other way.
    pub fn forget(&mut self, channel: Id) {
        self.waiting.remove(&channel);
    }

    /// What is to be told now, oldest first.
    pub fn take_due(&mut self, now: Instant) -> Vec<(Id, Id)> {
        let mut due: Vec<(Instant, Id, Id)> = self.waiting.iter().filter(|(_, (_, at))| *at <= now).map(|(c, (m, at))| (*at, *c, *m)).collect();
        due.sort_unstable();
        due.into_iter()
            .map(|(_, channel, msg)| {
                self.waiting.remove(&channel);
                (channel, msg)
            })
            .collect()
    }

    /// When the next one goes.
    pub fn next(&self) -> Option<Instant> {
        self.waiting.values().map(|(_, at)| *at).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn messages_read_one_after_another_are_told_once() {
        let (mut marks, t0) = (ReadMarkers::default(), Instant::now());
        for i in 0..10 {
            marks.read(Id(1), Id(100 + i), false, at(t0, i * 250));
            assert_eq!(marks.take_due(at(t0, i * 250)), []);
        }
        assert_eq!(marks.next(), Some(at(t0, 3000)));
        assert_eq!(marks.take_due(at(t0, 3000)), [(Id(1), Id(109))]);
        assert_eq!(marks.next(), None);
        assert_eq!(marks.take_due(at(t0, 60_000)), []);
    }

    #[test]
    fn a_mention_or_your_own_click_goes_at_once() {
        let (mut marks, t0) = (ReadMarkers::default(), Instant::now());
        marks.read(Id(1), Id(100), true, t0);
        assert_eq!(marks.take_due(t0), [(Id(1), Id(100))]);
        // Also when the channel was already waiting its turn.
        marks.read(Id(1), Id(101), false, t0);
        marks.read(Id(1), Id(102), true, at(t0, 500));
        assert_eq!(marks.take_due(at(t0, 500)), [(Id(1), Id(102))]);
    }

    #[test]
    fn a_channel_marked_unread_meanwhile_stays_unread() {
        let (mut marks, t0) = (ReadMarkers::default(), Instant::now());
        marks.read(Id(1), Id(100), false, t0);
        marks.read(Id(2), Id(200), false, at(t0, 10));
        marks.forget(Id(1));
        assert_eq!(marks.take_due(at(t0, 5000)), [(Id(2), Id(200))]);
    }
}
