//! What Discord's system messages say, type by type, in Discord's words
//! (web's modules 842787, 779014 and 942075, read 2026-12-24): an icon and a
//! line cut into runs, so that the chat can make the names open profiles and
//! the links do something, in every language's own word order.

use crate::i18n::{pieces, tr, trf, Piece};
use discord::model::{Id, Message, User};
use serde_json::Value;

/// Discord's message types with a line of their own, by its names for them.
mod kind {
    pub const RECIPIENT_ADD: u8 = 1;
    pub const RECIPIENT_REMOVE: u8 = 2;
    pub const CALL: u8 = 3;
    pub const CHANNEL_NAME_CHANGE: u8 = 4;
    pub const CHANNEL_ICON_CHANGE: u8 = 5;
    pub const CHANNEL_PINNED_MESSAGE: u8 = 6;
    pub const USER_JOIN: u8 = 7;
    pub const GUILD_BOOST: u8 = 8;
    pub const GUILD_BOOST_TIER_3: u8 = 11;
    pub const CHANNEL_FOLLOW_ADD: u8 = 12;
    pub const GUILD_STREAM: u8 = 13;
    pub const DISCOVERY_DISQUALIFIED: u8 = 14;
    pub const DISCOVERY_REQUALIFIED: u8 = 15;
    pub const DISCOVERY_FIRST_WARNING: u8 = 16;
    pub const DISCOVERY_LAST_WARNING: u8 = 17;
    pub const THREAD_CREATED: u8 = 18;
    pub const THREAD_STARTER: u8 = 21;
    pub const ROLE_SUBSCRIPTION: u8 = 25;
    pub const STAGE_START: u8 = 27;
    pub const STAGE_END: u8 = 28;
    pub const STAGE_SPEAKER: u8 = 29;
    pub const STAGE_RAISE_HAND: u8 = 30;
    pub const STAGE_TOPIC: u8 = 31;
    pub const APP_SUBSCRIPTION: u8 = 32;
    pub const APP_ADDED: u8 = 33;
    pub const APP_REMOVED: u8 = 34;
    pub const PREMIUM_REFERRAL: u8 = 35;
    pub const INCIDENT_MODE_ON: u8 = 36;
    pub const INCIDENT_MODE_OFF: u8 = 37;
    pub const REPORT_RAID: u8 = 38;
    pub const REPORT_FALSE_ALARM: u8 = 39;
    pub const PURCHASE: u8 = 44;
    pub const POLL_RESULT: u8 = 46;
    pub const NITRO_NOTIFICATION: u8 = 48;
    pub const LINKED_TO_LOBBY: u8 = 49;
    pub const IN_GAME_MESSAGE: u8 = 51;
    pub const APPLICATION_APPROVED: u8 = 52;
    pub const APPLICATION_REJECTED: u8 = 53;
    pub const APPLICATION_WITHDRAWN: u8 = 54;
    pub const REPORT_DELETED: u8 = 58;
    pub const REPORT_TIMEOUT: u8 = 59;
    pub const REPORT_KICK: u8 = 60;
    pub const REPORT_BAN: u8 = 61;
    pub const REPORT_CLOSED: u8 = 62;
    pub const NITRO_PLAN_INVITE: u8 = 64;
    pub const VOICE_SESSION: u8 = 65;
    pub const FRIEND_REQUEST_ACCEPTED: u8 = 67;
    pub const GUILD_SPACE: u8 = 69;
}
pub use kind::{CHANNEL_PINNED_MESSAGE, FRIEND_REQUEST_ACCEPTED, NITRO_PLAN_INVITE, POLL_RESULT, THREAD_CREATED, THREAD_STARTER};

/// The newest type RustCord knows of.
const NEWEST: u8 = kind::GUILD_SPACE;

/// The help articles these messages link to.
const APPS_IN_CHATS: &str = "https://support.discord.com/hc/articles/15104189280151";
const NITRO_PLAN_HELP: &str = "https://support.discord.com/hc/articles/36320645875479";
const GAME_CHATS: &str = "https://support.discord.com/hc/articles/27893392334359";

/// The icon in the message's gutter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    /// The green arrow in, the red one out.
    In,
    Out,
    Call,
    MissedCall,
    Pencil,
    Pin,
    Boost,
    Live,
    StreamEnded,
    Problem,
    Warning,
    Fine,
    Thread,
    Stage,
    StageLive,
    Hand,
    App,
    Shield,
    Ban,
    Kick,
    Timeout,
    Bin,
    Tick,
    Poll,
    Bell,
    Nitro,
    Synced,
    Game,
    Voice,
    Friend,
    Trophy,
    Music,
    Board,
    Unknown,
}

/// Whose name it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Author,
    User(Id),
}

/// What a link in the line does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Go {
    EditGroup,
    JoinCall,
    /// Watch `user`'s stream in `channel`.
    Stream { user: Id, channel: Id },
    Channel(Id),
    ServerSettings,
    Url(&'static str),
}

/// A run of the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Text(String),
    Strong(String),
    Person(String, Who),
    Link(String, Go),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub icon: Icon,
    pub parts: Vec<Part>,
}

impl Line {
    /// The line as plain text: what copying it gives.
    pub fn text(&self) -> String {
        self.parts.iter().map(|p| match p { Part::Text(s) | Part::Strong(s) | Part::Person(s, _) | Part::Link(s, _) => s.as_str() }).collect()
    }
}

