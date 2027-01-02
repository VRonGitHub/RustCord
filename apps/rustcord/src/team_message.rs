//! Short messages from the RustCord team (news of an outage, say), shown to everyone in a bar
//! at the top, or as a question in a window (`ui::team_message`). Settings → About turns them
//! off.
//!
//! A message comes in rustcord.app's `latest.json`, the small file RustCord reads every five
//! minutes for new versions (see `updater.rs`), so nothing more is asked for and nothing is
//! sent. This code is public, and that is fine:
//! - **Only the team can write one.** It counts only with a signature made with the secret half
//!   of [`KEY`], which is on the maintainer's PC and nowhere else. Taking over the website or
//!   the GitHub account isn't enough. (Neither is the key alone: putting a message on the
//!   website takes the GitHub account.)
//! - **Its text can only be read.** It is one short line of letters, digits and ordinary
//!   punctuation, checked again here whoever signed it, and drawn as it is. Links and web
//!   addresses, emoji, invisible characters and line breaks are refused, and nothing in it is
//!   ever opened, looked up or run.
//! - **It can have one button, "Join Server".** That one comes with the code of a Discord
//!   invite, signed for this very message, and does what a click on the invite in a chat does:
//!   it goes to the server if you are in it, and asks whether you want to join if you aren't.
//! - **It can leave out the people who are in that server**, and whoever has closed an invitation
//!   to it before, be it one to everyone. Then it can also be a question whether you want to join it, in a window with
//!   Yes and No, where Yes is the button. The server's ID is signed with it, so nothing needs to
//!   be looked up to know who is in there. Such a message is in `latest.json` under "invitation",
//!   not "message": versions before 0.4.68 only read "message", and they would show it to everyone.
//! - **It ends.** Each one says until when, a week at most, and an older one never replaces a
//!   newer one. A message without text takes the one before it back.

use discord::model::Id;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

pub mod send;

/// The public half of RustCord's message key (`rustcord-sign keygen message` in apps/setup).
/// It isn't the update key: whoever had the secret half could sign messages, never an update.
/// The website checks with the same one before it publishes (website/lib/team-message.js).
const KEY: [u8; 32] = [
    0x0b, 0xc7, 0xc9, 0xf6, 0x4a, 0x5a, 0x60, 0x88, 0x7c, 0xfe, 0x7c, 0x71, 0x46, 0x7a, 0x90, 0x62,
    0x19, 0xb9, 0xe9, 0x23, 0x25, 0xe6, 0x07, 0x8a, 0xa2, 0x92, 0x6c, 0xac, 0x5a, 0xe9, 0xb2, 0xb9,
];

/// The longest message, in characters.
pub const MAX_CHARS: usize = 280;
/// The shortest and the longest a message stays up, in seconds. (RustCords look for one every
/// five minutes: a shorter one would be over before many had it.)
pub const SHORTEST: u64 = 10 * 60;
pub const LONGEST: u64 = 7 * 24 * 3600;
/// How far ahead of this PC's clock a message may be dated: clocks differ. (Not at all would
/// hide messages where the clock is slow; without a limit, one dated far ahead would keep
/// every later one out.)
const AHEAD: u64 = 24 * 3600;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TeamMessage {
    /// When it was sent and when it ends, in seconds since 1970. The newest one counts.
    pub sent: u64,
    pub until: u64,
    /// Empty: the message before it was taken back.
    pub text: String,
    /// The invite its "Join Server" button opens (a key of `crate::invites`), if it has one, and
    /// the server that one leads to.
    pub invite: Option<String>,
    pub server: Option<Id>,
    /// It isn't for the people in that server, nor for those who have said no to it.
    pub outside: bool,
    /// It asks them whether they want to join it, in a window.
    pub question: bool,
    pub color: BarColor,
}

/// The bar's colour, one of a few. (Versions before 0.4.68 know none, and show it in orange.)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BarColor {
    Blurple,
    Blue,
    Green,
    Yellow,
    #[default]
    Orange,
    Red,
    Pink,
    Purple,
    Gray,
}

