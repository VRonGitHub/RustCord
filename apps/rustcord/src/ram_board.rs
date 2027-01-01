//! The RAM leaderboard (Settings → RAM Leaderboard): who runs RustCord with
//! the least memory. Nothing here is measured or sent unless you join it.
//!
//! When you join, Discord confirms once that the account is yours, as for any
//! app you authorise there, and rustcord.app takes your name and picture from
//! Discord. After that RustCord measures itself once a minute while its window
//! is open, keeps the lowest average there was (your record), and sends that
//! minutes after it was set and a few times a day, with a secret of this
//! install's in place of a login. The site's side is `website/lib/ram.js`.
//!
//! What comes back is the same for everybody and partly about strangers, so
//! none of it is trusted: it's read into numbers, an ID, a picture's hash and
//! a name, and each has to look exactly like one. The picture's address is put
//! together here, from Discord's own server. Nothing in it is a link, and
//! nothing in it is ever opened or run.

use std::borrow::Cow;

use crate::registry;
use discord::model::{Id, User};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const SITE: &str = "https://rustcord.app/api/ram";
/// RustCord's application on Discord, and the page Discord's answer is for.
/// (It never goes there: RustCord reads the answer and posts it itself.)
pub const APPLICATION: &str = "1586801952526700547";
pub const CALLBACK: &str = "https://rustcord.app/api/discord/callback";

/// How long RustCord measures before the first average goes out, in minutes.
pub const ENOUGH: u32 = 30;
/// The average goes over about this many minutes with the window open.
const SPAN: u32 = 8 * 60;
/// Seconds between two reports, and until a new record may go out. (The site
/// takes one from nine minutes after the last report.)
const EVERY: u64 = 6 * 3600;
const SOON: u64 = 600;
/// Averages from here on count in the usual list, in MB (`LEAST` on the site).
const LEAST: f32 = 10.0;
/// The most people a list shows, and the longest answer that is read (a full
/// one is about 80 KB).
const TOP: usize = 100;
const MAX_ANSWER: usize = 256 * 1024;

/// A system people run RustCord on. They count memory differently, so each
/// has its own list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    Windows,
    Mac,
    Linux,
}

impl System {
    pub const ALL: [System; 3] = [System::Windows, System::Mac, System::Linux];
    pub const HERE: System = if cfg!(windows) {
        System::Windows
    } else if cfg!(target_os = "macos") {
        System::Mac
    } else {
        System::Linux
    };

    fn key(self) -> &'static str {
        match self {
            System::Windows => "windows",
            System::Mac => "macos",
            System::Linux => "linux",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            System::Windows => "Windows",
            System::Mac => "macOS",
            System::Linux => "Linux",
        }
    }
}

/// The lowest average there was, in MB, and when (Unix seconds).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub mb: f32,
    pub at: u64,
}

/// An account of yours that is on the leaderboard, as RustCord's settings
/// keep it. (On this PC only: a backup of the settings leaves it out.)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Own {
    pub id: Id,
    /// The average in MB, and over how many minutes it goes.
    #[serde(default)]
    pub mb: f32,
    #[serde(default)]
    pub minutes: u32,
    /// The records among the averages from 10 MB on, and among those below.
    #[serde(default)]
    best: Option<Record>,
    #[serde(default)]
    low: Option<Record>,
    /// When they last went out (Unix seconds).
    #[serde(default)]
    pub sent: u64,
    /// What went out then, in settings from before there were records.
    /// (Kept until this account measures again, which makes a record of it.)
    #[serde(default, skip_serializing_if = "nothing")]
    listed: f32,
}

fn nothing(mb: &f32) -> bool {
    *mb <= 0.0
}

impl Own {
    pub fn new(id: Id) -> Own {
        Own { id, mb: 0.0, minutes: 0, best: None, low: None, sent: 0, listed: 0.0 }
    }

