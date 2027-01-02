//! How fast an AI app may go. Discord locks accounts that act like a program
//! rather than a person, so what a tool does is held to what a busy person
//! does, and stays below where RustCord's spam warnings begin
//! (crates/discord/src/guard.rs). All AI apps share it: it is one account.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// What there is a limit for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pace {
    Message,
    Reaction,
    Delete,
    /// Friend requests, accepting, blocking…
    Friend,
    /// A direct message to someone there was no chat with.
    NewDm,
    JoinServer,
    NewServer,
    Search,
    /// Messages that have to be fetched from Discord.
    History,
    Profile,
    /// A change to a server, its channels, roles or members.
    Change,
    /// Joining, calling and what is done in a call.
    Call,
    /// The soundboard's sounds.
    Sound,
    /// Bots' commands, and the buttons under their messages.
    Bot,
    /// Your own status, profile and notification settings.
    Account,
}

impl Pace {
    /// (so many, in so many milliseconds): each has to be kept to.
    const fn limits(self) -> &'static [(usize, u64)] {
        const MINUTE: u64 = 60_000;
        match self {
            Pace::Message => &[(4, 10_000), (20, 5 * MINUTE)],
            Pace::Reaction => &[(8, 30_000)],
            Pace::Delete => &[(1, 2_000), (8, MINUTE)],
            Pace::Friend => &[(3, 10 * MINUTE)],
            Pace::NewDm => &[(3, 10 * MINUTE)],
            Pace::JoinServer => &[(2, 10 * MINUTE)],
            Pace::NewServer => &[(2, 60 * MINUTE)],
            Pace::Search => &[(8, MINUTE)],
            Pace::History => &[(3, 6_000), (12, MINUTE)],
            Pace::Profile => &[(10, MINUTE)],
            Pace::Change => &[(1, 1_200), (40, MINUTE)],
            Pace::Call => &[(1, 2_000), (10, MINUTE)],
            Pace::Sound => &[(1, 1_500), (10, MINUTE)],
            Pace::Bot => &[(1, 2_000), (20, 5 * MINUTE)],
            Pace::Account => &[(4, MINUTE), (10, 10 * MINUTE)],
        }
    }

    /// What it counts, for the AI.
    pub fn name(self) -> &'static str {
        match self {
            Pace::Message => "messages",
            Pace::Reaction => "reactions",
            Pace::Delete => "deletions",
            Pace::Friend => "changes to the friends list",
            Pace::NewDm => "new direct messages",
            Pace::JoinServer => "servers joined",
            Pace::NewServer => "new servers",
            Pace::Search => "searches",
            Pace::History => "pages of messages",
            Pace::Profile => "profiles",
            Pace::Change => "changes to a server",
            Pace::Call => "changes to a call",
            Pace::Sound => "sounds",
            Pace::Bot => "commands and buttons of bots",
            Pace::Account => "changes to the account",
        }
    }
}

/// When what was done.
#[derive(Default)]
pub struct Paces(HashMap<Pace, VecDeque<Instant>>);

impl Paces {
    /// One more of `what`, counted from now on, or how long until there may be.
    pub fn take(&mut self, what: Pace, now: Instant) -> Result<(), Duration> {
        let done = self.0.entry(what).or_default();
        let longest = Duration::from_millis(what.limits().iter().map(|(_, within)| *within).max().unwrap_or_default());
        while done.front().is_some_and(|at| now.saturating_duration_since(*at) >= longest) {
            done.pop_front();
        }
        let wait = what
            .limits()
            .iter()
            .filter_map(|(most, within)| {
                // (The one that has to be out of the way first.)
                let oldest = done.len().checked_sub(*most).and_then(|i| done.get(i))?;
                Duration::from_millis(*within).checked_sub(now.saturating_duration_since(*oldest)).filter(|d| !d.is_zero())
            })
            .max();
        match wait {
            Some(wait) => Err(wait),
            None => {
                done.push_back(now);
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_waits_and_a_slow_hand_never_does() {
        let start = Instant::now();
        let at = |s: f64| start + Duration::from_secs_f64(s);
        let mut p = Paces::default();
        for i in 0..4 {
            assert_eq!(p.take(Pace::Message, at(f64::from(i))), Ok(()));
        }
        // The fifth waits until the first is ten seconds old, and isn't counted.
        assert_eq!(p.take(Pace::Message, at(4.0)), Err(Duration::from_secs(6)));
        assert_eq!(p.take(Pace::Message, at(10.0)), Ok(()));
        // Others have their own count.
        assert_eq!(p.take(Pace::Reaction, at(4.0)), Ok(()));
        // Twenty in five minutes is the other limit.
        let mut p = Paces::default();
        for i in 0..20 {
            assert_eq!(p.take(Pace::Message, at(f64::from(i) * 5.0)), Ok(()), "{i}");
        }
        assert_eq!(p.take(Pace::Message, at(110.0)), Err(Duration::from_secs(190)));
        assert_eq!(p.take(Pace::Message, at(300.0)), Ok(()));
    }

    /// RustCord warns about spam from these on (see crates/discord/src/guard.rs).
    #[test]
    fn no_limit_reaches_the_spam_warnings() {
        for (pace, warned, within) in [(Pace::Message, 6, 10), (Pace::Reaction, 15, 30), (Pace::Delete, 10, 60), (Pace::Friend, 5, 600), (Pace::NewDm, 5, 600), (Pace::JoinServer, 3, 600), (Pace::NewServer, 3, 3600)] {
            let start = Instant::now();
            let mut p = Paces::default();
            let done = (0..within * 10).filter(|i| p.take(pace, start + Duration::from_millis(i * 100)).is_ok()).count();
            assert!(done < warned, "{pace:?}: {done} in {within} s");
        }
    }
}
