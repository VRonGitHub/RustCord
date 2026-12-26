//! What Discord's gateway sends about each server (op 37): its typing,
//! activities and threads once you've opened it, and the member lists you
//! look at. Kept and told as Discord web does: only what changed, never the
//! same thing twice, and all of it again after a reconnect.

use discord::model::Id;
use serde_json::{json, Map, Value};

/// Rows of a member list, a hundred at a time (first and last included).
pub type Rows = Vec<[usize; 2]>;

const FIRST_ROWS: [usize; 2] = [0, 99];

/// The most parts of one list to ask for: the first and those in view.
/// Discord ends a session (4002) that asks for five.
const PARTS: usize = 3;

/// Member lists of channels, and of threads, that stay asked for per server.
const CHANNELS: usize = 5;
const THREADS: usize = 3;

/// One message to the gateway holds about this many bytes at most.
const MESSAGE: usize = 3500;

/// A list of people: a channel's, or that of those in a thread.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum List {
    Channel(Id),
    Thread(Id),
}

struct Server {
    id: Id,
    /// Its typing and activities.
    events: bool,
    threads: bool,
    /// Those opened last come first.
    channels: Vec<(Id, Rows)>,
    thread_lists: Vec<Id>,
}

impl Server {
    fn channels(&self) -> Value {
        Value::Object(self.channels.iter().map(|(c, rows)| (c.to_string(), json!(rows))).collect())
    }

    fn thread_lists(&self) -> Value {
        json!(self.thread_lists.iter().map(Id::to_string).collect::<Vec<_>>())
    }

    /// Only the server's threads go on.
    fn rest(&mut self) {
        self.events = false;
        self.channels.clear();
        self.thread_lists.clear();
    }

    fn whole(&self) -> Value {
        json!({
            "typing": self.events, "threads": self.threads, "activities": self.events, "members": [], "member_updates": false,
            "channels": self.channels(), "thread_member_lists": self.thread_lists(),
        })
    }
}

#[derive(Default)]
pub struct Subscriptions {
    servers: Vec<Server>,
    /// Direct messages and groups whose call was asked after.
    calls: Vec<Id>,
}

impl Subscriptions {
    fn server(&mut self, id: Id) -> &mut Server {
        let at = self.servers.iter().position(|s| s.id == id).unwrap_or_else(|| {
            self.servers.push(Server { id, events: false, threads: false, channels: Vec::new(), thread_lists: Vec::new() });
            self.servers.len() - 1
        });
        &mut self.servers[at]
    }

    /// You opened a server, and maybe see a list of people in it: what to
    /// tell Discord, if it doesn't know yet.
    pub fn open(&mut self, server: Id, list: Option<List>) -> Option<Value> {
        let s = self.server(server);
        let mut new = Map::new();
        if !std::mem::replace(&mut s.events, true) {
            new.insert("typing".into(), json!(true));
            new.insert("activities".into(), json!(true));
        }
        if !std::mem::replace(&mut s.threads, true) {
            new.insert("threads".into(), json!(true));
        }
        match list {
            Some(List::Channel(c)) => match s.channels.iter().position(|(id, _)| *id == c) {
                Some(at) => s.channels[..=at].rotate_right(1),
                None => {
                    s.channels.insert(0, (c, vec![FIRST_ROWS]));
                    s.channels.truncate(CHANNELS);
                    new.insert("channels".into(), s.channels());
                }
            },
            Some(List::Thread(t)) => match s.thread_lists.iter().position(|id| *id == t) {
                Some(at) => s.thread_lists[..=at].rotate_right(1),
                None => {
                    s.thread_lists.insert(0, t);
                    s.thread_lists.truncate(THREADS);
                    new.insert("thread_member_lists".into(), s.thread_lists());
                }
            },
            None => {}
        }
        (!new.is_empty()).then(|| message([(server, Value::Object(new))]))
    }

    /// You opened a direct message or group: whether there's a call in it,
    /// asked once per connection (op 13).
    pub fn open_dm(&mut self, channel: Id) -> Option<Value> {
        if self.calls.contains(&channel) {
            return None;
        }
        self.calls.push(channel);
        Some(json!({ "op": 13, "d": { "channel_id": channel.to_string() } }))
    }

    /// The rows of a channel's list now asked for.
    pub fn rows(&self, server: Id, channel: Id) -> Option<&Rows> {
        let s = self.servers.iter().find(|s| s.id == server)?;
        s.channels.iter().find(|(c, _)| *c == channel).map(|(_, rows)| rows)
    }