    /// The record: among the averages from 10 MB on, or (`any`) among all.
    pub fn record(&self, any: bool) -> Option<Record> {
        let before = (self.listed > 0.0).then_some(Record { mb: self.listed, at: self.sent });
        let all = [self.best, self.low, before].into_iter().flatten();
        all.filter(|record| any || !is_low(record.mb)).min_by(|a, b| a.mb.total_cmp(&b.mb))
    }

    /// What goes out: the record, and the one below 10 MB if there are both.
    pub fn records(&self) -> Option<(f32, Option<f32>)> {
        let low = self.low.map(|record| record.mb);
        self.best.map(|record| (record.mb, low)).or(low.map(|low| (low, None)))
    }

    /// Another minute's figure. Old ones fade once there are enough, and then
    /// the average can be a record.
    pub fn add(&mut self, mb: f32, now: u64) {
        if !mb.is_finite() || mb <= 0.0 {
            return;
        }
        if self.listed > 0.0 {
            let before = Record { mb: self.listed, at: self.sent };
            self.listed = 0.0;
            self.keep(before);
        }
        self.minutes = self.minutes.saturating_add(1).min(SPAN);
        self.mb += (mb - self.mb) / self.minutes as f32;
        if self.minutes >= ENOUGH {
            self.keep(Record { mb: self.mb, at: now });
        }
    }

    /// Takes a lower average than the one so far, going by what is shown.
    fn keep(&mut self, new: Record) {
        let record = if is_low(new.mb) { &mut self.low } else { &mut self.best };
        if record.is_none_or(|old| tenths(new.mb) < tenths(old.mb)) {
            *record = Some(new);
        }
    }

    /// Whether the record goes out now: again after a while, so that the site
    /// knows you're still there, and sooner if it's new. (A clock that was put
    /// back doesn't hold it up.)
    pub fn due(&self, now: u64) -> bool {
        let new = [self.best, self.low].into_iter().flatten().any(|record| record.at > self.sent);
        let wait = if new { SOON } else { EVERY };
        self.minutes >= ENOUGH && (now < self.sent || now - self.sent >= wait)
    }
}

/// Somebody on a list.
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub id: Id,
    /// Plain text, and empty for a name that isn't shown.
    pub name: String,
    picture: Option<String>,
    pub mb: f32,
    /// When that record came (Unix seconds; 0: not known).
    pub at: i64,
}

impl Person {
    /// Their picture on Discord's own server.
    pub fn picture(&self, size: u32) -> String {
        match &self.picture {
            Some(hash) => format!("https://cdn.discordapp.com/avatars/{}/{hash}.png?size={size}", self.id),
            None => format!("https://cdn.discordapp.com/embed/avatars/{}.png", (self.id.0 >> 22) % 6),
        }
    }

    /// Without a picture of their own.
    pub fn new(id: Id, name: &str, mb: f32, at: i64) -> Person {
        Person { id, name: plain(name), picture: None, mb, at }
    }

    /// You, as others see you once the list has your record.
    pub fn you(user: &User, record: Record) -> Person {
        let picture = user.avatar.clone().filter(|hash| is_hash(hash));
        Person { picture, ..Person::new(user.id, user.real_name(), record.mb, record.at as i64) }
    }
}

/// One system's list, the least memory first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    /// Everybody on it, also those below the shown ones.
    pub people: u32,
    pub top: Vec<Person>,
    /// How many people have each whole number of MB.
    pub marks: Vec<(u32, u32)>,
}

/// Where somebody stands: exactly, or from how many use less.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    At(u32),
    About(u32),
}

/// As the site keeps averages, and as they are shown.
fn tenths(mb: f32) -> f32 {
    (mb * 10.0).round()
}

/// An average that only counts under "Any number".
pub fn is_low(mb: f32) -> bool {
    tenths(mb) < LEAST * 10.0
}