impl BarColor {
    pub const ALL: [Self; 9] = [Self::Blurple, Self::Blue, Self::Green, Self::Yellow, Self::Orange, Self::Red, Self::Pink, Self::Purple, Self::Gray];

    /// What the file and the page call it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Blurple => "Blurple",
            Self::Blue => "Blue",
            Self::Green => "Green",
            Self::Yellow => "Yellow",
            Self::Orange => "Orange",
            Self::Red => "Red",
            Self::Pink => "Pink",
            Self::Purple => "Purple",
            Self::Gray => "Gray",
        }
    }

    /// The one called `name`; orange for one this version doesn't know.
    pub fn named(name: &str) -> Self {
        Self::ALL.into_iter().find(|color| color.name() == name).unwrap_or_default()
    }
}

/// Why a text can't be a message.
#[derive(Debug, PartialEq)]
pub enum Refused {
    Empty,
    TooLong,
    /// The word that looks like a web address.
    Address(String),
    Character(char),
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Whether `text` may be shown: the same rules where it's written and where it's read.
pub fn check(text: &str) -> Result<(), Refused> {
    if text.trim().is_empty() {
        return Err(Refused::Empty);
    }
    if text.chars().count() > MAX_CHARS {
        return Err(Refused::TooLong);
    }
    if let Some(c) = text.chars().find(|c| !plain(*c)) {
        return Err(Refused::Character(c));
    }
    match text.split(' ').find(|word| address(word)) {
        Some(word) => Err(Refused::Address(word.to_string())),
        None => Ok(()),
    }
}

/// Letters and digits of any language, the space, and ordinary punctuation. Everything else is
/// refused: control and invisible characters, ones that turn the reading direction around,
/// stacked accents, emoji and symbols.
fn plain(c: char) -> bool {
    // (Four Hangul fillers count as letters, and are blank.)
    let blank = matches!(c, '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}');
    c == ' ' || c.is_ascii_graphic() || (c.is_alphanumeric() && !blank) || "‘’“”–—…•·¡¿«»€£°×、。「」！？，：；（）".contains(c)
}

/// Whether `word` looks like a web address: "https://…", or a dot between a letter or digit and
/// two or more letters ("rustcord.app", but not "0.4.61" or "e.g.").
fn address(word: &str) -> bool {
    let c: Vec<char> = word.chars().collect();
    word.contains("://") || c.windows(4).any(|w| w[0].is_alphanumeric() && w[1] == '.' && w[2].is_alphabetic() && w[3].is_alphanumeric())
}

/// Whether `key` is an invite as RustCord writes one: its code, and the event or the channel it
/// names.
fn is_invite(key: &str) -> bool {
    key.len() <= 140 && crate::invites::invite_of_link(&format!("https://discord.gg/{key}")).as_deref() == Some(key)
}

/// A server's ID, as the website and the signature write it.
fn server(id: &str) -> Option<Id> {
    id.parse().ok().map(Id).filter(|server| id.len() >= 15 && server.to_string() == id)
}

/// What the signature covers. The text comes last and can't have a line break, so no two
/// messages sign as the same text. website/lib/team-message.js builds it too.
fn signed_text(sent: u64, until: u64, text: &str) -> String {
    format!("RustCord team message 1\n{sent}\n{until}\n{text}")
}

/// What the button's own signature covers: its invite and the message it belongs to. (Apart from
/// the text's, for the versions from before the button to go on reading the text.)
fn signed_invite(sent: u64, until: u64, invite: &str, text: &str) -> String {
    format!("RustCord team message invite 1\n{sent}\n{until}\n{invite}\n{text}")
}

/// What the signature covers of what versions from 0.4.68 on read besides: the bar's colour, and
/// the server its button leads to ("" without one).
fn signed_bar(sent: u64, until: u64, color: &str, server: &str, text: &str) -> String {
    format!("RustCord team message bar 1\n{sent}\n{until}\n{color}\n{server}\n{text}")
}

/// What the signature of a message covers that isn't for the people in `server`. (One for all
/// of it, so that it can't be passed on as a message for everyone.)
fn signed_invitation(sent: u64, until: u64, server: Id, invite: &str, question: bool, color: &str, text: &str) -> String {
    format!("RustCord team invitation 1\n{sent}\n{until}\n{server}\n{invite}\n{question}\n{color}\n{text}")
}

/// The message in `file` (`latest.json`) that is genuine and can be shown at `now`, if there is
/// one: the newest, should it hold one for everyone and an invitation.
fn read(file: &Value, key: &[u8; 32], now: u64) -> Option<TeamMessage> {
    let in_time = |m: &TeamMessage| m.sent <= now.saturating_add(AHEAD) && now < m.until && m.sent < m.until && m.until - m.sent <= LONGEST;
    let found = [for_everyone(&file["message"], key), for_outsiders(&file["invitation"], key)];
    found.into_iter().flatten().filter(in_time).max_by_key(|m| m.sent)
}

/// Whether `signature` is one of `key`'s for `text`.
fn genuine(key: &[u8; 32], text: String, signature: &Value) -> bool {
    signature.as_str().is_some_and(|s| crate::updater::verify(key, text.as_bytes(), s))
}

/// Whether `entry` has nothing in it but `parts`. (One with more isn't shown: what this version
/// doesn't know may say who it isn't for.)
fn only(entry: &Value, parts: &[&str]) -> bool {
    entry.as_object().is_some_and(|entry| entry.keys().all(|part| parts.contains(&part.as_str())))
}

/// `latest.json`'s "message", if it's genuine.
fn for_everyone(entry: &Value, key: &[u8; 32]) -> Option<TeamMessage> {
    if !only(entry, &["sent", "until", "text", "signature", "invite", "bar"]) {
        return None;
    }
    let (sent, until) = (entry["sent"].as_u64()?, entry["until"].as_u64()?);
    let text = entry["text"].as_str().filter(|text| text.is_empty() || check(text).is_ok())?;
    if !genuine(key, signed_text(sent, until, text), &entry["signature"]) {
        return None;
    }
    let invite = match &entry["invite"] {
        Value::Null => None,
        invite if only(invite, &["code", "signature"]) => {
            Some(invite["code"].as_str().filter(|code| is_invite(code) && genuine(key, signed_invite(sent, until, code, text), &invite["signature"]))?)
        }
        _ => return None,
    };
    let (color, server) = match &entry["bar"] {
        Value::Null => Default::default(),
        bar if only(bar, &["color", "server", "signature"]) => {
            let (color, id) = (bar["color"].as_str()?, bar["server"].as_str()?);
            if !genuine(key, signed_bar(sent, until, color, id, text), &bar["signature"]) {
                return None;
            }
            (BarColor::named(color), if id.is_empty() { None } else { Some(server(id)?) })
        }
        _ => return None,
    };
    Some(TeamMessage { sent, until, text: text.to_string(), invite: invite.map(str::to_string), server, outside: false, question: false, color })
}

/// `latest.json`'s "invitation", if it's genuine.
fn for_outsiders(entry: &Value, key: &[u8; 32]) -> Option<TeamMessage> {
    if !only(entry, &["sent", "until", "text", "server", "invite", "question", "color", "signature"]) {
        return None;
    }
    let (sent, until) = (entry["sent"].as_u64()?, entry["until"].as_u64()?);
    let text = entry["text"].as_str().filter(|text| check(text).is_ok())?;
    let server = entry["server"].as_str().and_then(server)?;
    let invite = entry["invite"].as_str().filter(|code| is_invite(code))?;
    let (question, color) = (entry["question"].as_bool()?, entry["color"].as_str()?);
    let signed = signed_invitation(sent, until, server, invite, question, color, text);
    genuine(key, signed, &entry["signature"]).then(|| TeamMessage {
        sent,
        until,
        text: text.to_string(),
        invite: Some(invite.to_string()),
        server: Some(server),
        outside: true,
        question,
        color: BarColor::named(color),
    })
}

/// The newest message, between the thread that reads `latest.json` and the window.
#[derive(Clone)]
pub struct Mailbox {
    newest: Arc<Mutex<Option<Arc<TeamMessage>>>>,
    /// When the newest message ever read was sent, kept over restarts (`team_message_seen`), so
    /// nobody can bring back one that was replaced or taken back.
    seen: Arc<AtomicU64>,
    /// "Show RustCord team messages".
    wanted: Arc<AtomicBool>,
}

impl Mailbox {
    pub fn new(wanted: bool, seen: u64) -> Self {
        Self { newest: Default::default(), seen: Arc::new(seen.into()), wanted: Arc::new(wanted.into()) }
    }