    /// You scrolled a channel's list: `rows` are in view (see [`rows_in_view`]).
    pub fn show_rows(&mut self, server: Id, channel: Id, rows: Rows) -> Option<Value> {
        let s = self.server(server);
        let (_, asked) = s.channels.iter_mut().find(|(c, asked)| *c == channel && *asked != rows)?;
        *asked = rows;
        Some(message([(server, json!({ "channels": s.channels() }))]))
    }

    /// A thread was archived or deleted.
    pub fn close_thread(&mut self, server: Id, thread: Id) -> Option<Value> {
        let s = self.servers.iter_mut().find(|s| s.id == server)?;
        let at = s.thread_lists.iter().position(|t| *t == thread)?;
        s.thread_lists.remove(at);
        Some(message([(server, json!({ "thread_member_lists": s.thread_lists() }))]))
    }

    /// You left a server, or it's gone.
    pub fn forget(&mut self, server: Id) {
        self.servers.retain(|s| s.id != server);
    }

    pub fn clear(&mut self) {
        self.servers.clear();
        self.calls.clear();
    }

    /// The connection is back: everything asked for, once more. Servers not
    /// in `open` (those on screen and of your call) keep only their threads,
    /// or, in a `new_session`, nothing.
    pub fn again(&mut self, open: &[Id], new_session: bool) -> Vec<Value> {
        self.calls.clear();
        if new_session {
            self.servers.retain(|s| open.contains(&s.id));
        }
        self.rest(open);
        messages(self.servers.iter())
    }

    /// You've been away a while: the servers not in `open` rest.
    pub fn away(&mut self, open: &[Id]) -> Vec<Value> {
        self.rest(open);
        messages(self.servers.iter().filter(|s| !open.contains(&s.id)))
    }

    fn rest(&mut self, open: &[Id]) {
        self.servers.iter_mut().filter(|s| !open.contains(&s.id)).for_each(Server::rest);
    }
}

fn message(servers: impl IntoIterator<Item = (Id, Value)>) -> Value {
    json!({ "op": 37, "d": { "subscriptions": servers.into_iter().map(|(id, v)| (id.to_string(), v)).collect::<Map<_, _>>() } })
}

/// All that's asked for of `servers`, in as few messages as hold it.
fn messages<'a>(servers: impl Iterator<Item = &'a Server>) -> Vec<Value> {
    let mut out = Vec::new();
    let (mut part, mut size) = (Vec::new(), 0);
    for s in servers {
        let whole = s.whole();
        let more = whole.to_string().len() + 24;
        if size + more > MESSAGE && !part.is_empty() {
            out.push(message(std::mem::take(&mut part)));
            size = 0;
        }
        size += more;
        part.push((s.id, whole));
    }
    if !part.is_empty() {
        out.push(message(part));
    }
    out
}