impl List {
    /// This list with the records below 10 MB in front (unless some of those aren't listed: they
    /// would be missing in between), and everybody once. `also`: how many people have each whole
    /// number of MB here besides one of those.
    fn with(&self, low: List, also: Vec<(u32, u32)>) -> List {
        let mut top = low.top;
        if low.people as usize <= top.len() {
            let below: Vec<Id> = top.iter().map(|p| p.id).collect();
            top.extend(self.top.iter().filter(|p| !below.contains(&p.id)).cloned());
            top.truncate(TOP);
        }
        let also: std::collections::HashMap<u32, u32> = also.into_iter().collect();
        let mut marks = low.marks;
        marks.extend(self.marks.iter().map(|(mb, n)| (*mb, n.saturating_sub(also.get(mb).copied().unwrap_or(0)))).filter(|(_, n)| *n > 0));
        let twice = also.values().fold(0, |sum: u32, n| sum.saturating_add(*n));
        let people = low.people.saturating_add(self.people).saturating_sub(twice).max(top.len() as u32);
        List { people, top, marks }
    }

    /// This list with you where your record belongs: the site's can be from before it. (Unchanged
    /// if it has that one, or a lower one from another PC, and if you're below the shown ones.)
    pub fn with_you(&self, you: Person) -> Cow<'_, List> {
        let before = self.top.iter().position(|p| p.id == you.id);
        // (The last of those with the same number: theirs came first.)
        let place = self.top.iter().filter(|p| p.id != you.id).take_while(|p| tenths(p.mb) <= tenths(you.mb)).count();
        let all = self.people as usize <= self.top.len();
        let belongs = match before {
            Some(i) => tenths(you.mb) < tenths(self.top[i].mb),
            None => all || place < self.top.len(),
        };
        if !belongs {
            return Cow::Borrowed(self);
        }
        let mut list = self.clone();
        match before {
            Some(i) => drop(list.top.remove(i)),
            None => list.people += u32::from(all),
        }
        list.top.insert(place, you);
        list.top.truncate(TOP);
        Cow::Owned(list)
    }

    /// Where `who` stands with `mb`, in a list that has them if they belong on it
    /// ([`List::with_you`]).
    pub fn place(&self, who: Id, mb: f32) -> Option<Place> {
        if let Some(i) = self.top.iter().position(|p| p.id == who) {
            return Some(Place::At(i as u32 + 1));
        }
        // Everybody is listed: they aren't on it yet.
        if self.people as usize <= self.top.len() {
            return None;
        }
        // (Those with the same whole number are taken to be spread over it.)
        let less: f32 = self.marks.iter().map(|(whole, n)| (mb - *whole as f32).clamp(0.0, 1.0) * *n as f32).sum();
        Some(Place::About((less as u32).max(self.top.len() as u32).saturating_add(1).min(self.people)))
    }
}

/// The lists, in [`System::ALL`]'s order: those from 10 MB on, and everybody.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    lists: [[List; 2]; 3],
}

impl Board {
    /// `lists`: each system's records from 10 MB on, those below, and how many people have each
    /// whole number of MB in the first list besides one in the second.
    pub fn new(lists: [(List, List, Vec<(u32, u32)>); 3]) -> Board {
        Board { lists: lists.map(|(usual, low, also)| [usual.with(low, also), usual]).map(|[any, usual]| [usual, any]) }
    }

    /// The list from 10 MB on, or (`any`) the one everybody is on.
    pub fn of(&self, system: System, any: bool) -> &List {
        &self.lists[system as usize][usize::from(any)]
    }

    /// `who` has left one of a system's lists.
    pub fn forget(&mut self, system: System, who: Id) {
        for list in &mut self.lists[system as usize] {
            let before = list.top.len();
            list.top.retain(|p| p.id != who);
            list.people = list.people.saturating_sub((before - list.top.len()) as u32);
        }
    }