/// What kind of channel the message is in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Spot {
    #[default]
    Channel,
    Group,
    Thread,
    Post,
}

/// What the line needs to know besides the message.
pub struct Place<'a> {
    pub me: Option<Id>,
    pub spot: Spot,
    /// The server the message is in.
    pub server: Option<&'a str>,
    /// The author's name there, and anyone else's.
    pub author: &'a str,
    pub name: &'a dyn Fn(&User) -> String,
    /// The same for someone the message only gives the ID of.
    pub person: &'a dyn Fn(Id) -> Option<String>,
    pub channel: &'a dyn Fn(Id) -> Option<String>,
    /// A server's name by its ID (Discovery's notices come from elsewhere).
    pub server_named: &'a dyn Fn(Id) -> Option<String>,
    /// The call it is about is running, and you aren't in it.
    pub joinable: bool,
    /// What the author is playing, for "X is live!".
    pub playing: Option<&'a str>,
    /// The other person of a direct message.
    pub peer: Option<&'a str>,
}

/// Whether a message is one of these instead of someone's own words.
/// (AutoMod's, type 24, are cards of their own.)
pub fn is_system(m: &Message) -> bool {
    match m.kind {
        // A thread's first message, when it could be had, is shown as it was sent.
        THREAD_STARTER => m.referenced_message.is_none(),
        // Types without a line on Discord web, drawn like an ordinary message.
        0 | 19 | 20 | 22..=24 | 26 | 40..=43 | 45 | 47 | 50 | 55..=57 | 63 | 66 | 68 => false,
        1..=NEWEST => true,
        // Newer than RustCord: its text, if it has one.
        _ => m.content.is_empty(),
    }
}

/// The message to draw for `m`: a thread's first message stands for the one
/// it was started from.
pub fn shown(m: &Message) -> &Message {
    match m.referenced_message.as_deref() {
        Some(first) if m.kind == THREAD_STARTER => first,
        _ => m,
    }
}

/// How long a call lasted, the way Discord says it ("a few seconds", "5 minutes").
pub fn lasted(secs: i64) -> String {
    let minutes = (secs as f64 / 60.0).round() as i64;
    let hours = (secs as f64 / 3600.0).round() as i64;
    match secs {
        ..=44 => tr("a few seconds").into(),
        45..=89 => tr("a minute").into(),
        90..=2_699 => trf("{minutes} minutes", &[("minutes", &minutes)]),
        2_700..=5_399 => tr("an hour").into(),
        5_400..=79_199 => trf("{hours} hours", &[("hours", &hours)]),
        79_200..=129_599 => tr("a day").into(),
        _ => trf("{days} days", &[("days", &((secs as f64 / 86_400.0).round() as i64))]),
    }
}

/// How long the message's call or stream was, once it is over.
fn seconds(m: &Message) -> Option<i64> {
    let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok();
    let end = at(m.call.as_ref()?.ended_timestamp.as_deref()?)?;
    Some((end - at(&m.timestamp)?).num_seconds().max(0))
}

/// Discord's welcomes: which one is up to the message's ID.
const WELCOMES: [&str; 13] = [
    "{who} joined the party.",
    "{who} is here.",
    "Welcome, {who}. We hope you brought pizza.",
    "A wild {who} appeared.",
    "{who} just landed.",
    "{who} just slid into the server.",
    "{who} just showed up!",
    "Welcome {who}. Say hi!",
    "{who} hopped into the server.",
    "Everyone welcome {who}!",
    "Glad you're here, {who}.",
    "Good to see you, {who}.",
    "Yay you made it, {who}!",
];

