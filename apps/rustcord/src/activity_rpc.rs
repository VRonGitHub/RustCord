//! What an Activity's page and Discord's client say to each other: an array
//! of an opcode and its payload, sent with `postMessage`. The page greets, is
//! told READY, and then sends commands (`{cmd, args, evt, nonce}`), each
//! answered once. Someone else's code runs in that page, so this decides what
//! it may ask for: a command needs the scopes you gave the app, and one that
//! isn't listed here is refused.

use serde_json::{json, Value};
use std::collections::HashSet;

const HANDSHAKE: u64 = 0;
const FRAME: u64 = 1;
const CLOSE: u64 = 2;
/// Said by the client once the page has loaded.
pub const HELLO: u64 = 3;

/// The longest message taken from a page.
pub const LONGEST: usize = 1 << 20;

/// Why the talk with a page ends (a WebSocket's close codes, as Discord uses).
pub const CLOSE_NORMAL: u64 = 1000;
const UNSUPPORTED: u64 = 1003;

pub mod error {
    pub const UNKNOWN: u32 = 1000;
    pub const INVALID_PAYLOAD: u32 = 4000;
    pub const INVALID_COMMAND: u32 = 4002;
    pub const INVALID_EVENT: u32 = 4004;
    pub const INVALID_CHANNEL: u32 = 4005;
    pub const INVALID_PERMISSIONS: u32 = 4006;
    pub const INVALID_CLIENT: u32 = 4007;
    pub const INVALID_TOKEN: u32 = 4009;
    pub const OAUTH2: u32 = 5000;
}

/// A command's refusal: Discord's error code and words.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal(pub u32, pub String);

impl Refusal {
    pub fn new(code: u32, message: impl Into<String>) -> Self {
        Self(code, message.into())
    }
}

/// The talk is over: the close code and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Closed(pub u64, pub String);

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub cmd: String,
    /// The event a (un)subscription is about.
    pub evt: String,
    pub args: Value,
    pub nonce: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// The page introduced itself: it is waiting for READY.
    Greeting,
    Request(Request),
}

/// What a command or an event needs.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Need {
    Nothing,
    /// The app signed in as you (AUTHENTICATE).
    SignedIn,
    /// Any of these scopes.
    AnyOf(&'static [&'static str]),
    AllOf(&'static [&'static str]),
}

/// The commands RustCord answers, and what each needs.
fn command(cmd: &str) -> Option<Need> {
    use Need::*;
    Some(match cmd {
        "AUTHORIZE" | "AUTHENTICATE" | "SUBSCRIBE" | "UNSUBSCRIBE" => Nothing,
        "CAPTURE_LOG" | "SEND_ANALYTICS_EVENT" | "ENCOURAGE_HW_ACCELERATION" | "GET_PLATFORM_BEHAVIORS" | "SET_ORIENTATION_LOCK_STATE" => Nothing,
        "GET_CONTEXT" | "GET_CURRENT_USER" | "GET_USER" | "OPEN_EXTERNAL_LINK" | "REQUEST_PROXY_TICKET_REFRESH" | "SET_ACTIVITY" => Nothing,
        "GET_ACTIVITY_INSTANCE_CONNECTED_PARTICIPANTS" | "SET_CONFIG" | "OPEN_INVITE_DIALOG" | "GET_ENTITLEMENTS_EMBEDDED" => SignedIn,
        "USER_SETTINGS_GET_LOCALE" => AnyOf(&["identify"]),
        "GET_CHANNEL" => AnyOf(&["rpc", "guilds", "guilds.channels.read"]),
        "GET_CHANNEL_PERMISSIONS" => AnyOf(&["guilds.members.read", "guilds.channels.read"]),
        "GET_RELATIONSHIPS" => AnyOf(&["relationships.read"]),
        _ => return None,
    })
}

/// The events a page can hear about, and what each needs.
fn event_need(evt: &str) -> Option<Need> {
    use Need::*;
    Some(match evt {
        "ACTIVITY_LAYOUT_MODE_UPDATE" => Nothing,
        "ACTIVITY_INSTANCE_PARTICIPANTS_UPDATE" | "THERMAL_STATE_UPDATE" | "ORIENTATION_UPDATE" | "ENTITLEMENT_CREATE" => SignedIn,
        "VOICE_STATE_UPDATE" | "SPEAKING_START" | "SPEAKING_STOP" => AnyOf(&["rpc", "rpc.voice.read"]),
        "CURRENT_USER_UPDATE" => AnyOf(&["identify"]),
        "CURRENT_GUILD_MEMBER_UPDATE" => AllOf(&["identify", "guilds.members.read"]),
        "RELATIONSHIP_UPDATE" => AnyOf(&["relationships.read"]),
        _ => return None,
    })
}

