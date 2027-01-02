//! Who is online, as Discord's web client keeps it: a status per server you
//! share with someone and one as a friend. The one Discord processed last
//! shows, and each goes with its server.

use discord::model::{Id, Presence};
use std::collections::HashMap;

struct Copy {
    /// The server it came from; `None` as a friend.
    from: Option<Id>,
    /// `processed_at_timestamp`.
    at: u64,
    presence: Presence,
}

#[derive(Default)]
pub struct Statuses(
    /// The copy that shows comes first.
    HashMap<Id, Vec<Copy>>,
);

impl Statuses {
    /// `None` for someone offline or unknown.
    pub fn get(&self, user: &Id) -> Option<&Presence> {
        self.0.get(user).and_then(|c| c.first()).map(|c| &c.presence)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Id, &Presence)> {
        self.0.iter().filter_map(|(u, c)| Some((u, &c.first()?.presence)))
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// A presence without a stamp is live: it shows until a newer one comes.
    /// (One older than what the same server said before changes nothing.)
    pub fn put(&mut self, user: Id, from: Option<Id>, at: Option<u64>, presence: Presence) {
        if presence.status == "offline" && !self.0.contains_key(&user) {
            return;
        }
        let copies = self.0.entry(user).or_default();
        if copies.iter().any(|c| c.from == from && at.is_some_and(|at| at < c.at)) {
            return;
        }
        copies.retain(|c| c.from != from);
        match at {
            Some(at) => copies.push(Copy { from, at, presence }),
            None => {
                let at = copies.iter().map(|c| c.at).max().unwrap_or(0);
                copies.insert(0, Copy { from, at, presence });
            }
        }
        self.settle(user);
    }

    /// Someone left a server.
    pub fn left(&mut self, user: Id, server: Id) {
        if let Some(copies) = self.0.get_mut(&user) {
            copies.retain(|c| c.from != Some(server));
            self.settle(user);
        }
    }

    /// You left a server, or (`None`) your friends' statuses come anew.
    pub fn forget(&mut self, from: Option<Id>) {
        let users: Vec<Id> = self.0.iter().filter(|(_, c)| c.iter().any(|c| c.from == from)).map(|(u, _)| *u).collect();
        for user in users {
            if let Some(copies) = self.0.get_mut(&user) {
                copies.retain(|c| c.from != from);
            }
            self.settle(user);
        }
    }

    /// Bring the newest copy to the front (of two as new, the one that tells
    /// more), and forget someone who is offline everywhere.
    fn settle(&mut self, user: Id) {
        let Some(copies) = self.0.get_mut(&user) else { return };
        let rank = |c: &Copy| (c.at, c.presence.activities.len());
        let mut best = 0;
        for i in 1..copies.len() {
            if rank(&copies[i]) > rank(&copies[best]) {
                best = i;
            }
        }
        if best > 0 {
            copies[..=best].rotate_right(1);
        }
        if copies.iter().all(|c| c.presence.status == "offline") {
            self.0.remove(&user);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOMEONE: Id = Id(1);
    const A: Option<Id> = Some(Id(10));
    const B: Option<Id> = Some(Id(20));

    fn is(status: &str) -> Presence {
        Presence { status: status.into(), ..Default::default() }
    }

    fn shown(p: &Statuses) -> &str {
        p.get(&SOMEONE).map_or("offline", |p| p.status.as_str())
    }

    #[test]
    fn the_status_processed_last_shows_whichever_server_it_came_from() {
        let mut p = Statuses::default();
        p.put(SOMEONE, A, Some(5), is("online"));
        p.put(SOMEONE, B, Some(9), is("idle"));
        assert_eq!(shown(&p), "idle");
        p.put(SOMEONE, None, Some(7), is("dnd"));
        assert_eq!(shown(&p), "idle", "older than the one from B");
        p.put(SOMEONE, A, Some(12), is("offline"));
        assert_eq!(shown(&p), "offline");
        p.put(SOMEONE, B, Some(15), is("online"));
        assert_eq!(shown(&p), "online");
    }

    #[test]
    fn of_two_as_new_the_one_with_more_activities_shows() {
        let mut p = Statuses::default();
        let playing = Presence { activities: vec![Default::default()], ..is("online") };
        p.put(SOMEONE, A, Some(5), is("online"));
        p.put(SOMEONE, None, Some(5), playing);
        assert_eq!(p.get(&SOMEONE).unwrap().activities.len(), 1);
    }

    #[test]
    fn a_status_goes_with_its_server() {
        let mut p = Statuses::default();
        p.put(SOMEONE, A, Some(5), is("online"));
        p.put(SOMEONE, B, Some(9), is("idle"));
        p.left(SOMEONE, Id(20));
        assert_eq!(shown(&p), "online");
        p.forget(A);
        assert_eq!(shown(&p), "offline");
        assert_eq!(p.iter().count(), 0);
    }

    #[test]
    fn a_status_without_a_stamp_is_live() {
        let mut p = Statuses::default();
        p.put(SOMEONE, A, Some(5), is("online"));
        p.put(SOMEONE, B, None, is("dnd"));
        assert_eq!(shown(&p), "dnd");
        p.put(SOMEONE, A, Some(6), is("idle"));
        assert_eq!(shown(&p), "idle");
        p.put(SOMEONE, None, None, is("offline"));
        assert_eq!(shown(&p), "offline");
    }

    #[test]
    fn an_older_status_from_the_same_server_changes_nothing() {
        let mut p = Statuses::default();
        p.put(SOMEONE, A, Some(10), is("online"));
        p.put(SOMEONE, A, Some(9), is("offline"));
        assert_eq!(shown(&p), "online");
        p.put(SOMEONE, A, Some(10), is("idle"));
        assert_eq!(shown(&p), "idle");
    }

    #[test]
    fn someone_offline_everywhere_is_not_kept() {
        let mut p = Statuses::default();
        p.put(SOMEONE, A, Some(5), is("offline"));
        assert!(p.0.is_empty());
        p.put(SOMEONE, A, Some(6), is("online"));
        p.put(SOMEONE, A, Some(7), is("offline"));
        assert!(p.0.is_empty());
    }
}