/// The rows to ask for with a list scrolled to `y`, `height` tall and with
/// rows of `row`: those in view and half as many again on either side, in
/// hundreds, and always the first hundred.
pub fn rows_in_view(y: f32, height: f32, row: f32) -> Rows {
    let rows = |px: f32| (px / row).ceil() as i64;
    let half = rows(height / 2.0);
    let (first, last) = ((rows(y) - half).max(0) as usize, (rows(y + height) + half).max(0) as usize);
    let mut out = Vec::new();
    let mut at = first;
    if first > 0 {
        out.push(FIRST_ROWS);
        at = at.max(100);
    }
    at -= at % 100;
    while at <= last && out.len() < PARTS {
        out.push([at, at + 99]);
        at += 100;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dms_call_is_asked_after_once_per_connection() {
        let mut subs = Subscriptions::default();
        assert_eq!(subs.open_dm(Id(5)), Some(json!({ "op": 13, "d": { "channel_id": "5" } })));
        assert_eq!(subs.open_dm(Id(5)), None);
        subs.again(&[], false);
        assert!(subs.open_dm(Id(5)).is_some());
    }

    const A: Id = Id(10);
    const B: Id = Id(20);

    fn body(v: Option<Value>) -> String {
        let v = v.expect("something to tell");
        assert_eq!(v["op"], 37);
        v["d"]["subscriptions"].to_string()
    }

    #[test]
    fn a_server_is_asked_for_once_and_then_only_whats_new() {
        let mut s = Subscriptions::default();
        assert_eq!(body(s.open(A, Some(List::Channel(Id(1))))), r#"{"10":{"typing":true,"activities":true,"threads":true,"channels":{"1":[[0,99]]}}}"#);
        assert_eq!(s.open(A, Some(List::Channel(Id(1)))), None, "the same channel again");
        // (With the member list hidden there is nothing more to ask for.)
        assert_eq!(s.open(A, None), None);
        assert_eq!(body(s.open(A, Some(List::Channel(Id(2))))), r#"{"10":{"channels":{"2":[[0,99]],"1":[[0,99]]}}}"#);
        assert_eq!(body(s.open(B, None)), r#"{"20":{"typing":true,"activities":true,"threads":true}}"#);
        assert_eq!(body(s.open(A, Some(List::Thread(Id(7))))), r#"{"10":{"thread_member_lists":["7"]}}"#);
        assert_eq!(body(s.close_thread(A, Id(7))), r#"{"10":{"thread_member_lists":[]}}"#);
        assert_eq!(s.close_thread(A, Id(7)), None);
    }

    #[test]
    fn five_lists_stay_and_the_one_opened_longest_ago_goes() {
        let mut s = Subscriptions::default();
        for c in 1..=5 {
            s.open(A, Some(List::Channel(Id(c))));
        }
        assert_eq!(s.open(A, Some(List::Channel(Id(1)))), None);
        s.open(A, Some(List::Channel(Id(6))));
        let kept: Vec<u64> = s.servers[0].channels.iter().map(|(c, _)| c.0).collect();
        assert_eq!(kept, [6, 1, 5, 4, 3]);
    }

    #[test]
    fn scrolling_asks_for_the_rows_in_view_and_only_when_they_change() {
        let mut s = Subscriptions::default();
        s.open(A, Some(List::Channel(Id(1))));
        assert_eq!(s.show_rows(A, Id(1), vec![[0, 99]]), None);
        assert_eq!(body(s.show_rows(A, Id(1), vec![[0, 99], [100, 199]])), r#"{"10":{"channels":{"1":[[0,99],[100,199]]}}}"#);
        assert_eq!(s.show_rows(A, Id(2), vec![[0, 99]]), None, "a list that isn't open");
        // Coming back to it keeps the rows it was at.
        assert_eq!(s.open(A, Some(List::Channel(Id(1)))), None);
        assert_eq!(s.rows(A, Id(1)), Some(&vec![[0, 99], [100, 199]]));
    }

    #[test]
    fn the_rows_in_view_are_worked_out_like_discord_webs() {
        // 44 px rows in a list 880 px tall: 20 rows, and 10 more either side.
        let at = |row: f32| rows_in_view(row * 44.0, 880.0, 44.0);
        assert_eq!(at(0.0), [[0, 99]]);
        assert_eq!(at(9.0), [[0, 99]]);
        assert_eq!(at(70.0), [[0, 99], [100, 199]], "20 + 10 below row 70");
        assert_eq!(at(150.0), [[0, 99], [100, 199]]);
        assert_eq!(at(500.0), [[0, 99], [400, 499], [500, 599]]);
        assert_eq!(at(520.0), [[0, 99], [500, 599]]);
        // Never the five parts Discord ends a session for.
        assert!(rows_in_view(44_000.0, 20_000.0, 44.0).len() <= PARTS);
    }

    #[test]
    fn after_a_reconnect_everything_is_asked_for_again() {
        let whole_a = r#"{"typing":true,"threads":true,"activities":true,"members":[],"member_updates":false,"channels":{"1":[[0,99]]},"thread_member_lists":[]}"#;
        let resting = r#"{"typing":false,"threads":true,"activities":false,"members":[],"member_updates":false,"channels":{},"thread_member_lists":[]}"#;
        let two = || {
            let mut s = Subscriptions::default();
            s.open(B, Some(List::Channel(Id(2))));
            s.open(A, Some(List::Channel(Id(1))));
            s
        };
        let text = |m: Vec<Value>| m.into_iter().map(|v| body(Some(v))).collect::<Vec<_>>();
        // The same session goes on: the server you aren't in rests.
        let mut s = two();
        assert_eq!(text(s.again(&[A], false)), [format!(r#"{{"20":{resting},"10":{whole_a}}}"#)]);
        assert_eq!(body(s.open(B, None)), r#"{"20":{"typing":true,"activities":true}}"#);
        // A new one knows nothing of it.
        let mut s = two();
        assert_eq!(text(s.again(&[A], true)), [format!(r#"{{"10":{whole_a}}}"#)]);
        assert!(Subscriptions::default().again(&[A], true).is_empty(), "nothing to tell at the first start");
        // Away for a while: only the others change.
        assert_eq!(text(two().away(&[A])), [format!(r#"{{"20":{resting}}}"#)]);
    }

    #[test]
    fn many_servers_go_in_several_messages() {
        let mut s = Subscriptions::default();
        for id in 1..=60 {
            s.open(Id(1_000_000_000_000_000_000 + id), None);
        }
        let all = s.again(&[], false);
        assert!(all.len() > 1 && all.iter().all(|m| m.to_string().len() < 4096));
        assert_eq!(all.iter().map(|m| m["d"]["subscriptions"].as_object().unwrap().len()).sum::<usize>(), 60);
    }
}
