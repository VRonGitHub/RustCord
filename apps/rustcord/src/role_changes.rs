//! Roles given and taken, which show before Discord has said so.
//!
//! A change sends all the roles someone will have, as Discord's web client
//! does. Two on their way at once could undo each other, and one made from an
//! old list what somebody else changed since. So each member's changes go one
//! at a time, made from what Discord last said.

use crate::store::{MemberInfo, Store};
use discord::model::Id;
use std::collections::VecDeque;

/// Someone's changes on their way.
#[derive(Default)]
pub struct RoleChanges {
    /// Their roles as Discord last said (None: RustCord doesn't know them).
    real: Option<Vec<Id>>,
    /// The roles given (true) and taken, the one asked for now first.
    asked: VecDeque<(Id, bool)>,
    /// Discord has said that one is done, before its answer came.
    seen: bool,
}

/// One role given or taken, and all they'll have then (None: not known).
pub struct NextChange {
    pub role: Id,
    pub add: bool,
    pub roles: Option<Vec<Id>>,
}

fn apply(roles: &mut Vec<Id>, (role, add): (Id, bool)) {
    roles.retain(|r| *r != role);
    if add {
        roles.push(role);
    }
}

impl RoleChanges {
    /// Discord's word on someone's roles; what shows of them, with the
    /// changes on their way.
    fn heard(&mut self, roles: Vec<Id>) -> Vec<Id> {
        self.seen |= self.asked.front().is_some_and(|(role, add)| roles.contains(role) == *add);
        self.real = Some(roles);
        self.shown().unwrap_or_default()
    }

    fn shown(&self) -> Option<Vec<Id>> {
        let mut roles = self.real.clone()?;
        self.asked.iter().for_each(|change| apply(&mut roles, *change));
        Some(roles)
    }
}

impl Store {
    /// Give someone a role or take it, shown at once. Whether it can be asked
    /// for now (else once the ones before it are answered).
    pub fn change_role(&mut self, guild: Id, user: Id, role: Id, add: bool) -> bool {
        let key = (guild, user);
        let member = self.members.get_mut(&key);
        let changes = self.role_changes.entry(key).or_insert_with(|| RoleChanges { real: member.as_ref().map(|m| m.roles.clone()), ..Default::default() });
        changes.asked.push_back((role, add));
        if let (Some(m), Some(roles)) = (member, changes.shown()) {
            m.roles = roles;
        }
        changes.asked.len() == 1
    }

    /// The change to ask for next.
    pub fn next_role_change(&self, guild: Id, user: Id) -> Option<NextChange> {
        let changes = self.role_changes.get(&(guild, user))?;
        let &(role, add) = changes.asked.front()?;
        let known = self.knows_member(guild, user);
        let roles = changes.real.clone().filter(|_| known).map(|mut roles| {
            apply(&mut roles, (role, add));
            roles
        });
        Some(NextChange { role, add, roles })
    }

    /// Discord's answer to that one: `done`, or refused and shown no longer.
    pub fn role_change_answered(&mut self, guild: Id, user: Id, done: bool) {
        let key = (guild, user);
        let Some(changes) = self.role_changes.get_mut(&key) else { return };
        let change = changes.asked.pop_front();
        let seen = std::mem::take(&mut changes.seen);
        if let (Some(roles), Some(change)) = (changes.real.as_mut(), change.filter(|_| done && !seen)) {
            apply(roles, change);
        }
        if let (Some(m), Some(roles)) = (self.members.get_mut(&key), changes.shown()) {
            m.roles = roles;
        }
        if changes.asked.is_empty() {
            self.role_changes.remove(&key);
        }
    }

    /// Keep what Discord says of a member. (Changes on their way still show.)
    pub(crate) fn keep_member(&mut self, guild: Id, user: Id, mut info: MemberInfo) {
        let key = (guild, user);
        if let Some(changes) = self.role_changes.get_mut(&key) {
            info.roles = changes.heard(info.roles);
        }
        self.old_members.remove(&key);
        self.members.insert(key, info);
    }