/// An event the page asked to hear about.
#[derive(Debug)]
struct Subscription {
    evt: String,
    args: Value,
    /// What it was last told (None: nothing yet).
    told: Option<Value>,
}

/// The talk with one page.
#[derive(Debug)]
pub struct Socket {
    app: String,
    frame: String,
    greeted: bool,
    scopes: HashSet<String>,
    signed_in: bool,
    /// An authorisation or a sign-in is being answered: one at a time.
    pub asking: bool,
    subscriptions: Vec<Subscription>,
}

impl Socket {
    pub fn new(app: discord::model::Id, frame: String) -> Self {
        Self { app: app.to_string(), frame, greeted: false, scopes: HashSet::new(), signed_in: false, asking: false, subscriptions: Vec::new() }
    }

    pub fn has(&self, scope: &str) -> bool {
        self.scopes.contains(scope)
    }

    fn meets(&self, need: Need) -> bool {
        match need {
            Need::Nothing => true,
            Need::SignedIn => self.signed_in,
            Need::AnyOf(list) => list.iter().any(|s| self.has(s)),
            Need::AllOf(list) => list.iter().all(|s| self.has(s)),
        }
    }

    /// One message of the page's. `Err` ends the talk.
    pub fn read(&mut self, text: &str) -> Result<Message, Closed> {
        let closed = |why: &str| Closed(UNSUPPORTED, why.to_owned());
        if text.len() > LONGEST {
            return Err(closed("Payload too large"));
        }
        let message: Value = serde_json::from_str(text).map_err(|_| closed("Payload not recognized encoding"))?;
        let payload = match &message[1] {
            Value::String(s) => serde_json::from_str(s).map_err(|_| closed("Payload not recognized encoding"))?,
            v => v.clone(),
        };
        match message[0].as_u64() {
            Some(HANDSHAKE) => {
                let encoding = payload["encoding"].as_str();
                if payload["v"].as_u64() != Some(1) || !(payload["encoding"].is_null() || encoding == Some("json")) {
                    return Err(closed("Invalid Version"));
                }
                if payload["frame_id"].as_str() != Some(&self.frame) || payload["client_id"].as_str() != Some(&self.app) {
                    return Err(closed("Unrecognized iframe ID"));
                }
                // (A page that greets again has started over: so do its rights.)
                (self.greeted, self.signed_in, self.asking) = (true, false, false);
                self.scopes.clear();
                self.subscriptions.clear();
                Ok(Message::Greeting)
            }
            Some(FRAME) if self.greeted => {
                let text = |k: &str| payload[k].as_str().unwrap_or_default().to_owned();
                Ok(Message::Request(Request { cmd: text("cmd"), evt: text("evt"), args: payload["args"].clone(), nonce: payload["nonce"].clone() }))
            }
            Some(CLOSE) if self.greeted => Err(Closed(payload["code"].as_u64().unwrap_or(CLOSE_NORMAL), payload["message"].as_str().unwrap_or_default().chars().take(300).collect())),
            Some(FRAME | CLOSE) => Err(closed("Not connected")),
            _ => Err(closed("Invalid opcode")),
        }
    }

    /// Whether the page may ask this.
    pub fn check(&self, r: &Request) -> Result<(), Refusal> {
        let need = command(&r.cmd).ok_or_else(|| Refusal::new(error::INVALID_COMMAND, format!("Unsupported command: {}", r.cmd.chars().take(80).collect::<String>())))?;
        self.meets(need).then_some(()).ok_or_else(|| Refusal::new(error::INVALID_PERMISSIONS, "Not authenticated or invalid scope"))
    }

    /// The app is signed in as you, with these scopes.
    pub fn sign_in(&mut self, scopes: impl Iterator<Item = String>) {
        self.scopes.extend(scopes);
        self.signed_in = true;
    }

    pub fn signed_in(&self) -> bool {
        self.signed_in
    }