    /// Reads the site's answer; None if it isn't one.
    pub fn parse(answer: &[u8]) -> Option<Board> {
        #[derive(Deserialize)]
        struct Row {
            id: String,
            name: String,
            picture: Option<String>,
            mb: f32,
            #[serde(default)]
            at: i64,
        }
        #[derive(Default, Deserialize)]
        struct Rows {
            people: u32,
            top: Vec<Row>,
            marks: Vec<(u32, u32)>,
            /// The records below 10 MB, and how many people have each whole number of MB in the
            /// usual list `also`.
            low: Option<Box<Rows>>,
            #[serde(default)]
            also: Vec<(u32, u32)>,
        }
        let person = |row: Row| {
            let number = (15..=20).contains(&row.id.len()) && row.id.bytes().all(|b| b.is_ascii_digit());
            let id = Id(row.id.parse().ok().filter(|_| number)?);
            let picture = row.picture.filter(|hash| is_hash(hash));
            (row.mb.is_finite() && row.mb > 0.0).then(|| Person { id, name: plain(&row.name), picture, mb: row.mb, at: row.at })
        };
        let list = |rows: Rows| {
            let mut top: Vec<Person> = rows.top.into_iter().filter_map(person).take(TOP).collect();
            top.sort_by(|a, b| a.mb.total_cmp(&b.mb));
            List { people: rows.people.max(top.len() as u32), top, marks: rows.marks }
        };
        let mut all: std::collections::HashMap<String, Value> = serde_json::from_slice(answer).ok()?;
        let mut lists: [(List, List, Vec<(u32, u32)>); 3] = Default::default();
        for system in System::ALL {
            let mut rows: Rows = serde_json::from_value(all.remove(system.key())?).ok()?;
            let mut low = rows.low.take().map(|low| *low).unwrap_or_default();
            let also = std::mem::take(&mut low.also);
            lists[system as usize] = (list(rows), list(low), also);
        }
        Some(Board::new(lists))
    }
}

/// A picture's hash as Discord writes them.
fn is_hash(text: &str) -> bool {
    let hash = text.strip_prefix("a_").unwrap_or(text);
    hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A name as plain text on one line: nothing invisible, nothing that turns
/// the text around it, and no longer than names on Discord are.
fn plain(name: &str) -> String {
    let hidden = |c: char| matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF0}'..='\u{FFFB}' | '\u{E0000}'..='\u{E0FFF}');
    name.chars().filter(|c| !c.is_control() && !hidden(*c)).take(32).collect::<String>().trim().to_owned()
}

/// What the interface asks for.
#[derive(Clone, Debug)]
pub enum Ask {
    /// The lists.
    Board,
    /// On to the leaderboard, with Discord's answer to who you are.
    Join { me: Id, code: String },
    /// What RustCord and its helpers use right now, for this account's average.
    Measure { me: Id },
    /// Your record goes out ([`Own::records`]).
    Report { me: Id, mb: f32, low: Option<f32> },
    /// Off the leaderboard, everything about you deleted.
    Leave { me: Id },
}

/// The answers.
#[derive(Clone, Debug)]
pub enum Told {
    Board(Result<Board, String>),
    Joined(Id, Result<(), String>),
    Measured(Id, f32),
    /// The site took it. (False: it doesn't know you any more.)
    Reported(Id, Result<bool, String>),
    Left(Id, Result<bool, String>),
}

pub async fn answer(ask: Ask) -> Told {
    match ask {
        Ask::Board => Told::Board(board().await),
        Ask::Measure { me } => Told::Measured(me, tokio::task::spawn_blocking(crate::ui::process_viewer::memory_now).await.unwrap_or(0.0)),
        Ask::Join { me, code } => {
            let known = tell("/join", me, json!({ "code": code, "system": System::HERE.key() })).await;
            Told::Joined(me, known.and_then(|known| known.then_some(()).ok_or_else(|| "rustcord.app didn't accept Discord's answer".into())))
        }
        Ask::Report { me, mb, low } => {
            let mut body = json!({ "mb": mb });
            if let Some(low) = low {
                body["low"] = json!(low);
            }
            Told::Reported(me, tell("", me, body).await)
        }
        Ask::Leave { me } => Told::Left(me, tell("/leave", me, json!({})).await),
    }
}

