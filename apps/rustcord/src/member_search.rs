//! Finding members RustCord hasn't met by name (gateway op 8), as Discord
//! web asks for them: once you stop typing, and the same words in the same
//! server at most once a minute. They arrive as a GUILD_MEMBERS_CHUNK.

use discord::model::Id;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const PAUSE: Duration = Duration::from_millis(200);
const AGAIN: Duration = Duration::from_secs(60);

/// How many members a message box's or filter's search asks for.
pub const USUAL: u32 = 10;

#[derive(Default)]
pub struct MemberSearch {
    asked: HashMap<(Id, String), Instant>,
    next: Option<(Instant, Search)>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Search {
    pub guild: Id,
    pub query: String,
    pub limit: u32,
}

impl MemberSearch {
    /// `query` is typed where members of `guild` are looked for (may be said
    /// again every frame).
    pub fn want(&mut self, guild: Id, query: &str, limit: u32, now: Instant) {
        self.asked.retain(|_, at| now.duration_since(*at) < AGAIN);
        let search = Search { guild, query: query.to_lowercase(), limit };
        if query.is_empty() || self.next.as_ref().is_some_and(|(_, next)| *next == search) {
            return;
        }
        // (Back at words known already: what was typed after them isn't wanted.)
        let known = self.asked.contains_key(&(guild, search.query.clone()));
        self.next = (!known).then_some((now + PAUSE, search));
    }

    /// The search to send now: only the last one typed.
    pub fn due(&mut self, now: Instant) -> Option<Search> {
        let (_, search) = self.next.take_if(|(at, _)| *at <= now)?;
        self.asked.insert((search.guild, search.query.clone()), now);
        Some(search)
    }

    pub fn next(&self) -> Option<Instant> {
        self.next.as_ref().map(|(at, _)| *at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_you_stopped_at_is_asked_for_and_once_a_minute() {
        let (mut s, start, a) = (MemberSearch::default(), Instant::now(), Id(1));
        let at = |ms: u64| start + Duration::from_millis(ms);
        s.want(a, "F", USUAL, at(0));
        s.want(a, "Fe", USUAL, at(100));
        assert_eq!(s.due(at(200)), None, "still typing");
        assert_eq!(s.next(), Some(at(300)));
        s.want(a, "Fe", USUAL, at(250));
        assert_eq!(s.due(at(300)), Some(Search { guild: a, query: "fe".into(), limit: 10 }));
        assert_eq!((s.due(at(400)), s.next()), (None, None));
        // The same words again soon: known already. Another server isn't.
        s.want(a, "Fe", USUAL, at(30_000));
        assert_eq!(s.next(), None);
        s.want(Id(2), "Fe", 20, at(30_000));
        assert_eq!(s.due(at(30_200)).map(|s| (s.guild, s.limit)), Some((Id(2), 20)));
        s.want(a, "Fe", USUAL, at(60_301));
        assert_eq!(s.next(), Some(at(60_501)));
        s.want(a, "", USUAL, at(60_400));
        assert_eq!(s.next(), Some(at(60_501)), "nothing typed is nothing to look for");
    }

    #[test]
    fn words_never_sent_are_not_known() {
        let (mut s, start, a) = (MemberSearch::default(), Instant::now(), Id(1));
        let at = |ms: u64| start + Duration::from_millis(ms);
        s.want(a, "a", USUAL, at(0));
        s.want(a, "ab", USUAL, at(100));
        assert_eq!(s.due(at(300)).map(|s| s.query), Some("ab".into()));
        s.want(a, "a", USUAL, at(1000));
        assert_eq!(s.due(at(1200)).map(|s| s.query), Some("a".into()));
    }
}