    pub fn subscribe(&mut self, evt: &str, args: &Value) -> Result<(), Refusal> {
        let need = event_need(evt).ok_or_else(|| Refusal::new(error::INVALID_EVENT, format!("Invalid event: {}", evt.chars().take(80).collect::<String>())))?;
        if !self.meets(need) {
            return Err(Refusal::new(error::INVALID_PERMISSIONS, "Not authenticated or invalid scope"));
        }
        if !self.subscriptions.iter().any(|s| s.evt == evt && s.args == *args) {
            if self.subscriptions.len() >= 200 {
                return Err(Refusal::new(error::INVALID_PAYLOAD, "Too many subscriptions"));
            }
            self.subscriptions.push(Subscription { evt: evt.to_owned(), args: args.clone(), told: None });
        }
        Ok(())
    }

    pub fn unsubscribe(&mut self, evt: &str, args: &Value) -> Result<(), Refusal> {
        event_need(evt).ok_or_else(|| Refusal::new(error::INVALID_EVENT, format!("Invalid event: {}", evt.chars().take(80).collect::<String>())))?;
        self.subscriptions.retain(|s| s.evt != evt || s.args != *args);
        Ok(())
    }

    /// The messages that tell the page what changed. `now` gives an event's
    /// state for its arguments; a list tells what is new in it, one by one.
    pub fn news(&mut self, now: impl Fn(&str, &Value) -> Option<Value>) -> Vec<Value> {
        let mut out = Vec::new();
        for s in &mut self.subscriptions {
            let Some(state) = now(&s.evt, &s.args) else { continue };
            if s.told.as_ref() == Some(&state) {
                continue;
            }
            match (state.as_array(), s.told.as_ref().and_then(Value::as_array)) {
                // (Who stopped is who was speaking and isn't any more.)
                (Some(list), told) if s.evt == "SPEAKING_STOP" => out.extend(told.into_iter().flatten().filter(|v| !list.contains(v)).map(|v| event(&s.evt, v.clone()))),
                (Some(list), told) => out.extend(list.iter().filter(|v| !told.is_some_and(|t| t.contains(v))).map(|v| event(&s.evt, v.clone()))),
                (None, _) => out.push(event(&s.evt, state.clone())),
            }
            s.told = Some(state);
        }
        out
    }
}

/// The greeting's answer.
pub fn ready() -> Value {
    event("READY", json!({ "v": 1, "config": { "cdn_host": "cdn.discordapp.com", "api_endpoint": "//discord.com/api", "environment": "production" } }))
}

pub fn event(evt: &str, data: Value) -> Value {
    json!([FRAME, { "cmd": "DISPATCH", "data": data, "evt": evt, "nonce": null }])
}

pub fn answer(cmd: &str, nonce: &Value, answer: Result<Value, Refusal>) -> Value {
    match answer {
        Ok(data) => json!([FRAME, { "cmd": cmd, "data": data, "evt": null, "nonce": nonce }]),
        Err(Refusal(code, message)) => json!([FRAME, { "cmd": cmd, "data": { "code": code, "message": message }, "evt": "ERROR", "nonce": nonce }]),
    }
}