/// The site, or a copy of it on this PC (debug builds only).
fn site() -> String {
    crate::diagnostics::dev_var("RUSTCORD_DEV_RAM_BOARD").ok().filter(|url| url.starts_with("http://127.0.0.1:")).unwrap_or_else(|| SITE.into())
}

/// Sends `body` with this account's secret: whether the site knew it.
async fn tell(path: &str, me: Id, mut body: Value) -> Result<bool, String> {
    let secret = registry::secret_for(&format!("rustcord-ram-board:{}:", System::HERE.key()), me).ok_or("no folder for RustCord's settings")?;
    body["secret"] = json!(secret);
    let answer = registry::client()?.post(site() + path).json(&body).send().await.map_err(|e| e.to_string())?;
    match answer.status().as_u16() {
        204 => Ok(true),
        404 => Ok(false),
        403 => Err(crate::i18n::tr("your Discord account is less than 30 days old").into()),
        other => Err(format!("rustcord.app answered {other}")),
    }
}

async fn board() -> Result<Board, String> {
    let mut answer = registry::client()?.get(site()).send().await.map_err(|e| e.to_string())?;
    if answer.status().as_u16() != 200 {
        return Err(format!("rustcord.app answered {}", answer.status()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(|e| e.to_string())? {
        if bytes.len() + chunk.len() > MAX_ANSWER {
            return Err("rustcord.app's answer is too long".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Board::parse(&bytes).ok_or_else(|| "rustcord.app sent something unreadable".into())
}

/// The code in Discord's answer to "Join" (`{"location": "…?code=…"}`), if
/// that leads where it should.
pub fn code_in(answer: &Value) -> Option<String> {
    let to = url::Url::parse(answer["location"].as_str()?).ok()?;
    let own = url::Url::parse(CALLBACK).ok()?;
    if (to.scheme(), to.host_str(), to.port(), to.path()) != (own.scheme(), own.host_str(), own.port(), own.path()) {
        return None;
    }
    to.query_pairs().find(|(key, _)| key == "code").map(|(_, code)| code.into_owned()).filter(|code| !code.is_empty() && code.len() <= 200)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(windows: Value) -> Vec<u8> {
        let nobody = json!({ "people": 0, "top": [], "marks": [] });
        json!({ "made": 1, "windows": windows, "macos": nobody, "linux": nobody }).to_string().into_bytes()
    }

    #[test]
    fn the_average_needs_half_an_hour_and_its_lowest_stays_the_record() {
        const START: u64 = 1_000_000;
        let mut saved = Own::new(Id(1));
        // "Free unused memory" and a screenshot: a moment doesn't count for much.
        saved.add(1.0, START);
        for _ in 0..28 {
            saved.add(59.0, START);
        }
        assert!(!saved.due(START) && saved.records().is_none());
        saved.add(59.0, START);
        assert!(saved.due(START) && saved.mb > 57.0, "{saved:?}");
        let record = Record { mb: saved.mb, at: START };
        assert_eq!((saved.record(false), saved.records()), (Some(record), Some((record.mb, None))));
        saved.sent = START;
        assert!(!saved.due(START + EVERY - 1) && saved.due(START + EVERY));
        assert!(saved.due(START - 1000), "the clock was put back");
        // More memory later moves the average, and leaves the record alone.
        for _ in 0..3 * SPAN {
            saved.add(120.0, START + 60);
        }
        assert!((saved.mb - 120.0).abs() < 5.0 && saved.minutes == SPAN, "{saved:?}");
        assert_eq!((saved.record(false), saved.record(true)), (Some(record), Some(record)));
        assert!(!saved.due(START + SOON), "nothing new");
        // A lower one goes out within minutes.
        while saved.mb > 40.0 {
            saved.add(30.0, START + 90);
        }
        assert!(saved.record(false).is_some_and(|record| record.mb < 40.1 && record.at == START + 90));
        assert!(!saved.due(START + SOON - 1) && saved.due(START + SOON));
        // Below 10 MB there is a record of its own, and the other one stays.
        let usual = saved.record(false);
        while saved.mb > 6.0 {
            saved.add(4.0, START + 120);
        }
        let (usual_now, low) = (saved.record(false).unwrap(), saved.record(true).unwrap());
        assert!(usual_now.mb < usual.unwrap().mb && !is_low(usual_now.mb) && low.mb < 6.1, "{saved:?}");
        assert_eq!(saved.records(), Some((usual_now.mb, Some(low.mb))));
        // Nothing that isn't a figure.
        let before = saved.clone();
        for odd in [0.0, -5.0, f32::NAN, f32::INFINITY] {
            saved.add(odd, START + 180);
        }
        assert_eq!(saved, before);
    }

    #[test]
    fn settings_from_before_records_start_with_what_is_on_the_list() {
        let mut saved: Own = serde_json::from_value(json!({ "id": "1", "mb": 80.0, "minutes": 480, "sent": 500, "listed": 52.5 })).unwrap();
        assert_eq!(saved.record(false), Some(Record { mb: 52.5, at: 500 }));
        saved.add(81.0, 900);
        assert_eq!(saved.record(false), Some(Record { mb: 52.5, at: 500 }));
        assert!(!saved.due(500 + SOON));
        let kept: Own = serde_json::from_value(serde_json::to_value(&saved).unwrap()).unwrap();
        assert_eq!(kept, saved);
        // Joined, and nothing sent yet.
        let saved: Own = serde_json::from_value(json!({ "id": "1", "mb": 80.0, "minutes": 12, "sent": 0, "listed": 0.0 })).unwrap();
        assert_eq!(saved.record(true), None);
    }

    #[test]
    fn only_what_looks_exactly_right_is_read() {
        let hash = "0123456789abcdef0123456789abcdef";
        let row = |id: &str, name: &str, picture: Value, mb: f64| json!({ "id": id, "name": name, "picture": picture, "mb": mb });
        let good = row("100000000000000001", "Ferris 🦀", json!(hash), 41.3);
        let rows = json!([
            row("100000000000000002", "Later", json!(format!("a_{hash}")), 48.0),
            good,
            // An address in place of a picture: none is shown, the person is.
            row("100000000000000003", "evil\u{202E}gnp.exe\n\u{0}\u{200B}", json!("../../../../evil.example/x"), 50.0),
            row("100000000000000004", &"x".repeat(500), json!(hash.to_uppercase()), 51.0),
            // No ID, no memory: left out.
            row("https://evil.example/1", "a", json!(null), 10.0),
            row("1", "a", json!(null), 10.0),
            row("+10000000000000001", "a", json!(null), 10.0),
            row("99999999999999999999", "a", json!(null), 10.0),
            row("100000000000000005", "a", json!(null), -1.0),
        ]);
        let list = Board::parse(&answer(json!({ "people": 4, "top": rows, "marks": [[41, 1], [48, 1]] }))).unwrap().of(System::Windows, false).clone();
        assert_eq!(list.top.iter().map(|p| (p.id.0 % 10, p.name.clone())).collect::<Vec<_>>(), [(1, "Ferris 🦀".into()), (2, "Later".into()), (3, "evilgnp.exe".into()), (4, "x".repeat(32))]);
        assert_eq!(list.top[0].picture(64), format!("https://cdn.discordapp.com/avatars/100000000000000001/{hash}.png?size=64"));
        assert_eq!(list.top[1].picture(64), format!("https://cdn.discordapp.com/avatars/100000000000000002/a_{hash}.png?size=64"));
        for person in &list.top[2..] {
            assert!(person.picture(64).starts_with("https://cdn.discordapp.com/embed/avatars/"));
        }
        // Not the site's answer at all.
        for odd in ["", "{}", "[]", "null", "<html>", r#"{"windows":[]}"#, r#"{"windows":{"people":-1,"top":[],"marks":[]}}"#] {
            assert_eq!(Board::parse(odd.as_bytes()), None, "{odd}");
        }
        let many: Vec<Value> = (0..5000).map(|n| row(&(100000000000000000u64 + n).to_string(), "a", json!(null), 50.0)).collect();
        assert_eq!(Board::parse(&answer(json!({ "people": 5000, "top": many, "marks": [] }))).unwrap().of(System::Windows, false).top.len(), TOP);
    }

    #[test]
    fn those_below_10_mb_are_only_under_any_number() {
        let row = |id: u64, mb: f64, at: i64| json!({ "id": (100000000000000000u64 + id).to_string(), "name": "a", "picture": null, "mb": mb, "at": at });
        let low = json!({ "people": 2, "top": [row(3, 4.2, 30), row(4, 9.9, 40)], "marks": [[4, 1], [9, 1]] });
        let board = Board::parse(&answer(json!({ "people": 2, "top": [row(1, 10.0, 10), row(2, 48.0, 20)], "marks": [[10, 1], [48, 1]], "low": low }))).unwrap();
        let ids = |any: bool| board.of(System::Windows, any).top.iter().map(|p| (p.id.0 % 10, p.at)).collect::<Vec<_>>();
        assert_eq!(ids(false), [(1, 10), (2, 20)]);
        assert_eq!(ids(true), [(3, 30), (4, 40), (1, 10), (2, 20)]);
        let any = board.of(System::Windows, true);
        assert_eq!((any.people, any.marks.clone()), (4, vec![(4, 1), (9, 1), (10, 1), (48, 1)]));
        // The site as it was before: the same people under both.
        let before = Board::parse(&answer(json!({ "people": 1, "top": [{ "id": "100000000000000001", "name": "a", "picture": null, "mb": 48.0 }], "marks": [[48, 1]] }))).unwrap();
        assert_eq!((before.of(System::Windows, true), before.of(System::Windows, true).top[0].at), (before.of(System::Windows, false), 0));
        assert!(is_low(9.94) && !is_low(9.96) && !is_low(10.0));
        let mut left = board.clone();
        left.forget(System::Windows, Id(100000000000000003));
        assert_eq!((left.of(System::Windows, true).people, left.of(System::Windows, false).people), (3, 2));
        // With a record on each side of 10 MB, somebody is on both lists, and counts once.
        let low = json!({ "people": 1, "top": [row(2, 4.2, 30)], "marks": [[4, 1]], "also": [[48, 1]] });
        let board = Board::parse(&answer(json!({ "people": 3, "top": [row(1, 10.0, 10), row(2, 48.0, 20), row(5, 48.9, 20)], "marks": [[10, 1], [48, 2]], "low": low }))).unwrap();
        let ids = |any: bool| board.of(System::Windows, any).top.iter().map(|p| (p.id.0 % 10, p.at)).collect::<Vec<_>>();
        assert_eq!((ids(false), ids(true)), (vec![(1, 10), (2, 20), (5, 20)], vec![(2, 30), (1, 10), (5, 20)]));
        let any = board.of(System::Windows, true);
        assert_eq!((any.people, any.marks.clone()), (3, vec![(4, 1), (10, 1), (48, 1)]));
    }

    #[test]
    fn everybody_has_a_place() {
        let top: Vec<Person> = (0..100).map(|n| Person::new(Id(100000000000000000 + n), "a", 40.0, 0)).collect();
        let list = List { people: 340, top, marks: vec![(40, 120), (55, 100), (90, 120)] };
        assert_eq!(list.place(Id(100000000000000004), 40.0), Some(Place::At(5)));
        assert_eq!(list.place(Id(7), 60.0), Some(Place::About(221)));
        assert_eq!(list.place(Id(7), 41.0), Some(Place::About(121)));
        assert_eq!(list.place(Id(7), 55.75), Some(Place::About(196)));
        assert_eq!(list.place(Id(7), 900.0), Some(Place::About(340)));
        // Not on it yet.
        assert_eq!(List { people: 2, top: vec![Person::new(Id(100000000000000001), "a", 40.0, 0)], marks: vec![] }.place(Id(7), 50.0), Some(Place::About(2)));
        assert_eq!(List::default().place(Id(7), 50.0), None);
    }

    /// Somebody with 11.6 MB was told "~ #101 of 789" under a list with 11.5 MB at #4 and 11.9 at #5.
    #[test]
    fn a_record_the_list_doesnt_have_yet_has_its_place_already() {
        let person = |id: u64, mb: f32| Person::new(Id(id), "a", mb, 0);
        let figures = [10.3, 10.5, 10.8, 11.5, 11.9].into_iter().chain((0..95).map(|n| 12.0 + n as f32 / 10.0));
        let list = List { people: 789, top: figures.zip(1..).map(|(mb, id)| person(id, mb)).collect(), marks: vec![(10, 3), (11, 2), (12, 20), (30, 764)] };
        let place = |list: &List, mb: f32| {
            let list = list.with_you(person(500, mb));
            assert!(list.top.len() <= TOP && list.top.iter().filter(|p| p.id == Id(500)).count() <= 1);
            assert!(list.top.windows(2).all(|two| tenths(two[0].mb) <= tenths(two[1].mb)));
            (list.place(Id(500), mb), list.people)
        };
        assert_eq!(place(&list, 11.62), (Some(Place::At(5)), 789));
        assert_eq!(place(&list, 10.0), (Some(Place::At(1)), 789));
        // (As low as somebody who was there first.)
        assert_eq!(place(&list, 11.86), (Some(Place::At(6)), 789));
        // Below the shown ones.
        assert_eq!(place(&list, 30.5), (Some(Place::About(408)), 789));
        // On it with an older record, or with a lower one from another PC.
        let mut listed = list.clone();
        listed.top[99] = person(500, 21.4);
        assert_eq!([21.35, 21.3, 11.62].map(|mb| place(&listed, mb).0), [100, 100, 5].map(|n| Some(Place::At(n))));
        listed.top[1] = person(500, 10.5);
        listed.top[99] = person(99, 21.4);
        assert!(matches!(listed.with_you(person(500, 11.62)), Cow::Borrowed(_)));
        // Everybody is listed, and you're new.
        let few = List { people: 2, top: vec![person(1, 40.0), person(2, 50.0)], marks: vec![] };
        assert_eq!([45.0, 60.0].map(|mb| place(&few, mb)), [(Some(Place::At(2)), 3), (Some(Place::At(3)), 3)]);
        assert_eq!(place(&List::default(), 60.0), (Some(Place::At(1)), 1));
        // More people below 10 MB than are listed: the rest of them are in between.
        let low = List { people: 60, top: (1..=50).map(|id| person(id, 5.0)).collect(), marks: vec![(5, 50), (8, 10)] };
        let any = Board::new([(list, low, vec![]), Default::default(), Default::default()]).of(System::Windows, true).clone();
        assert_eq!(place(&any, 11.62), (Some(Place::About(65)), 849));
    }

    #[test]
    fn discords_answer_is_only_taken_for_the_sites_own_page() {
        let at = |location: &str| code_in(&json!({ "location": location }));
        assert_eq!(at("https://rustcord.app/api/discord/callback?code=AbC123_-&state=x"), Some("AbC123_-".into()));
        for odd in [
            "https://rustcord.app/api/discord/callback",
            "https://rustcord.app/api/discord/callback?code=",
            "https://rustcord.app/api/discord/callback?error=access_denied",
            "https://rustcord.app/other?code=abc",
            "https://rustcord.app.evil.example/api/discord/callback?code=abc",
            "http://rustcord.app/api/discord/callback?code=abc",
            "https://rustcord.app:444/api/discord/callback?code=abc",
            "https://evil.example/api/discord/callback?code=abc",
            "/api/discord/callback?code=abc",
            "",
        ] {
            assert_eq!(at(odd), None, "{odd}");
        }
        assert_eq!(code_in(&json!({})), None);
    }
}