    /// A role of a server is gone, and nobody has it any more.
    pub(crate) fn drop_role(&mut self, guild: Id, role: Id) {
        for m in self.members.iter_mut().filter(|((g, _), _)| *g == guild).map(|(_, m)| m) {
            m.roles.retain(|r| *r != role);
        }
        let changes = self.role_changes.iter_mut().filter(|((g, _), _)| *g == guild);
        changes.filter_map(|(_, c)| c.real.as_mut()).for_each(|roles| roles.retain(|r| *r != role));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUILD: Id = Id(1);
    const USER: Id = Id(2);
    const A: Id = Id(10);
    const B: Id = Id(11);
    const C: Id = Id(12);

    fn store(roles: &[Id]) -> Store {
        let mut s = Store::default();
        says(&mut s, roles);
        s
    }

    /// Discord says these are their roles.
    fn says(s: &mut Store, roles: &[Id]) {
        s.keep_member(GUILD, USER, MemberInfo { roles: roles.to_vec(), ..Default::default() });
    }

    fn shown(s: &Store) -> &[Id] {
        &s.members[&(GUILD, USER)].roles
    }

    /// The roles that go out with the next request.
    fn next(s: &Store) -> Option<Vec<Id>> {
        s.next_role_change(GUILD, USER)?.roles
    }

    #[test]
    fn quick_changes_go_one_after_the_other() {
        let mut s = store(&[]);
        assert!(s.change_role(GUILD, USER, A, true));
        assert!(!s.change_role(GUILD, USER, B, true), "it waits for the first");
        assert_eq!(shown(&s), [A, B]);
        assert_eq!(next(&s), Some(vec![A]));
        s.role_change_answered(GUILD, USER, true);
        assert_eq!(next(&s), Some(vec![A, B]));
        s.role_change_answered(GUILD, USER, true);
        assert_eq!(shown(&s), [A, B]);
        assert!(s.next_role_change(GUILD, USER).is_none());
        assert!(s.change_role(GUILD, USER, A, false), "nothing is on its way any more");
    }

    #[test]
    fn what_others_change_meanwhile_stays() {
        let mut s = store(&[A]);
        s.change_role(GUILD, USER, B, true);
        s.change_role(GUILD, USER, A, false);
        // Somebody else gives them C, and Discord tells RustCord.
        says(&mut s, &[A, C]);
        assert_eq!(shown(&s), [C, B]);
        s.role_change_answered(GUILD, USER, true);
        assert_eq!(next(&s), Some(vec![C, B]));
    }

    #[test]
    fn a_refused_change_leaves_what_discord_said_last() {
        let mut s = store(&[A, B]);
        s.change_role(GUILD, USER, A, false);
        assert_eq!(shown(&s), [B]);
        s.role_change_answered(GUILD, USER, false);
        assert_eq!(shown(&s), [A, B]);
        // Refused because somebody else was first: A isn't put back.
        s.change_role(GUILD, USER, A, false);
        says(&mut s, &[B]);
        s.role_change_answered(GUILD, USER, false);
        assert_eq!(shown(&s), [B]);
    }

    #[test]
    fn a_late_answer_undoes_nothing_newer() {
        let mut s = store(&[]);
        s.change_role(GUILD, USER, A, true);
        says(&mut s, &[A]);
        says(&mut s, &[]);
        s.role_change_answered(GUILD, USER, true);
        assert_eq!(shown(&s), []);
    }

    #[test]
    fn all_the_roles_go_out_only_where_rustcord_is_sure_of_them() {
        let alone = |s: &Store| s.next_role_change(GUILD, USER).is_some_and(|c| c.roles.is_none());
        // Somebody RustCord hasn't heard of.
        let mut s = Store::default();
        s.change_role(GUILD, USER, A, true);
        assert!(alone(&s) && s.members.is_empty());
        // Somebody from before a new session, until Discord speaks of them.
        let mut s = store(&[B]);
        s.load_ready(&serde_json::json!({}));
        s.change_role(GUILD, USER, A, true);
        assert!(alone(&s));
        assert_eq!(shown(&s), [B, A]);
        says(&mut s, &[B, C]);
        assert_eq!(next(&s), Some(vec![B, C, A]));
    }

    #[test]
    fn a_deleted_role_is_nobodys() {
        let mut s = store(&[A, B]);
        s.change_role(GUILD, USER, C, true);
        s.remove_role(&serde_json::json!({ "guild_id": "1", "role_id": "10" }));
        assert_eq!(shown(&s), [B, C]);
        assert_eq!(next(&s), Some(vec![B, C]));
    }
}