pub fn close(c: &Closed) -> Value {
    json!([CLOSE, { "code": c.0, "message": c.1 }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use discord::model::Id;

    fn greeted() -> Socket {
        let mut s = Socket::new(Id(7), "f".into());
        assert_eq!(s.read(r#"[0,{"v":1,"encoding":"json","client_id":"7","frame_id":"f","sdk_version":"1.7.0"}]"#), Ok(Message::Greeting));
        s
    }

    fn request(cmd: &str) -> Request {
        Request { cmd: cmd.into(), evt: String::new(), args: Value::Null, nonce: json!("n") }
    }

    #[test]
    fn only_the_page_that_was_opened_is_talked_to() {
        let hello = |v: Value| Socket::new(Id(7), "f".into()).read(&json!([0, v]).to_string());
        assert!(hello(json!({ "v": 1, "client_id": "8", "frame_id": "f" })).is_err());
        assert!(hello(json!({ "v": 1, "client_id": "7", "frame_id": "g" })).is_err());
        assert!(hello(json!({ "v": 2, "client_id": "7", "frame_id": "f" })).is_err());
        assert!(hello(json!({ "v": 1, "encoding": "etf", "client_id": "7", "frame_id": "f" })).is_err());
        // Nothing is answered before the greeting, nor for an opcode nobody knows.
        let mut s = Socket::new(Id(7), "f".into());
        for text in [r#"[1,{"cmd":"GET_CURRENT_USER"}]"#, "[2,{}]", "[9,{}]", "{}", "hey", "[]"] {
            assert!(s.read(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_command_can_come_as_text() {
        let mut s = greeted();
        let r = Request { cmd: "SUBSCRIBE".into(), evt: "SPEAKING_START".into(), args: json!({ "channel_id": "1" }), nonce: json!("n") };
        let payload = json!({ "cmd": "SUBSCRIBE", "evt": "SPEAKING_START", "args": { "channel_id": "1" }, "nonce": "n" });
        assert_eq!(s.read(&json!([1, payload]).to_string()), Ok(Message::Request(r.clone())));
        assert_eq!(s.read(&json!([1, payload.to_string()]).to_string()), Ok(Message::Request(r)));
        assert!(s.read(&json!([1, "x".repeat(LONGEST)]).to_string()).is_err());
        assert_eq!(s.read(r#"[2,{"code":1000,"message":"bye"}]"#), Err(Closed(1000, "bye".into())));
    }

    #[test]
    fn a_command_needs_what_you_allowed() {
        let mut s = greeted();
        assert!(s.check(&request("GET_CONTEXT")).is_ok());
        for cmd in ["GET_CHANNEL", "GET_CHANNEL_PERMISSIONS", "GET_RELATIONSHIPS", "USER_SETTINGS_GET_LOCALE", "OPEN_INVITE_DIALOG"] {
            assert_eq!(s.check(&request(cmd)).unwrap_err().0, error::INVALID_PERMISSIONS, "{cmd}");
        }
        // What other programs may ask of Discord's client isn't for a page.
        for cmd in ["GET_GUILDS", "SELECT_VOICE_CHANNEL", "SET_VOICE_SETTINGS", "START_PURCHASE", "CAPTURE_SCREEN", ""] {
            assert_eq!(s.check(&request(cmd)).unwrap_err().0, error::INVALID_COMMAND, "{cmd}");
        }
        s.sign_in(["identify", "guilds"].map(String::from).into_iter());
        assert!(s.check(&request("GET_CHANNEL")).is_ok() && s.check(&request("OPEN_INVITE_DIALOG")).is_ok());
        assert!(s.check(&request("GET_RELATIONSHIPS")).is_err());
        assert!(s.subscribe("SPEAKING_START", &Value::Null).is_err());
        assert!(s.subscribe("MESSAGE_CREATE", &Value::Null).is_err());
        // Greeting again gives none of it to whatever is there now.
        s.read(r#"[0,{"v":1,"client_id":"7","frame_id":"f"}]"#).unwrap();
        assert!(!s.signed_in() && s.check(&request("GET_CHANNEL")).is_err());
    }

    #[test]
    fn a_page_hears_what_changed_and_nothing_twice() {
        let mut s = greeted();
        s.sign_in(["rpc.voice.read".to_owned()].into_iter());
        for evt in ["SPEAKING_START", "SPEAKING_STOP", "ACTIVITY_LAYOUT_MODE_UPDATE"] {
            s.subscribe(evt, &json!({})).unwrap();
            s.subscribe(evt, &json!({})).unwrap();
        }
        let who = |list: &'static [&'static str], mode: u8| {
            move |evt: &str, _: &Value| Some(if evt == "ACTIVITY_LAYOUT_MODE_UPDATE" { json!({ "layout_mode": mode }) } else { json!(list) })
        };
        let names = |list: Vec<Value>| list.iter().map(|v| format!("{} {}", v[1]["evt"].as_str().unwrap(), v[1]["data"])).collect::<Vec<_>>();
        assert_eq!(names(s.news(who(&["a"], 0))), [r#"SPEAKING_START "a""#, r#"ACTIVITY_LAYOUT_MODE_UPDATE {"layout_mode":0}"#]);
        assert!(s.news(who(&["a"], 0)).is_empty());
        assert_eq!(names(s.news(who(&["b"], 1))), [r#"SPEAKING_START "b""#, r#"SPEAKING_STOP "a""#, r#"ACTIVITY_LAYOUT_MODE_UPDATE {"layout_mode":1}"#]);
        s.unsubscribe("SPEAKING_STOP", &json!({})).unwrap();
        assert!(s.news(who(&[], 1)).is_empty());
    }
}