/// The line of a system message; `None` for the others (see [`is_system`])
/// and for those the chat draws by itself: a new thread, a closed poll, an
/// accepted friend request.
pub fn line(m: &Message, p: &Place) -> Option<Line> {
    if !is_system(m) || matches!(m.kind, THREAD_CREATED | POLL_RESULT | FRIEND_REQUEST_ACCEPTED) {
        return None;
    }
    // A template with its values in place: `{who}` is always the author.
    let say = |icon: Icon, template: &str, values: &[(&str, Part)]| {
        let value = |name: &str| match name {
            "who" => Part::Person(p.author.to_string(), Who::Author),
            _ => values.iter().find(|(n, _)| *n == name).map_or_else(|| Part::Text(String::new()), |(_, v)| v.clone()),
        };
        let parts = pieces(template).into_iter().map(|piece| match piece {
            Piece::Text(s) => Part::Text(s.to_string()),
            Piece::Value(name) => value(name),
        });
        Line { icon, parts: parts.collect() }
    };
    let strong = |s: &str| Part::Strong(s.to_string());
    let link = |label: &str, go: Go| Part::Link(tr(label).to_string(), go);
    // Whoever it happened to: the first one mentioned.
    let target = m.mentions.first().map(|u| Part::Person((p.name)(u), Who::User(u.id)));
    let someone = || Part::Text(tr("Someone").to_string());
    let server = |id: Option<Id>| id.and_then(p.server_named).or_else(|| p.server.map(str::to_string)).unwrap_or_else(|| tr("This server").to_string());
    let app = m.application.as_ref().map(|a| a.name.as_str()).filter(|n| !n.is_empty());
    Some(match m.kind {
        kind::RECIPIENT_ADD => {
            let template = if p.spot == Spot::Group { "{who} added {target} to the group." } else { "{who} added {target} to the thread." };
            say(Icon::In, template, &[("target", target.unwrap_or_else(someone))])
        }
        kind::RECIPIENT_REMOVE => {
            let left = m.mentions.first().is_none_or(|u| u.id == m.author.id);
            match (p.spot, left) {
                (Spot::Group, true) => say(Icon::Out, "{who} left the group.", &[]),
                (Spot::Group, false) => say(Icon::Out, "{who} removed {target} from the group.", &[("target", target.unwrap_or_else(someone))]),
                _ => say(Icon::Out, "{who} removed {target} from the thread.", &[("target", target.unwrap_or_else(someone))]),
            }
        }
        kind::CALL => {
            let missed = Some(m.author.id) != p.me && m.call.as_ref().is_some_and(|c| p.me.is_some_and(|me| !c.participants.contains(&me)));
            match seconds(m) {
                Some(s) if missed => say(Icon::MissedCall, "You missed a call from {who} that lasted {duration}.", &[("duration", Part::Text(lasted(s)))]),
                Some(s) => say(Icon::Call, "{who} started a call that lasted {duration}.", &[("duration", Part::Text(lasted(s)))]),
                None => {
                    let mut line = say(Icon::Call, "{who} started a call.", &[]);
                    if p.joinable {
                        line.parts.extend([Part::Text(" ".into()), link("Join the call", Go::JoinCall)]);
                    }
                    line
                }
            }
        }
        kind::CHANNEL_NAME_CHANGE => {
            let values = [("name", strong(&m.content)), ("edit", link("Edit Group", Go::EditGroup))];
            let template = match p.spot {
                Spot::Group if m.content.is_empty() => "{who} removed the custom group name. {edit}",
                Spot::Group => "{who} changed the group name: {name}. {edit}",
                Spot::Post => "{who} changed the post title: {name}",
                Spot::Thread => "{who} changed the thread name: {name}",
                Spot::Channel => "{who} changed the channel name: {name}",
            };
            say(Icon::Pencil, template, &values)
        }
        kind::CHANNEL_ICON_CHANGE => say(Icon::Pencil, "{who} changed the group icon. {edit}", &[("edit", link("Edit Group", Go::EditGroup))]),
        CHANNEL_PINNED_MESSAGE => say(Icon::Pin, "{who} pinned a message to this channel.", &[]),
        kind::USER_JOIN if m.author.bot => match &m.actor {
            Some(by) => say(Icon::In, "{user} has added {who} to the server.", &[("user", Part::Person((p.name)(by), Who::User(by.id)))]),
            None => say(Icon::In, "{who} was added to the server.", &[]),
        },
        kind::USER_JOIN => say(Icon::In, WELCOMES[(m.id.timestamp_ms() % WELCOMES.len() as u64) as usize], &[]),
        kind::GUILD_BOOST..=kind::GUILD_BOOST_TIER_3 => {
            // (The text is how many boosts at once.)
            let times = m.content.trim().parse::<u32>().ok().filter(|n| *n > 1);
            let level = p.server.filter(|_| m.kind != kind::GUILD_BOOST);
            let level_name = format!("{}!", trf("Level {n}", &[("n", &(m.kind - kind::GUILD_BOOST))]));
            let values = [("times", strong(&times.unwrap_or(1).to_string())), ("server", Part::Text(level.unwrap_or_default().to_string())), ("level", strong(&level_name))];
            let template = match (times.is_some(), level.is_some()) {
                (false, false) => "{who} just boosted the server!",
                (true, false) => "{who} just boosted the server {times} times!",
                (false, true) => "{who} just boosted the server! {server} has achieved {level}",
                (true, true) => "{who} just boosted the server {times} times! {server} has achieved {level}",
            };
            say(Icon::Boost, template, &values)
        }
        kind::CHANNEL_FOLLOW_ADD => say(Icon::In, "{who} has added {name} to this channel. Its most important updates will show up here.", &[("name", strong(&m.content))]),
        kind::GUILD_STREAM => {
            let channel = m.message_reference.as_ref().and_then(|r| r.channel_id);
            match (seconds(m), channel) {
                (Some(s), c) => {
                    let place = c.and_then(p.channel).unwrap_or_default();
                    say(Icon::StreamEnded, "{who} was live for {duration} in {channel}", &[("duration", Part::Text(lasted(s))), ("channel", Part::Text(place))])
                }
                (None, Some(c)) => {
                    let values = [("activity", Part::Text(p.playing.unwrap_or(tr("unknown")).to_string())), ("join", link("Join Stream", Go::Stream { user: m.author.id, channel: c }))];
                    say(Icon::Live, "{who} is live! Now streaming {activity}. {join}", &values)
                }
                (None, None) => say(Icon::Live, "{who} is live!", &[]),
            }
        }
        kind::DISCOVERY_DISQUALIFIED | kind::DISCOVERY_FIRST_WARNING | kind::DISCOVERY_LAST_WARNING => {
            let values = [("server", strong(&server(m.message_reference.as_ref().and_then(|r| r.guild_id)))), ("settings", link("Server Settings", Go::ServerSettings))];
            match m.kind {
                kind::DISCOVERY_DISQUALIFIED => say(Icon::Problem, "{server} has been removed from Server Discovery because it no longer passes all the requirements. Check {settings} for more details.", &values),
                kind::DISCOVERY_FIRST_WARNING => say(Icon::Warning, "{server} has failed Discovery activity requirements for 1 week. If it fails for 4 weeks in a row, it will be automatically removed from Discovery.", &values),
                _ => say(Icon::Warning, "{server} has failed Discovery activity requirements for 3 weeks in a row. If it fails for 1 more week, it will be removed from Discovery.", &values),
            }
        }
        kind::DISCOVERY_REQUALIFIED => say(Icon::Fine, "This server is eligible for Server Discovery again and has been automatically relisted!", &[]),
        // (Only when the message it stands for couldn't be had.)
        THREAD_STARTER => say(Icon::Thread, "Sorry, we couldn't load the first message in this thread", &[]),
        kind::ROLE_SUBSCRIPTION => {
            let data = m.role_subscription_data.as_deref().cloned().unwrap_or_default();
            let months = data.total_months_subscribed;
            let values = [
                ("tier", strong(&data.tier_name)),
                ("server", strong(p.server.unwrap_or(tr("This server")))),
                ("months", Part::Text(if months == 1 { tr("1 month").to_string() } else { trf("{n} months", &[("n", &months)]) })),
            ];
            let template = match (months > 0, data.is_renewal) {
                (true, true) => "{who} renewed {tier} and has been a subscriber of {server} for {months}!",
                (true, false) => "{who} joined {tier} and has been a subscriber of {server} for {months}!",
                (false, true) => "{who} renewed {tier} in their {server} membership!",
                (false, false) => "{who} joined {tier} as a subscriber of {server}!",
            };
            say(Icon::In, template, &values)
        }
        kind::STAGE_START => say(Icon::StageLive, "{who} started {topic}", &[("topic", strong(&m.content))]),
        kind::STAGE_END => say(Icon::Stage, "{who} ended {topic}", &[("topic", strong(&m.content))]),
        kind::STAGE_SPEAKER => say(Icon::Stage, "{who} is now a speaker.", &[]),
        kind::STAGE_RAISE_HAND => say(Icon::Hand, "{who} requested to speak.", &[]),
        kind::STAGE_TOPIC => say(Icon::Stage, "{who} changed the Stage topic: {topic}", &[("topic", strong(&m.content))]),
        kind::APP_SUBSCRIPTION => match app {
            Some(app) => say(Icon::App, "{who} upgraded {app} to premium for this server!", &[("app", strong(app))]),
            None => say(Icon::App, "{who} upgraded a deleted application to premium for this server!", &[]),
        },
        kind::APP_ADDED | kind::APP_REMOVED => {
            let values = [("app", strong(app.unwrap_or_default())), ("help", link("help center", Go::Url(APPS_IN_CHATS)))];
            match (m.kind == kind::APP_ADDED, app.is_some()) {
                (true, true) => say(Icon::In, "{who} added the {app} app. See our {help} for more info.", &values),
                (true, false) => say(Icon::In, "{who} added a deleted application. See our {help} for more info.", &values),
                (false, true) => say(Icon::Out, "{who} removed the {app} app. See our {help} for more info.", &values),
                (false, false) => say(Icon::Out, "{who} removed a deleted application. See our {help} for more info.", &values),
            }
        }
        // (The content is only the trial offer's ID.)
        kind::PREMIUM_REFERRAL => say(Icon::Nitro, "{who} shared a Nitro trial with you!", &[]),
        kind::INCIDENT_MODE_ON => {
            let until = crate::dates::cached_iso(&m.content, crate::dates::Shown::Format(crate::dates::Format::DateTime));
            say(Icon::Shield, "{who} enabled security actions until {time}.", &[("time", Part::Text(until.to_string()))])
        }
        kind::INCIDENT_MODE_OFF => say(Icon::Shield, "{who} disabled security actions.", &[]),
        kind::REPORT_RAID => say(Icon::Shield, "{who} reported a raid in {server}.", &[("server", Part::Text(server(None)))]),
        kind::REPORT_FALSE_ALARM => say(Icon::Shield, "{who} resolved an Activity Alert.", &[]),
        kind::PURCHASE => {
            let product = m.purchase_notification.as_ref().and_then(|n| n.guild_product_purchase.as_ref()).map(|g| g.product_name.as_str()).filter(|n| !n.is_empty());
            say(Icon::In, "{who} has purchased {product}!", &[("product", strong(product.unwrap_or(tr("unknown"))))])
        }
        kind::NITRO_NOTIFICATION => Line { icon: Icon::Bell, parts: vec![strong(&m.content), Part::Text(format!(" {}", tr("Powered by Nitro")))] },
        kind::LINKED_TO_LOBBY => {
            let values = [("app", strong(app.unwrap_or(tr("unknown")))), ("learn", link("Learn More", Go::Url(GAME_CHATS)))];
            say(Icon::Synced, "{who} has linked this channel to {app}. Messages are now syncing. {learn}", &values)
        }
        kind::IN_GAME_MESSAGE => {
            let values = [("app", strong(app.unwrap_or(tr("unknown")))), ("learn", link("Learn More", Go::Url(GAME_CHATS)))];
            say(Icon::Game, "{who} messaged you from {app}. In-game chat may not include rich messaging features such as images, polls, or apps. {learn}", &values)
        }
        kind::APPLICATION_APPROVED => say(Icon::In, "This application was approved! Welcome!", &[]),
        kind::APPLICATION_REJECTED => say(Icon::Out, "This application was rejected.", &[]),
        kind::APPLICATION_WITHDRAWN => say(Icon::Out, "This application has been withdrawn.", &[]),
        kind::REPORT_DELETED => say(Icon::Bin, "{who} deleted the message", &[]),
        kind::REPORT_TIMEOUT => say(Icon::Timeout, "{who} timed out {target}", &[("target", target.unwrap_or_else(someone))]),
        kind::REPORT_KICK => say(Icon::Kick, "{who} kicked {target}", &[("target", target.unwrap_or_else(someone))]),
        kind::REPORT_BAN => say(Icon::Ban, "{who} banned {target}", &[("target", target.unwrap_or_else(someone))]),
        kind::REPORT_CLOSED => say(Icon::Tick, "{who} resolved this flag", &[]),
        kind::NITRO_PLAN_INVITE if Some(m.author.id) == p.me => say(Icon::Nitro, "You invited {receiverName} to your Nitro Squad.", &[("receiverName", p.peer.map_or_else(someone, strong))]),
        kind::NITRO_PLAN_INVITE => say(Icon::Nitro, "{who} sent you a Nitro Squad plan invite. {learn}", &[("learn", link("Learn more", Go::Url(NITRO_PLAN_HELP)))]),
        kind::VOICE_SESSION => voice_session(m, p, &say),
        kind::GUILD_SPACE => m.guild_space_data.as_deref().and_then(|d| guild_space(d, p, &say)).unwrap_or_else(|| unknown(m, &say)),
        _ => unknown(m, &say),
    })
}