    pub fn wanted(&self) -> bool {
        self.wanted.load(Relaxed)
    }

    pub fn set_wanted(&self, on: bool) {
        self.wanted.store(on, Relaxed);
    }

    /// The newest message (one that takes the last one back, too).
    pub fn newest(&self) -> Option<Arc<TeamMessage>> {
        self.newest.lock().ok()?.clone()
    }

    /// Take in what `latest.json` says. True when the window has something to change: a newer
    /// message, or one that has ended.
    pub fn receive(&self, file: &Value) -> bool {
        self.receive_at(file, &KEY, now())
    }

    fn receive_at(&self, file: &Value, key: &[u8; 32], now: u64) -> bool {
        let Ok(mut newest) = self.newest.lock() else { return false };
        match read(file, key, now) {
            Some(m) if m.sent >= self.seen.load(Relaxed) && newest.as_ref().is_none_or(|n| m.sent > n.sent) => {
                self.seen.store(m.sent, Relaxed);
                *newest = Some(Arc::new(m));
                true
            }
            _ => newest.take_if(|m| now >= m.until).is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;

    const NOW: u64 = 1_800_000_000;

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }

    fn public() -> [u8; 32] {
        key().verifying_key().to_bytes()
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn signed(sent: u64, until: u64, text: &str) -> Value {
        let signature = hex(&key().sign(signed_text(sent, until, text).as_bytes()).to_bytes());
        json!({ "sent": sent, "until": until, "text": text, "signature": signature })
    }

    /// [`signed`] with a button.
    fn with_button(sent: u64, until: u64, text: &str, invite: &str) -> Value {
        let mut entry = signed(sent, until, text);
        let signature = hex(&key().sign(signed_invite(sent, until, invite, text).as_bytes()).to_bytes());
        entry["invite"] = json!({ "code": invite, "signature": signature });
        entry
    }

    /// `entry` for a bar in `color` whose button leads to `server` ("" without one).
    fn in_color(mut entry: Value, color: &str, server: &str) -> Value {
        let signed = signed_bar(entry["sent"].as_u64().unwrap(), entry["until"].as_u64().unwrap(), color, server, entry["text"].as_str().unwrap());
        entry["bar"] = json!({ "color": color, "server": server, "signature": hex(&key().sign(signed.as_bytes()).to_bytes()) });
        entry
    }

    /// One that isn't for the people in the server `outside`, as a question or in a blue bar.
    fn invitation(sent: u64, until: u64, text: &str, invite: &str, outside: u64, question: bool) -> Value {
        let signature = hex(&key().sign(signed_invitation(sent, until, Id(outside), invite, question, "Blue", text).as_bytes()).to_bytes());
        json!({ "sent": sent, "until": until, "text": text, "server": outside.to_string(), "invite": invite, "question": question, "color": "Blue", "signature": signature })
    }

    /// What RustCord makes of a file with `entry` as its message for everyone.
    fn message(entry: &Value) -> Option<TeamMessage> {
        read(&json!({ "stable": "0.4.60", "message": entry }), &public(), NOW)
    }

    fn opens(entry: &Value) -> bool {
        message(entry).is_some()
    }

    #[test]
    fn a_signed_message_is_read() {
        let entry = signed(NOW - 60, NOW + 3600, "Voice is down for some people. It's Discord, not you.");
        assert_eq!(message(&entry).unwrap().text, "Voice is down for some people. It's Discord, not you.");
    }

    #[test]
    fn anything_changed_or_signed_by_another_key_is_nothing() {
        let good = signed(NOW - 60, NOW + 3600, "Hello");
        assert!(opens(&good));
        for (field, value) in [
            ("text", json!("Hullo")),
            ("text", json!("Hello ")),
            ("text", json!("")),
            ("text", json!(["Hello"])),
            ("sent", json!(NOW - 59)),
            ("sent", json!((NOW - 60) as f64)),
            ("sent", json!((NOW - 60).to_string())),
            ("sent", json!(-1)),
            ("until", json!(NOW + 7200)),
            ("signature", json!("")),
            ("signature", json!("00".repeat(64))),
            ("signature", json!("é".repeat(64))),
            ("signature", Value::Null),
        ] {
            let mut bad = good.clone();
            bad[field] = value.clone();
            assert!(!opens(&bad), "{field} = {value}");
        }
        for nothing in [Value::Null, json!({}), json!([]), json!("Hello"), json!(1)] {
            assert!(!opens(&nothing));
        }
        // RustCord's own key didn't sign it.
        assert!(read(&json!({ "message": good }), &KEY, NOW).is_none());
        // Nor does a signature for an update count, whichever key made it.
        let update = hex(&key().sign(b"RustCordSetup 0.4.61 ab01").to_bytes());
        assert!(!opens(&json!({ "sent": NOW - 60, "until": NOW + 3600, "text": "Hello", "signature": update })));
    }

    #[test]
    fn a_button_is_signed_for_its_message() {
        let good = with_button(NOW - 60, NOW + 3600, "Come and say hello!", "rust-lounge");
        assert_eq!(message(&good).unwrap().invite.as_deref(), Some("rust-lounge"));
        assert_eq!(message(&signed(NOW - 60, NOW + 3600, "Hello")).unwrap().invite, None);
        // (One to an event in its server.)
        assert!(opens(&with_button(NOW - 60, NOW + 3600, "Tonight at eight", "rust-lounge?event=123456789012345678")));
        let another = with_button(NOW - 61, NOW + 3600, "Come and say hello!", "rust-lounge");
        for (field, value) in [
            ("code", json!("another")),
            ("code", json!(["rust-lounge"])),
            ("code", Value::Null),
            ("signature", another["invite"]["signature"].clone()),
            ("signature", good["signature"].clone()),
            ("signature", Value::Null),
        ] {
            let mut bad = good.clone();
            bad["invite"][field] = value.clone();
            assert!(!opens(&bad), "{field} = {value}");
        }
        for nothing in [json!({}), json!("rust-lounge"), json!(true), json!([])] {
            let mut bad = good.clone();
            bad["invite"] = nothing.clone();
            assert!(!opens(&bad), "{nothing}");
        }
        // The button's signature is none for a text.
        let mut bad = good.clone();
        bad["signature"] = good["invite"]["signature"].clone();
        assert!(!opens(&bad));
    }

    /// What is only for people outside a server is never taken for a message to everyone, by
    /// this version or an older one: those asked people who were in the server already.
    #[test]
    fn an_invitation_says_whom_it_leaves_out() {
        const SERVER: u64 = 123456789012345678;
        let read_as = |entry: &Value| read(&json!({ "stable": "0.4.68", "invitation": entry }), &public(), NOW);
        let question = invitation(NOW - 60, NOW + 3600, "Do you want to join?", "rust-lounge", SERVER, true);
        let m = read_as(&question).unwrap();
        assert_eq!((m.server, m.outside, m.question, m.invite.as_deref(), m.text.as_str()), (Some(Id(SERVER)), true, true, Some("rust-lounge"), "Do you want to join?"));
        let bar = read_as(&invitation(NOW - 60, NOW + 3600, "Come and say hello!", "rust-lounge", SERVER, false)).unwrap();
        assert_eq!((bar.server, bar.outside, bar.question, bar.color), (Some(Id(SERVER)), true, false, BarColor::Blue));
        // All of it is signed.
        for (field, value) in [
            ("sent", json!(NOW - 59)),
            ("until", json!(NOW + 7200)),
            ("text", json!("Do you want to leave?")),
            ("text", json!("")),
            ("server", json!("123456789012345679")),
            ("server", json!("0123456789012345678")),
            ("server", json!("+123456789012345678")),
            ("server", json!(SERVER)),
            ("server", Value::Null),
            ("invite", json!("another")),
            ("invite", Value::Null),
            ("question", json!(false)),
            ("question", json!("true")),
            ("question", Value::Null),
            ("color", json!("Red")),
            ("color", Value::Null),
            ("signature", json!("00".repeat(64))),
            ("signature", Value::Null),
        ] {
            let mut bad = question.clone();
            bad[field] = value.clone();
            assert!(read_as(&bad).is_none(), "{field} = {value}");
        }
        // It's none for everyone, nor is one of those an invitation.
        assert!(!opens(&question));
        let plain = json!({ "sent": question["sent"], "until": question["until"], "text": question["text"], "signature": question["signature"] });
        assert!(!opens(&plain));
        assert!(read_as(&with_button(NOW - 60, NOW + 3600, "Hello", "rust-lounge")).is_none());
        // The same goes for its text, its invite, its server (at least 15 digits) and its time.
        assert!(read_as(&invitation(NOW - 60, NOW + 3600, "See rustcord.app", "rust-lounge", SERVER, true)).is_none());
        assert!(read_as(&invitation(NOW - 60, NOW + 3600, "Do you want to join?", "a/b", SERVER, true)).is_none());
        assert!(read_as(&invitation(NOW - 60, NOW + 3600, "Do you want to join?", "rust-lounge", 5, true)).is_none());
        assert!(read_as(&invitation(NOW - 60, NOW, "Do you want to join?", "rust-lounge", SERVER, true)).is_none());
    }

    #[test]
    fn the_bar_has_a_color_of_a_few() {
        let color = |entry: &Value| message(entry).map(|m| m.color);
        let hello = || signed(NOW - 60, NOW + 3600, "Hello");
        for one in BarColor::ALL {
            assert_eq!(color(&in_color(hello(), one.name(), "")), Some(one));
        }
        // (As every version before there was a choice shows it, and one that a later one added.)
        assert_eq!(color(&hello()), Some(BarColor::Orange));
        assert_eq!(color(&in_color(hello(), "Turquoise", "")), Some(BarColor::Orange));
        let mut red = in_color(hello(), "Blue", "");
        red["bar"]["color"] = json!("Red");
        assert_eq!(color(&red), None);
    }

    /// One to everyone says where its button leads, so that closing it is a no to that server.
    #[test]
    fn a_message_to_everyone_names_its_server() {
        let good = in_color(with_button(NOW - 60, NOW + 3600, "Hello", "rust-lounge"), "Blue", "123456789012345678");
        let m = message(&good).unwrap();
        assert_eq!((m.server, m.outside, m.color, m.invite.as_deref()), (Some(Id(123456789012345678)), false, BarColor::Blue, Some("rust-lounge")));
        for (field, value) in [
            ("server", json!("123456789012345679")),
            ("server", json!("")),
            ("server", json!(123456789012345678u64)),
            ("server", Value::Null),
            ("signature", good["signature"].clone()),
            ("signature", Value::Null),
        ] {
            let mut bad = good.clone();
            bad["bar"][field] = value.clone();
            assert!(!opens(&bad), "{field} = {value}");
        }
        assert!(!opens(&in_color(signed(NOW - 60, NOW + 3600, "Hello"), "Blue", "5")));
    }

    /// What this version doesn't know may say who it isn't for.
    #[test]
    fn a_message_with_something_unknown_in_it_is_not_shown() {
        let mut good = with_button(NOW - 60, NOW + 3600, "Hello", "rust-lounge");
        assert!(opens(&good));
        good["invite"]["until"] = json!(1);
        assert!(!opens(&good));
        // (A question as 0.4.68 Beta 1 sent it.)
        let mut question = with_button(NOW - 60, NOW + 3600, "Do you want to join?", "rust-lounge");
        question["question"] = json!({ "server": "123456789012345678", "signature": "00" });
        assert!(!opens(&question));
        let mut invitation = invitation(NOW - 60, NOW + 3600, "Do you want to join?", "rust-lounge", 123456789012345678, true);
        invitation["but"] = json!("not on Mondays");
        assert!(read(&json!({ "invitation": invitation }), &public(), NOW).is_none());
    }

    #[test]
    fn even_a_signed_button_only_opens_an_invite() {
        for code in [
            "",
            "two words",
            "a/b",
            "../users/@me",
            "a\nb",
            "https://discord.gg/rust-lounge",
            "https://example.com",
            "rust-lounge?event=1&then=2",
            "rust-lounge#top",
            "rust-lounge.",
            "k\u{e4}fer",
            &"a".repeat(141),
        ] {
            assert!(!opens(&with_button(NOW - 60, NOW + 3600, "Hello", code)), "{code:?}");
        }
    }

    #[test]
    fn a_message_has_its_time() {
        assert!(!opens(&signed(NOW - 7200, NOW - 1, "Over")));
        assert!(!opens(&signed(NOW - 7200, NOW, "Over")));
        assert!(opens(&signed(NOW - 60, NOW - 60 + LONGEST, "A week")));
        assert!(!opens(&signed(NOW - 60, NOW - 59 + LONGEST, "Longer")));
        assert!(!opens(&signed(NOW + 100, NOW + 50, "Ends before it starts")));
        assert!(!opens(&signed(NOW + 50, NOW + 50, "Takes no time")));
        assert!(!opens(&signed(0, u64::MAX, "For ever")));
        // A slow clock still gets it; one from the far future would block every later one.
        assert!(opens(&signed(NOW + AHEAD, NOW + AHEAD + 60, "Slow clock")));
        assert!(!opens(&signed(NOW + AHEAD + 1, NOW + AHEAD + 60, "Tomorrow")));
        assert!(!opens(&signed(u64::MAX - 1, u64::MAX, "The end of time")));
    }

    #[test]
    fn even_a_signed_message_is_only_ever_plain_text() {
        for text in [
            "See https://example.com",
            "Get it at rustcord.app now",
            "Join discord.gg/abcdef",
            "file://C:/Windows",
            "mail someone@example.com",
            "www.example.com",
            "Two\nlines",
            "A tab\there",
            "A\u{7}bell",
            "\u{1b}[31mred",
            "Turned \u{202e}around",
            "\u{2066}isolated",
            "no\u{200b}thing between",
            "\u{feff}mark",
            "blank \u{3164} letter",
            "e\u{301}\u{301}\u{301}\u{301}",
            "Crab 🦀",
            "own \u{e000} glyph",
            "nul \0 byte",
            "   ",
        ] {
            assert!(check(text).is_err(), "{text:?}");
            assert!(!opens(&signed(NOW - 60, NOW + 3600, text)), "{text:?}");
        }
        assert!(!opens(&signed(NOW - 60, NOW + 3600, &"a".repeat(MAX_CHARS + 1))));
        assert!(opens(&signed(NOW - 60, NOW + 3600, &"語".repeat(MAX_CHARS))));
    }

    #[test]
    fn ordinary_sentences_pass() {
        for text in [
            "RustCord 0.4.61 is out: update when you can.",
            "Voice is back (it took about 3.5 hours). Thanks for waiting!",
            "Some servers, e.g. large ones, load slowly; we're on it...",
            "Discord's down – “not RustCord” – since 9 a.m. #outage @everyone 50% & <b>counting</b>",
            "Der Fehler ist behoben. Schöne Grüße!",
            "修正しました。ありがとう！",
        ] {
            assert_eq!(check(text), Ok(()), "{text}");
        }
        assert_eq!(check("Look at LMS.exe please"), Err(Refused::Address("LMS.exe".into())));
        assert_eq!(check("Crab 🦀"), Err(Refused::Character('🦀')));
    }

    #[test]
    fn the_newest_message_counts() {
        let mailbox = Mailbox::new(true, 0);
        let file = |entry: Value| json!({ "stable": "0.4.60", "message": entry });
        let text = || mailbox.newest().map(|m| m.text.clone());
        let first = file(signed(NOW - 60, NOW + 3600, "First"));
        assert!(mailbox.receive_at(&first, &public(), NOW));
        assert!(!mailbox.receive_at(&first, &public(), NOW), "nothing new");
        // Missing from the file, it stays: only a signed one takes it back.
        assert!(!mailbox.receive_at(&json!({ "stable": "0.4.60" }), &public(), NOW));
        assert_eq!(text().as_deref(), Some("First"));
        let back = file(signed(NOW - 30, NOW + 3600, ""));
        assert!(mailbox.receive_at(&back, &public(), NOW));
        assert_eq!(text().as_deref(), Some(""));
        // The one taken back doesn't return, nor after a restart.
        assert!(!mailbox.receive_at(&first, &public(), NOW));
        let restarted = Mailbox::new(true, NOW - 30);
        assert!(!restarted.receive_at(&first, &public(), NOW));
        assert!(restarted.receive_at(&back, &public(), NOW));
        // Over: the bar goes at the next look.
        assert!(mailbox.receive_at(&json!({}), &public(), NOW + 3600));
        assert_eq!(mailbox.newest(), None);
    }

    #[test]
    fn of_a_message_and_an_invitation_the_newer_one_counts() {
        let asked = |sent| invitation(sent, NOW + 3600, "Do you want to join?", "rust-lounge", 123456789012345678, true);
        let newest = |message: Value, invitation: Value| read(&json!({ "message": message, "invitation": invitation }), &public(), NOW).unwrap().question;
        assert!(newest(signed(NOW - 60, NOW + 3600, "Hello"), asked(NOW - 30)));
        assert!(!newest(signed(NOW - 20, NOW + 3600, "Hello"), asked(NOW - 30)));
        // A question is taken back like any other message.
        let mailbox = Mailbox::new(true, 0);
        assert!(mailbox.receive_at(&json!({ "invitation": asked(NOW - 30) }), &public(), NOW));
        assert!(mailbox.receive_at(&json!({ "message": signed(NOW - 10, NOW + 3600, "") }), &public(), NOW));
        assert_eq!(mailbox.newest().map(|m| (m.question, m.text.clone())), Some((false, String::new())));
        assert!(!mailbox.receive_at(&json!({ "invitation": asked(NOW - 30) }), &public(), NOW));
    }

    /// The website signs off with the same key and over the same text.
    #[test]
    fn the_website_checks_the_same_way() {
        let site = include_str!("../../../website/lib/team-message.js");
        assert!(site.contains(&format!("\"{}\"", hex(&KEY))), "website/lib/team-message.js has another key");
        assert!(site.contains("`RustCord team message 1\\n${sent}\\n${until}\\n${text}`"));
        assert!(site.contains("`RustCord team message invite 1\\n${sent}\\n${until}\\n${invite.code}\\n${text}`"));
        assert!(site.contains("`RustCord team message bar 1\\n${sent}\\n${until}\\n${bar.color}\\n${bar.server}\\n${text}`"));
        assert!(site.contains("`RustCord team invitation 1\\n${sent}\\n${until}\\n${server}\\n${invite}\\n${question}\\n${color}\\n${text}`"));
        // The same examples as its test (website/lib/team-message.test.mjs).
        let example = with_button(1_800_000_000, 1_800_003_600, "Voice is back. Thanks for waiting, für alle!", "rust-lounge?event=123456789012345678");
        let green = in_color(example.clone(), "Green", "123456789012345678");
        let question = invitation(1_800_000_000, 1_800_003_600, "Do you want to join?", "rust-lounge", 123456789012345678, true);
        let test = include_str!("../../../website/lib/team-message.test.mjs");
        assert!(test.contains(green["bar"]["signature"].as_str().unwrap()), "{green}");
        assert!(test.contains(example["signature"].as_str().unwrap()), "{example}");
        assert!(test.contains(example["invite"]["signature"].as_str().unwrap()), "{example}");
        assert!(test.contains(question["signature"].as_str().unwrap()), "{question}");
        assert!(test.contains(&hex(&public())));
    }
}
