//! Channel tabs, as Discord's `ChannelTabsStore` keeps them: each tab has its
//! own back / forward history, and the pinned ones stay in front.

use discord::model::Id;
use serde::{Deserialize, Serialize};

/// Discord's limit (only its staff get more).
pub const MAX: usize = 9;
/// Places one tab can go back through.
const HISTORY: usize = 50;
/// How much of its source's history a new tab starts with, its own place included.
const CARRIED: usize = 11;
/// Closed tabs that can be reopened.
const CLOSED: usize = 10;

/// A page that isn't a channel.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Page {
    Friends,
    Requests,
    Nitro,
    Shop,
    Quests,
    Discover,
}

/// Where a tab is: a channel (of a server, or a DM), or one of the pages.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub guild: Option<Id>,
    pub channel: Option<Id>,
    pub page: Option<Page>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tab {
    pub id: u64,
    pub pinned: bool,
    entries: Vec<Place>,
    index: usize,
    /// The channel open beside this tab's (split view).
    pub beside: Option<Id>,
    /// Where the chat was scrolled to when the tab was left: the channel, and
    /// the message at the top with its offset (None: at the newest).
    #[serde(skip)]
    pub scroll: Option<(Id, Option<(Id, f32)>)>,
}

impl Tab {
    pub fn place(&self) -> Place {
        self.entries.get(self.index).copied().unwrap_or_default()
    }

    fn push(&mut self, place: Place) {
        self.entries.truncate(self.index + 1);
        self.entries.push(place);
        let over = self.entries.len().saturating_sub(HISTORY);
        self.entries.drain(..over);
        self.index = self.entries.len() - 1;
    }
}

/// What following the app somewhere did to the tabs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Visit {
    /// Nothing: the active tab is there already.
    Same,
    /// The active tab went there (or a first tab was made).
    Moved,
    /// A pinned tab stays put: another tab shows the place now.
    Switched,
    /// As `Switched`, but with every tab taken the pinned one was unpinned
    /// and went there itself.
    Unpinned,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tabs {
    tabs: Vec<Tab>,
    active: u64,
    next: u64,
    #[serde(skip)]
    closed: Vec<(Place, usize, bool)>,
    /// (a tab, the tab it was opened from): closing one returns to the other.
    #[serde(skip)]
    opener: Option<(u64, u64)>,
}