type Say<'a> = dyn Fn(Icon, &str, &[(&str, Part)]) -> Line + 'a;

fn unknown(m: &Message, say: &Say) -> Line {
    if m.content.is_empty() {
        note_unknown_kind(m.kind);
        say(Icon::Unknown, "{who} did something RustCord can't display yet.", &[])
    } else {
        Line { icon: Icon::Unknown, parts: vec![Part::Text(m.content.clone())] }
    }
}

/// "X, Y, and 3 others were hanging out for an hour."
fn voice_session(m: &Message, p: &Place, say: &Say) -> Line {
    let Some(secs) = seconds(m) else {
        let place = tr("a voice hangout").to_string();
        let hangout = match m.message_reference.as_ref().and_then(|r| r.channel_id) {
            Some(c) => Part::Link(place, Go::Channel(c)),
            None => Part::Text(place),
        };
        return say(Icon::Voice, "{who} started {hangout}.", &[("hangout", hangout)]);
    };
    let others: Vec<Part> = m
        .call
        .iter()
        .flat_map(|c| &c.participants)
        .filter(|id| **id != m.author.id)
        .filter_map(|id| (p.person)(*id).map(|name| Part::Person(name, Who::User(*id))))
        .collect();
    let mut values = vec![("duration", Part::Text(lasted(secs)))];
    let template = match others.as_slice() {
        [] => "{who} was hanging out for {duration}.",
        [_] => "{who} and {second} were hanging out for {duration}.",
        [_, _] => "{who}, {second}, and {third} were hanging out for {duration}.",
        more => {
            values.push(("others", Part::Text(trf("{n} others", &[("n", &(more.len() - 1))]))));
            "{who}, {second}, and {others} were hanging out for {duration}."
        }
    };
    values.extend(["second", "third"].into_iter().zip(others));
    say(Icon::Voice, template, &values)
}

/// A server space's news: its weekly game leaderboard, its music and its
/// whiteboard.
fn guild_space(d: &Value, p: &Place, say: &Say) -> Option<Line> {
    let id = |v: &Value| v.as_str().and_then(|s| s.parse().ok()).map(Id);
    let person = |v: &Value| match id(v).and_then(|id| (p.person)(id).map(|name| (name, id))) {
        Some((name, id)) => Part::Person(name, Who::User(id)),
        None => Part::Text(tr("Someone").to_string()),
    };
    if d["whiteboard_busy"].is_object() {
        return Some(say(Icon::Board, "The whiteboard is active.", &[]));
    }
    let music = &d["music"];
    if let Some(event) = music["event"].as_u64() {
        let title = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(|s| Part::Strong(s.to_string()));
        return Some(match (event, title(&music["track_title"]), title(&music["artist_name"])) {
            (1, Some(track), _) => say(Icon::Music, "{track} is the new top song!", &[("track", track)]),
            (1, None, _) => say(Icon::Music, "There’s a new top song in Popular Music.", &[]),
            (2, _, Some(artist)) => say(Icon::Music, "{artist} is the new top artist!", &[("artist", artist)]),
            (2, _, None) => say(Icon::Music, "There’s a new top artist in Popular Music.", &[]),
            (3, ..) => say(Icon::Music, "{user} is the new top listener!", &[("user", person(&music["user_id"]))]),
            _ => return None,
        });
    }
    let board = &d["leaderboard"];
    let (event, stat, value) = (board["event"].as_u64()?, board["stat"].as_u64()?, board["value"].as_u64()?);
    let minutes = board["secondary_value"].as_u64().filter(|v| *v > 0).unwrap_or(value) / 60_000;
    let time = if minutes < 60 { trf("{minutes}m", &[("minutes", &minutes)]) } else { trf("{hours}h {minutes}m", &[("hours", &(minutes / 60)), ("minutes", &(minutes % 60))]) };
    let count = match (stat, value) {
        (2, 1) => tr("1 game day").to_string(),
        (2, n) => trf("{n} game days", &[("n", &n)]),
        (_, 1) => tr("1 unique game").to_string(),
        (_, n) => trf("{n} unique games", &[("n", &n)]),
    };
    let values = [("user", person(&board["user_id"])), ("previous", person(&board["secondary_user_id"])), ("time", Part::Text(time)), ("count", Part::Text(count))];
    let template = match (event, stat) {
        (1, 1) => "{user} won this week’s competition with {time} of game time.",
        (1, 2 | 3) => "{user} won this week’s competition with {count} and {time} of game time.",
        (2, 1) => "A new leaderboard begins! Who will be this week’s winner with the most game time? So far {user} is in the lead.",
        (2, 2) => "A new leaderboard begins! Who will be this week’s winner with the most game days? So far {user} is in the lead.",
        (2, 3) => "A new leaderboard begins! Who will be this week’s winner with the most unique games played? So far {user} is in the lead.",
        (3, 1) => "{user} took 1st Place from {previous} on the leaderboard with {time} of game time.",
        (3, 2 | 3) => "{user} took 1st Place from {previous} on the leaderboard with {count} and {time} of game time.",
        _ => return None,
    };
    Some(say(Icon::Trophy, template, &values))
}