impl Tabs {
    pub fn all(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_full(&self) -> bool {
        self.tabs.len() >= MAX
    }

    pub fn active_id(&self) -> u64 {
        self.active
    }

    pub fn active(&self) -> Option<&Tab> {
        self.get(self.active)
    }

    pub fn active_mut(&mut self) -> Option<&mut Tab> {
        let id = self.active;
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn get(&self, id: u64) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    fn position(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn pinned(&self) -> usize {
        self.tabs.iter().filter(|t| t.pinned).count()
    }

    fn make(&mut self, source: Option<u64>, place: Place) -> Tab {
        let mut entries = source.and_then(|id| self.get(id)).map_or_else(Vec::new, |t| {
            t.entries[t.index.saturating_sub(CARRIED - 1)..=t.index].to_vec()
        });
        if entries.last() != Some(&place) {
            entries.push(place);
        }
        let over = entries.len().saturating_sub(CARRIED);
        entries.drain(..over);
        self.next += 1;
        let index = entries.len() - 1;
        Tab { id: self.next, entries, index, ..Default::default() }
    }

    fn focus_new(&mut self, id: u64) {
        self.opener = Some((id, self.active));
        self.active = id;
    }

    /// A new tab on `place` with the active one's history behind it, at the
    /// end. None when every tab is taken.
    pub fn open(&mut self, place: Place, focus: bool) -> Option<u64> {
        if self.is_full() {
            return None;
        }
        let source = self.position(self.active).map(|_| self.active);
        let tab = self.make(source, place);
        let id = tab.id;
        self.tabs.push(tab);
        if source.is_none() {
            self.active = id;
        } else if focus {
            self.focus_new(id);
        }
        Some(id)
    }

    /// A copy of `id`, right after it (unpinned), and in front.
    pub fn duplicate(&mut self, id: u64) -> Option<u64> {
        if self.is_full() {
            return None;
        }
        let from = self.position(id)?;
        self.next += 1;
        let copy = Tab { id: self.next, pinned: false, ..self.tabs[from].clone() };
        let id = copy.id;
        let at = (from + 1).max(self.pinned());
        self.tabs.insert(at, copy);
        self.focus_new(id);
        Some(id)
    }

    /// The app went to `place` by itself (a click in the lists, a link…).
    pub fn visit(&mut self, place: Place) -> Visit {
        let Some(at) = self.position(self.active) else {
            self.open(place, true);
            return Visit::Moved;
        };
        if self.tabs[at].place() == place {
            return Visit::Same;
        }
        self.opener = None;
        if !self.tabs[at].pinned {
            self.tabs[at].push(place);
            return Visit::Moved;
        }
        if let Some(there) = self.tabs.iter().find(|t| t.place() == place) {
            self.active = there.id;
            return Visit::Switched;
        }
        if self.is_full() {
            let id = self.active;
            self.set_pinned(id, false);
            if let Some(tab) = self.active_mut() {
                tab.push(place);
            }
            return Visit::Unpinned;
        }
        self.open(place, true);
        Visit::Switched
    }

    /// Back (-1) or forward (1) in the active tab's history.
    pub fn step(&mut self, delta: isize) -> Option<Place> {
        self.opener = None;
        let tab = self.active_mut()?;
        let index = tab.index.checked_add_signed(delta).filter(|&i| i < tab.entries.len())?;
        tab.index = index;
        Some(tab.place())
    }

    pub fn can_step(&self, delta: isize) -> bool {
        self.active().is_some_and(|t| t.index.checked_add_signed(delta).is_some_and(|i| i < t.entries.len()))
    }

    /// Where the active tab has been, newest first, the current place left out.
    pub fn past(&self) -> impl Iterator<Item = Place> + '_ {
        self.active().into_iter().flat_map(|t| t.entries[..t.index].iter().rev().copied())
    }

    pub fn activate(&mut self, id: u64) -> bool {
        if id == self.active || self.get(id).is_none() {
            return false;
        }
        if self.opener.is_some_and(|(tab, from)| !((self.active == tab && id == from) || (self.active == from && id == tab))) {
            self.opener = None;
        }
        self.active = id;
        true
    }

    fn remember_closed(&mut self, tab: &Tab, at: usize) {
        let place = tab.place();
        self.closed.retain(|(p, ..)| *p != place);
        self.closed.insert(0, (place, at, tab.pinned));
        self.closed.truncate(CLOSED);
    }

    /// Close a tab (never the only one). The one in front hands over to the
    /// tab it was opened from, else its right-hand neighbour, else the left.
    pub fn close(&mut self, id: u64) -> bool {
        let Some(at) = self.position(id).filter(|_| self.tabs.len() > 1) else { return false };
        if id == self.active {
            let back = self.opener.and_then(|(tab, from)| if tab == id { Some(from) } else if from == id { Some(tab) } else { None });
            let next = back.filter(|&b| self.get(b).is_some()).unwrap_or_else(|| self.tabs.get(at + 1).unwrap_or_else(|| &self.tabs[at - 1]).id);
            self.active = next;
        }
        let tab = self.tabs.remove(at);
        self.opener = self.opener.filter(|&(a, b)| a != id && b != id);
        self.remember_closed(&tab, at);
        true
    }

    /// What "Close Other Tabs" (or, with `right`, "Close Tabs to the Right")
    /// would close: never a pinned tab.
    pub fn closable(&self, id: u64, right: bool) -> Vec<u64> {
        let Some(at) = self.position(id) else { return Vec::new() };
        self.tabs.iter().enumerate().filter(|&(i, t)| !t.pinned && i != at && (!right || i > at)).map(|(_, t)| t.id).collect()
    }

    pub fn close_many(&mut self, id: u64, right: bool) {
        let gone = self.closable(id, right);
        if gone.is_empty() {
            return;
        }
        if gone.contains(&self.active) {
            self.active = id;
        }
        // From the right, so that reopening puts each back where it was.
        for at in (0..self.tabs.len()).rev() {
            if gone.contains(&self.tabs[at].id) {
                let tab = self.tabs.remove(at);
                self.remember_closed(&tab, at);
            }
        }
        self.opener = None;
    }

    pub fn has_closed(&self) -> bool {
        !self.closed.is_empty()
    }

    /// The last closed tab, back where it was and in front. None when there's
    /// none, or no room.
    pub fn reopen(&mut self) -> Option<u64> {
        if self.is_full() || self.closed.is_empty() {
            return None;
        }
        let (place, at, pinned) = self.closed.remove(0);
        let mut tab = self.make(None, place);
        tab.pinned = pinned;
        let id = tab.id;
        let split = self.pinned();
        let at = if pinned { at.min(split) } else { at.clamp(split, self.tabs.len()) };
        self.tabs.insert(at, tab);
        self.active = id;
        self.opener = None;
        Some(id)
    }

    /// Drag a tab to `to`; pinned and unpinned tabs don't mix.
    pub fn move_to(&mut self, id: u64, to: usize) -> bool {
        let Some(from) = self.position(id) else { return false };
        let pinned = self.pinned();
        let (low, high) = if self.tabs[from].pinned { (0, pinned - 1) } else { (pinned, self.tabs.len() - 1) };
        let to = to.clamp(low, high);
        if to == from {
            return false;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        true
    }

    /// Pinning (or unpinning) puts the tab at the end of the pinned ones.
    pub fn set_pinned(&mut self, id: u64, pinned: bool) {
        let Some(at) = self.position(id).filter(|&at| self.tabs[at].pinned != pinned) else { return };
        let mut tab = self.tabs.remove(at);
        tab.pinned = pinned;
        let to = self.pinned();
        self.tabs.insert(to, tab);
    }

    /// Ctrl + Tab's tab: the one after the open one (or before it), round
    /// the bar.
    pub fn beside(&self, next: bool) -> Option<u64> {
        let (at, n) = (self.position(self.active)?, self.tabs.len());
        Some(self.tabs[if next { at + 1 } else { at + n - 1 } % n].id)
    }

    /// The tab of Ctrl + Shift + `n`: 9 is the last one.
    pub fn nth(&self, n: u8) -> Option<u64> {
        let tab = if n == 9 { self.tabs.last() } else { self.tabs.get(usize::from(n).checked_sub(1)?) };
        tab.map(|t| t.id)
    }

    /// A channel was deleted (or its server left): the tabs behind that were
    /// on it close, and no split keeps it. The one in front stays for the app
    /// to move on.
    pub fn forget(&mut self, gone: impl Fn(Place) -> bool) {
        let active = self.active;
        self.tabs.retain(|t| t.id == active || !gone(t.place()));
        for tab in &mut self.tabs {
            if tab.beside.is_some_and(|c| gone(Place { channel: Some(c), ..Default::default() })) {
                tab.beside = None;
            }
        }
        self.closed.retain(|(p, ..)| !gone(*p));
        self.opener = self.opener.filter(|&(a, b)| self.tabs.iter().any(|t| t.id == a) && self.tabs.iter().any(|t| t.id == b));
    }

    /// Make tabs read from disk usable: a file may be cut short or edited.
    pub fn restored(mut self) -> Self {
        let mut seen = std::collections::HashSet::new();
        self.tabs.retain(|t| !t.entries.is_empty() && seen.insert(t.id));
        self.tabs.sort_by_key(|t| !t.pinned);
        self.tabs.truncate(MAX);
        for tab in &mut self.tabs {
            tab.index = tab.index.min(tab.entries.len() - 1);
        }
        self.next = self.tabs.iter().map(|t| t.id).max().unwrap_or(0).max(self.next);
        if self.get(self.active).is_none() {
            self.active = self.tabs.first().map_or(0, |t| t.id);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(c: u64) -> Place {
        Place { guild: Some(Id(1)), channel: Some(Id(c)), page: None }
    }

    #[test]
    fn ctrl_tab_goes_round_the_bar() {
        let mut t = Tabs::default();
        t.visit(place(1));
        let a = t.active_id();
        let b = t.open(place(2), false).unwrap();
        let c = t.open(place(3), false).unwrap();
        let mut seen = Vec::new();
        for _ in 0..3 {
            t.activate(t.beside(true).unwrap());
            seen.push(t.active_id());
        }
        assert_eq!(seen, [b, c, a]);
        assert_eq!(t.beside(false), Some(c));
    }

    /// Tabs on channels 10, 11, … with the first in front.
    fn tabs(n: u64) -> Tabs {
        let mut t = Tabs::default();
        t.visit(place(10));
        for c in 1..n {
            t.open(place(10 + c), false);
        }
        t
    }

    fn channels(t: &Tabs) -> Vec<u64> {
        t.all().iter().map(|t| t.place().channel.unwrap().0).collect()
    }

    fn front(t: &Tabs) -> u64 {
        t.active().unwrap().place().channel.unwrap().0
    }

    #[test]
    fn each_tab_has_its_own_history() {
        let mut t = Tabs::default();
        assert_eq!(t.visit(place(10)), Visit::Moved);
        assert_eq!(t.visit(place(10)), Visit::Same);
        t.visit(place(11));
        let first = t.active_id();
        // A new tab carries the history it was opened from, then goes its own way.
        let second = t.open(place(20), true).unwrap();
        t.visit(place(21));
        assert_eq!(t.step(-1), Some(place(20)));
        assert_eq!(t.step(-1), Some(place(11)));
        t.activate(first);
        assert_eq!(front(&t), 11);
        assert!(!t.can_step(1));
        assert_eq!(t.step(-1), Some(place(10)));
        assert_eq!(t.step(-1), None);
        // Going somewhere new drops what was ahead.
        t.visit(place(12));
        assert!(!t.can_step(1));
        assert_eq!(t.past().collect::<Vec<_>>(), vec![place(10)]);
        t.activate(second);
        assert_eq!(front(&t), 11);
        assert!(t.can_step(1));
    }

    #[test]
    fn history_is_capped() {
        let mut t = Tabs::default();
        for c in 0..200 {
            t.visit(place(c));
        }
        assert_eq!(t.past().count(), HISTORY - 1);
        t.open(place(500), true);
        assert_eq!(t.past().count(), CARRIED - 1);
    }

    #[test]
    fn closing_picks_the_opener_then_the_right_then_the_left() {
        let mut t = tabs(3);
        let ids: Vec<u64> = t.all().iter().map(|t| t.id).collect();
        t.activate(ids[1]);
        assert!(t.close(ids[1]));
        assert_eq!(front(&t), 12);
        assert!(t.close(ids[2]));
        assert_eq!(front(&t), 10);
        assert!(!t.close(ids[0]), "the only tab stays");

        let mut t = tabs(3);
        let new = t.open(place(20), true).unwrap();
        t.close(new);
        assert_eq!(front(&t), 10, "back to the tab it was opened from");
    }

    #[test]
    fn reopening_puts_tabs_back_where_they_were() {
        let mut t = tabs(4);
        let ids: Vec<u64> = t.all().iter().map(|t| t.id).collect();
        t.close_many(ids[1], true);
        assert_eq!(channels(&t), [10, 11]);
        t.reopen();
        t.reopen();
        assert_eq!(channels(&t), [10, 11, 12, 13]);
        assert_eq!(front(&t), 13);
        assert_eq!(t.reopen(), None);
    }

    #[test]
    fn pinned_tabs_stay_in_front_and_survive_close_other() {
        let mut t = tabs(4);
        let ids: Vec<u64> = t.all().iter().map(|t| t.id).collect();
        t.set_pinned(ids[2], true);
        assert_eq!(channels(&t), [12, 10, 11, 13]);
        assert!(!t.move_to(ids[2], 3), "a pinned tab can't join the others");
        assert!(t.move_to(ids[3], 0));
        assert_eq!(channels(&t), [12, 13, 10, 11]);
        assert_eq!(t.closable(ids[0], false), vec![ids[3], ids[1]]);
        t.close_many(ids[0], false);
        assert_eq!(channels(&t), [12, 10]);
    }

    #[test]
    fn a_pinned_tab_does_not_navigate_away() {
        let mut t = tabs(2);
        let first = t.active_id();
        t.set_pinned(first, true);
        assert_eq!(t.visit(place(11)), Visit::Switched);
        assert_eq!((t.len(), front(&t)), (2, 11));
        t.activate(first);
        assert_eq!(t.visit(place(30)), Visit::Switched);
        assert_eq!((t.len(), front(&t)), (3, 30));
        assert_eq!(t.get(first).unwrap().place(), place(10));

        let mut t = tabs(MAX as u64);
        let first = t.active_id();
        t.set_pinned(first, true);
        assert_eq!(t.visit(place(99)), Visit::Unpinned);
        assert!(!t.active().unwrap().pinned);
        assert_eq!((t.len(), front(&t)), (MAX, 99));
    }

    #[test]
    fn there_is_a_limit_and_a_duplicate_sits_next_to_its_original() {
        let mut t = tabs(2);
        let first = t.active_id();
        t.duplicate(first).unwrap();
        assert_eq!(channels(&t), [10, 10, 11]);
        let mut t = tabs(MAX as u64);
        assert_eq!(t.open(place(99), true), None);
        assert_eq!(t.duplicate(t.active_id()), None);
        assert_eq!(t.nth(1), Some(t.all()[0].id));
        assert_eq!(t.nth(9), Some(t.all()[MAX - 1].id));
    }

    #[test]
    fn a_deleted_channel_closes_the_tabs_behind() {
        let mut t = tabs(3);
        let first = t.active_id();
        t.active_mut().unwrap().beside = Some(Id(11));
        t.forget(|p| p.channel == Some(Id(11)) || p.channel == Some(Id(10)));
        assert_eq!(channels(&t), [10, 12], "the one in front is left for the app to move");
        assert_eq!(t.get(first).unwrap().beside, None);
    }

    #[test]
    fn saved_tabs_come_back() {
        let mut t = tabs(3);
        let ids: Vec<u64> = t.all().iter().map(|t| t.id).collect();
        t.set_pinned(ids[2], true);
        t.activate(ids[1]);
        t.active_mut().unwrap().beside = Some(Id(50));
        let back = serde_json::from_str::<Tabs>(&serde_json::to_string(&t).unwrap()).unwrap().restored();
        assert_eq!(channels(&back), [12, 10, 11]);
        assert_eq!((front(&back), back.active().unwrap().beside), (11, Some(Id(50))));
        assert!(back.all()[0].pinned);
        let mut back = back;
        assert!(back.open(place(1), false).unwrap() > ids[2], "ids aren't reused");
        // A broken file gives usable tabs, not a panic.
        let broken: Tabs = serde_json::from_str(r#"{"active":9,"tabs":[{"id":1,"index":7,"entries":[{"guild":null}]},{"id":2,"entries":[]}]}"#).unwrap();
        let broken = broken.restored();
        assert_eq!((broken.len(), broken.active_id()), (1, 1));
        assert_eq!(broken.active().unwrap().place(), Place::default());
    }
}