/// Notes in the log, once each, which of Discord's message types RustCord
/// can't draw yet (the number says what to add).
fn note_unknown_kind(kind: u8) {
    static SEEN: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&kind) {
        seen.push(kind);
        log::info!("chat: messages of type {kind} can't be shown yet");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A message of `kind` by Ana (1), about Ben (2), with `more` in it.
    fn message(kind: u8, content: &str, more: Value) -> Message {
        let user = |id: u64, name: &str| json!({ "id": id.to_string(), "username": name.to_lowercase(), "global_name": name });
        let mut v = json!({
            "id": "1000", "channel_id": "5", "type": kind, "content": content, "timestamp": "2026-12-24T10:00:00+00:00",
            "author": user(1, "Ana"), "mentions": [user(2, "Ben")],
        });
        for (k, x) in more.as_object().unwrap() {
            v[k] = x.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    fn said(m: &Message, spot: Spot) -> Line {
        line(
            m,
            &Place {
                me: Some(Id(9)),
                spot,
                server: Some("Crab Club"),
                author: "Ana",
                name: &|u| u.display_name().to_string(),
                person: &|id| [(2, "Ben"), (3, "Cleo"), (4, "Dov"), (5, "Eli")].iter().find(|(n, _)| Id(*n) == id).map(|(_, n)| n.to_string()),
                channel: &|id| (id == Id(7)).then(|| "Lounge".to_string()),
                server_named: &|id| (id == Id(70)).then(|| "Other Server".to_string()),
                joinable: true,
                playing: Some("Tetris"),
                peer: Some("Ben"),
            },
        )
        .unwrap_or_else(|| panic!("type {} has a line", m.kind))
    }

    #[test]
    fn every_type_has_its_line() {
        let none = json!({});
        let app = json!({ "application": { "id": "6", "name": "Dice Bot" } });
        let app_gone = json!({});
        let ended = |minutes: u32| json!({ "call": { "participants": ["1", "2"], "ended_timestamp": format!("2026-12-24T10:{minutes:02}:00+00:00") }, "message_reference": { "channel_id": "7" } });
        let live = json!({ "message_reference": { "channel_id": "7", "guild_id": "70" } });
        let about = json!({ "message_reference": { "channel_id": "7", "guild_id": "70" } });
        let sub = |months: u32, again: bool| json!({ "role_subscription_data": { "tier_name": "Gold", "total_months_subscribed": months, "is_renewal": again } });
        let all: Vec<(u8, Spot, &str, Value, Icon, &str)> = vec![
            (1, Spot::Group, "", none.clone(), Icon::In, "Ana added Ben to the group."),
            (1, Spot::Thread, "", none.clone(), Icon::In, "Ana added Ben to the thread."),
            (2, Spot::Group, "", none.clone(), Icon::Out, "Ana removed Ben from the group."),
            (2, Spot::Group, "", json!({ "mentions": [] }), Icon::Out, "Ana left the group."),
            (2, Spot::Post, "", none.clone(), Icon::Out, "Ana removed Ben from the thread."),
            (3, Spot::Group, "", none.clone(), Icon::Call, "Ana started a call. Join the call"),
            (3, Spot::Group, "", ended(5), Icon::MissedCall, "You missed a call from Ana that lasted 5 minutes."),
            (4, Spot::Group, "Crabs", none.clone(), Icon::Pencil, "Ana changed the group name: Crabs. Edit Group"),
            (4, Spot::Group, "", none.clone(), Icon::Pencil, "Ana removed the custom group name. Edit Group"),
            (4, Spot::Post, "Crabs", none.clone(), Icon::Pencil, "Ana changed the post title: Crabs"),
            (4, Spot::Thread, "Crabs", none.clone(), Icon::Pencil, "Ana changed the thread name: Crabs"),
            (4, Spot::Channel, "Crabs", none.clone(), Icon::Pencil, "Ana changed the channel name: Crabs"),
            (5, Spot::Group, "", none.clone(), Icon::Pencil, "Ana changed the group icon. Edit Group"),
            (6, Spot::Channel, "", none.clone(), Icon::Pin, "Ana pinned a message to this channel."),
            (8, Spot::Channel, "", none.clone(), Icon::Boost, "Ana just boosted the server!"),
            (8, Spot::Channel, "3", none.clone(), Icon::Boost, "Ana just boosted the server 3 times!"),
            (9, Spot::Channel, "1", none.clone(), Icon::Boost, "Ana just boosted the server! Crab Club has achieved Level 1!"),
            (11, Spot::Channel, "2", none.clone(), Icon::Boost, "Ana just boosted the server 2 times! Crab Club has achieved Level 3!"),
            (12, Spot::Channel, "News", none.clone(), Icon::In, "Ana has added News to this channel. Its most important updates will show up here."),
            (13, Spot::Channel, "", live.clone(), Icon::Live, "Ana is live! Now streaming Tetris. Join Stream"),
            (13, Spot::Channel, "", ended(2), Icon::StreamEnded, "Ana was live for 2 minutes in Lounge"),
            (14, Spot::Channel, "", about.clone(), Icon::Problem, "Other Server has been removed from Server Discovery because it no longer passes all the requirements. Check Server Settings for more details."),
            (15, Spot::Channel, "", none.clone(), Icon::Fine, "This server is eligible for Server Discovery again and has been automatically relisted!"),
            (16, Spot::Channel, "", none.clone(), Icon::Warning, "Crab Club has failed Discovery activity requirements for 1 week. If it fails for 4 weeks in a row, it will be automatically removed from Discovery."),
            (17, Spot::Channel, "", none.clone(), Icon::Warning, "Crab Club has failed Discovery activity requirements for 3 weeks in a row. If it fails for 1 more week, it will be removed from Discovery."),
            (21, Spot::Thread, "", none.clone(), Icon::Thread, "Sorry, we couldn't load the first message in this thread"),
            (25, Spot::Channel, "", sub(0, false), Icon::In, "Ana joined Gold as a subscriber of Crab Club!"),
            (25, Spot::Channel, "", sub(0, true), Icon::In, "Ana renewed Gold in their Crab Club membership!"),
            (25, Spot::Channel, "", sub(1, false), Icon::In, "Ana joined Gold and has been a subscriber of Crab Club for 1 month!"),
            (25, Spot::Channel, "", sub(5, true), Icon::In, "Ana renewed Gold and has been a subscriber of Crab Club for 5 months!"),
            (27, Spot::Channel, "Crab talk", none.clone(), Icon::StageLive, "Ana started Crab talk"),
            (28, Spot::Channel, "Crab talk", none.clone(), Icon::Stage, "Ana ended Crab talk"),
            (29, Spot::Channel, "", none.clone(), Icon::Stage, "Ana is now a speaker."),
            (30, Spot::Channel, "", none.clone(), Icon::Hand, "Ana requested to speak."),
            (31, Spot::Channel, "Shells", none.clone(), Icon::Stage, "Ana changed the Stage topic: Shells"),
            (32, Spot::Channel, "", app.clone(), Icon::App, "Ana upgraded Dice Bot to premium for this server!"),
            (32, Spot::Channel, "", app_gone.clone(), Icon::App, "Ana upgraded a deleted application to premium for this server!"),
            (33, Spot::Group, "", app.clone(), Icon::In, "Ana added the Dice Bot app. See our help center for more info."),
            (34, Spot::Group, "", app_gone, Icon::Out, "Ana removed a deleted application. See our help center for more info."),
            (37, Spot::Channel, "", none.clone(), Icon::Shield, "Ana disabled security actions."),
            (38, Spot::Channel, "", none.clone(), Icon::Shield, "Ana reported a raid in Crab Club."),
            (39, Spot::Channel, "", none.clone(), Icon::Shield, "Ana resolved an Activity Alert."),
            (44, Spot::Channel, "", json!({ "purchase_notification": { "type": 0, "guild_product_purchase": { "listing_id": "1", "product_name": "Shell Pack" } } }), Icon::In, "Ana has purchased Shell Pack!"),
            (48, Spot::Channel, "Your perks are here", none.clone(), Icon::Bell, "Your perks are here Powered by Nitro"),
            (49, Spot::Channel, "", app.clone(), Icon::Synced, "Ana has linked this channel to Dice Bot. Messages are now syncing. Learn More"),
            (51, Spot::Channel, "", app, Icon::Game, "Ana messaged you from Dice Bot. In-game chat may not include rich messaging features such as images, polls, or apps. Learn More"),
            (52, Spot::Channel, "", none.clone(), Icon::In, "This application was approved! Welcome!"),
            (53, Spot::Channel, "", none.clone(), Icon::Out, "This application was rejected."),
            (54, Spot::Channel, "", none.clone(), Icon::Out, "This application has been withdrawn."),
            (58, Spot::Channel, "", none.clone(), Icon::Bin, "Ana deleted the message"),
            (59, Spot::Channel, "", none.clone(), Icon::Timeout, "Ana timed out Ben"),
            (60, Spot::Channel, "", none.clone(), Icon::Kick, "Ana kicked Ben"),
            (61, Spot::Channel, "", none.clone(), Icon::Ban, "Ana banned Ben"),
            (62, Spot::Channel, "", none.clone(), Icon::Tick, "Ana resolved this flag"),
            (65, Spot::Channel, "", about, Icon::Voice, "Ana started a voice hangout."),
            (65, Spot::Channel, "", ended(5), Icon::Voice, "Ana and Ben were hanging out for 5 minutes."),
        ];
        for (kind, spot, content, more, icon, text) in all {
            let m = message(kind, content, more);
            let line = said(&m, spot);
            assert_eq!((line.icon, line.text().as_str()), (icon, text), "type {kind}");
            assert!(is_system(&m), "type {kind}");
        }
    }

    #[test]
    fn names_and_links_can_be_clicked() {
        let line = said(&message(4, "Crabs", json!({})), Spot::Group);
        assert_eq!(
            line.parts,
            [
                Part::Person("Ana".into(), Who::Author),
                Part::Text(" changed the group name: ".into()),
                Part::Strong("Crabs".into()),
                Part::Text(". ".into()),
                Part::Link("Edit Group".into(), Go::EditGroup),
            ]
        );
        let line = said(&message(1, "", json!({})), Spot::Group);
        assert_eq!(line.parts[2], Part::Person("Ben".into(), Who::User(Id(2))));
        let line = said(&message(13, "", json!({ "message_reference": { "channel_id": "7" } })), Spot::Channel);
        assert_eq!(line.parts.last(), Some(&Part::Link("Join Stream".into(), Go::Stream { user: Id(1), channel: Id(7) })));
    }

    #[test]
    fn a_call_you_took_part_in_was_not_missed() {
        let call = |people: Value, end: Value| message(3, "", json!({ "call": { "participants": people, "ended_timestamp": end } }));
        assert_eq!(said(&call(json!(["1", "9"]), json!("2026-12-24T11:00:00+00:00")), Spot::Group).text(), "Ana started a call that lasted an hour.");
        assert_eq!(said(&call(json!(["1"]), Value::Null), Spot::Group).icon, Icon::Call, "still running");
    }

    #[test]
    fn joining_has_discords_thirteen_welcomes() {
        let mut seen = std::collections::HashSet::new();
        for i in 0..13u64 {
            let mut m = message(7, "", json!({}));
            m.id = Id::from_timestamp_ms(1_800_000_000_000 + i);
            let line = said(&m, Spot::Channel);
            assert_eq!(line, said(&m, Spot::Channel), "the same one every time");
            assert!(line.parts.contains(&Part::Person("Ana".into(), Who::Author)));
            seen.insert(line.text());
        }
        assert_eq!(seen.len(), 13);
        let bot = json!({ "author": { "id": "1", "username": "ana", "bot": true } });
        assert_eq!(said(&message(7, "", bot.clone()), Spot::Channel).text(), "Ana was added to the server.");
        let mut by = bot;
        by["actor"] = json!({ "id": "2", "username": "ben", "global_name": "Ben" });
        assert_eq!(said(&message(7, "", by), Spot::Channel).text(), "Ben has added Ana to the server.");
    }

    #[test]
    fn a_hangout_counts_the_others() {
        let with = |people: &[&str]| message(65, "", json!({ "call": { "participants": people, "ended_timestamp": "2026-12-24T12:00:00+00:00" } }));
        for (people, text) in [
            (vec!["1"], "Ana was hanging out for 2 hours."),
            (vec!["1", "2", "3"], "Ana, Ben, and Cleo were hanging out for 2 hours."),
            (vec!["2", "1", "3", "4", "5"], "Ana, Ben, and 3 others were hanging out for 2 hours."),
        ] {
            assert_eq!(said(&with(&people), Spot::Channel).text(), text);
        }
    }

    #[test]
    fn a_shared_nitro_trial_does_not_show_its_offer_id() {
        assert_eq!(said(&message(35, "1234567890123", json!({})), Spot::Channel).text(), "Ana shared a Nitro trial with you!");
    }

    #[test]
    fn a_server_space_tells_its_news() {
        let news = |d: Value| said(&message(69, "", json!({ "guild_space_data": d })), Spot::Channel).text();
        assert_eq!(news(json!({ "leaderboard": { "event": 3, "stat": 2, "user_id": "2", "secondary_user_id": "3", "value": 4, "secondary_value": 7_500_000 } })), "Ben took 1st Place from Cleo on the leaderboard with 4 game days and 2h 5m of game time.");
        assert_eq!(news(json!({ "leaderboard": { "event": 1, "stat": 1, "user_id": "2", "value": 1_800_000 } })), "Ben won this week’s competition with 30m of game time.");
        assert_eq!(news(json!({ "music": { "event": 1, "track_title": "Crab Rave" } })), "Crab Rave is the new top song!");
        assert_eq!(news(json!({ "music": { "event": 3, "user_id": "404" } })), "Someone is the new top listener!");
        assert_eq!(news(json!({})), "Ana did something RustCord can't display yet.");
    }

    #[test]
    fn a_threads_first_message_is_the_one_it_came_from() {
        let first = json!({ "referenced_message": { "id": "3", "channel_id": "4", "content": "hello", "author": { "id": "2", "username": "ben" } } });
        let m = message(21, "", first);
        assert!(!is_system(&m));
        assert_eq!(shown(&m).content, "hello");
        let reply = message(19, "a reply", json!({ "referenced_message": { "id": "3", "channel_id": "4", "content": "hello" } }));
        assert_eq!(shown(&reply).content, "a reply", "only a thread's first message is replaced");
    }

    #[test]
    fn ordinary_and_unknown_messages() {
        for kind in [0, 19, 20, 23, 24, 26, 41, 42, 45, 47, 55, 56, 57, 63, 68] {
            assert!(!is_system(&message(kind, "", json!({}))), "type {kind}");
        }
        assert!(!is_system(&message(200, "a new kind with a text", json!({}))));
        assert_eq!(said(&message(200, "", json!({})), Spot::Channel).text(), "Ana did something RustCord can't display yet.");
        // Those the chat draws by itself.
        for kind in [18, 46, 67] {
            assert!(is_system(&message(kind, "x", json!({}))), "type {kind}");
        }
    }
}
