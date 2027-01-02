//! Changing a server: its settings, channels, roles, emojis, stickers,
//! sounds, events, webhooks and invites, as many changes as wanted in one go.
//! All of them are worked out and asked about first, then made one by one.

use super::servers::{permission_bits, PERMISSIONS};
use crate::app::RustCord;
use crate::backend::Command;
use crate::i18n::{tr, trf};
use crate::mcp::arrow::Place;
use crate::mcp::pace::Pace;
use crate::mcp::schema::{may, need, Args, Does, Field, Kind, Tool};
use crate::mcp::server::{Answer, Call, Reply};
use crate::mcp::{files, find as named, text, Ask};
use crate::store::{RoleRank, ScheduledEvent};
use crate::ui::server_settings::{audit_action, channel_slug, permission_name, roles_moved, sound_upload, sticker_upload};
use discord::model::{channel_kind, permissions, Channel, Id, Role};
use reqwest::Method;
use serde_json::{json, Map, Value};

/// A kind of change.
struct Do {
    name: &'static str,
    /// What the audit log will call it (and so the question does).
    entry: u64,
    /// The fields it can't do without, and those it may have.
    needs: &'static [&'static str],
    takes: &'static [&'static str],
}

const fn does(name: &'static str, entry: u64, needs: &'static [&'static str], takes: &'static [&'static str]) -> Do {
    Do { name, entry, needs, takes }
}

const DOES: [Do; 21] = [
    does("set_server", 1, &[], &["name", "description", "file", "verification", "notifications", "media_filter", "afk_channel", "afk_minutes", "welcome_channel"]),
    does("create_channel", 10, &["name"], &["kind", "category", "private", "topic", "slowmode", "age_restricted", "user_limit", "bitrate"]),
    does("edit_channel", 11, &["what"], &["name", "category", "position", "topic", "slowmode", "age_restricted", "user_limit", "bitrate"]),
    does("delete_channel", 12, &["what"], &[]),
    does("set_access", 14, &["what", "who"], &["allow", "deny", "neutral"]),
    does("create_role", 30, &["name"], &["color", "allow", "deny", "shown_apart", "mentionable"]),
    does("edit_role", 31, &["what"], &["name", "color", "allow", "deny", "shown_apart", "mentionable", "position"]),
    does("delete_role", 32, &["what"], &[]),
    does("add_emoji", 60, &["name", "file"], &[]),
    does("rename_emoji", 61, &["what", "name"], &[]),
    does("delete_emoji", 62, &["what"], &[]),
    does("add_sticker", 90, &["name", "file", "emoji"], &["description"]),
    does("delete_sticker", 92, &["what"], &[]),
    does("add_sound", 130, &["name", "file"], &["emoji"]),
    does("delete_sound", 132, &["what"], &[]),
    does("create_event", 100, &["name", "start"], &["end", "channel", "place", "description", "file"]),
    does("edit_event", 101, &["what"], &["name", "start", "end", "channel", "place", "description", "file"]),
    does("cancel_event", 102, &["what"], &[]),
    does("create_webhook", 50, &["what", "name"], &[]),
    does("delete_webhook", 52, &["what"], &[]),
    does("delete_invite", 42, &["what"], &[]),
];

const NAMES: [&str; DOES.len()] = names();

const fn names() -> [&'static str; DOES.len()] {
    let mut names = [""; DOES.len()];
    let mut i = 0;
    while i < names.len() {
        names[i] = DOES[i].name;
        i += 1;
    }
    names
}

const KINDS: [(&str, u8); 7] = [
    ("text", channel_kind::GUILD_TEXT),
    ("voice", channel_kind::GUILD_VOICE),
    ("category", channel_kind::GUILD_CATEGORY),
    ("announcement", channel_kind::GUILD_ANNOUNCEMENT),
    ("stage", channel_kind::GUILD_STAGE_VOICE),
    ("forum", channel_kind::GUILD_FORUM),
    ("media", channel_kind::GUILD_MEDIA),
];
const LEVELS: [&str; 5] = ["none", "low", "medium", "high", "highest"];
const AFK_MINUTES: [i64; 5] = [1, 5, 15, 30, 60];

static CHANGE: &[Field] = &[
    need("do", Kind::OneOf(&NAMES), "The change."),
    may("what", Kind::Thing, "What it is about: the channel, category, role, emoji, sticker or event (ID or name), the sound or webhook (ID), or the invite's code. For `create_webhook`, its channel."),
    may("name", Kind::Text(100), "The name, or the new one."),
    may("kind", Kind::OneOf(&["text", "voice", "category", "announcement", "stage", "forum", "media"]), "Of a new channel: `text` unless you say so."),
    may("category", Kind::Thing, "The category the channel goes into; \"none\" takes it out of its category."),
    may("position", Kind::Whole(0, 500), "Its place, counted from 0 at the top: a channel's among those of its kind in its category, a role's in the list of roles."),
    may("private", Kind::Flag, "Only your user and administrators see the new channel; `set_access` lets others in."),
    may("topic", Kind::Text(4096), "A channel's topic, or a forum's guidelines; empty takes it away."),
    may("slowmode", Kind::Whole(0, 21600), "Seconds between two messages of somebody."),
    may("age_restricted", Kind::Flag, ""),
    may("user_limit", Kind::Whole(0, 10000), "How many fit into a voice channel; 0 for any number."),
    may("bitrate", Kind::Whole(8, 384), "A voice channel's, in kbps."),
    may("who", Kind::Thing, "Whose access `set_access` is about: a role, \"@everyone\", or a person."),
    may("allow", Kind::List(&Kind::Text(60), 53), "Permissions to give, by the names get_server shows, such as VIEW_CHANNEL or SEND_MESSAGES."),
    may("deny", Kind::List(&Kind::Text(60), 53), "Permissions to take: from a role, or in a channel."),
    may("neutral", Kind::List(&Kind::Text(60), 53), "For `set_access`: permissions that go back to what the roles say."),
    may("color", Kind::Text(7), "A role's colour, such as #5865F2, or \"none\"."),
    may("shown_apart", Kind::Flag, "The role has a group of its own in the member list."),
    may("mentionable", Kind::Flag, "Anyone may mention the role."),
    may("file", Kind::Text(500), "The full path of a file on this computer: the emoji, sticker (PNG or GIF, 512 KB), sound (MP3 or OGG, 5 seconds), an event's cover, or for `set_server` the icon."),
    may("emoji", Kind::Text(60), "The emoji that goes with the sticker or sound."),
    may("description", Kind::Text(1000), "Of a server, sticker or event."),
    may("start", Kind::Text(40), "When the event starts, such as \"2027-02-01 18:00\" in your user's time."),
    may("end", Kind::Text(40), "When the event ends. One with a `place` needs it."),
    may("channel", Kind::Thing, "The voice or stage channel the event is in."),
    may("place", Kind::Text(100), "Where the event is, if it isn't in a channel."),
    may("verification", Kind::OneOf(&LEVELS), "What newcomers need before they can write."),
    may("notifications", Kind::OneOf(&["all_messages", "only_mentions"]), "What members are notified of unless they chose themselves."),
    may("media_filter", Kind::OneOf(&["off", "members_without_roles", "everyone"]), "Whose pictures Discord looks through for sensitive ones."),
    may("afk_channel", Kind::Thing, "The voice channel inactive people are moved to, or \"none\"."),
    may("afk_minutes", Kind::Whole(1, 60), "After how long: 1, 5, 15, 30 or 60."),
    may("welcome_channel", Kind::Thing, "Where Discord says who joined, or \"none\"."),
];

pub static EDIT_SERVER: Tool = Tool {
    name: "edit_server",
    title: "Change a server",
    about: "Changes a server: its settings, channels, categories, permissions, roles, emojis, stickers, sounds, events, webhooks and invites. Put everything that belongs together into one call: your user is asked once, with a list of all of it, and the changes are made in order, about one a second. A later change can name a channel, category or role that an earlier one makes. Look at the server first (get_server, list_channels). Deleting can't be undone.",
    does: Does::Removes,
    discord: true,
    fields: &[need("server", Kind::Thing, "The server: ID or name."), need("changes", Kind::List(&Kind::Object(CHANGE), 50), "The changes, in the order they are made.")],
};

pub async fn edit_server(call: Call) -> Answer {
    let changes = call.args.items("changes");
    if changes.is_empty() {
        return Err("There are no `changes`.".into());
    }
    let wrong: Vec<String> = changes.iter().enumerate().filter_map(|(i, c)| fits(c).err().map(|e| at(i, c, &e))).collect();
    if !wrong.is_empty() {
        return Err(wrong.join("\n"));
    }
    let mut ready = Vec::with_capacity(changes.len());
    for (i, c) in changes.iter().enumerate() {
        ready.push(file_of(c).await.map_err(|e| at(i, c, &e))?);
    }
    let server = call.args.text("server").to_owned();
    let (place, steps) = call
        .tries(move |app| {
            let guild = named::server(app, &server)?;
            Ok((text::server(app, guild), plan(app, guild, &changes, ready)?))
        })
        .await?;
    let lines: Vec<String> = steps.iter().map(|s| s.line.clone()).collect();
    let ask = Ask {
        title: trf("Let {app} change a server?", &[("app", &call.name)]),
        text: format!("{place}\n{}", lines.iter().map(|l| format!("• {l}")).collect::<Vec<_>>().join("\n")),
        rest: None,
        danger: steps.iter().any(|s| s.removes),
    };
    call.may_do(ask).await?;

    let total = steps.len();
    let (mut made, mut said, mut refused) = (vec![None; total], Vec::new(), 0);
    let mut in_a_row = 0;
    for (i, step) in steps.into_iter().enumerate() {
        call.news(i, total, &step.line).await;
        let line = step.line.clone();
        match make(&call, step, i, &mut made).await {
            Ok(more) => {
                in_a_row = 0;
                let id = made[i].map(|id: Id| format!(" (ID {id})")).unwrap_or_default();
                said.push(format!("{}. Done: {line}{id}{more}", i + 1));
            }
            Err(e) => {
                refused += 1;
                in_a_row += 1;
                said.push(format!("{}. NOT done: {line}: {e}", i + 1));
                if in_a_row == 3 && i + 1 < total {
                    said.push(format!("Stopped after three refusals in a row: {} more changes weren't tried.", total - i - 1));
                    break;
                }
            }
        }
    }
    let done = said.iter().filter(|s| s.contains(". Done: ")).count();
    let answer = format!("{done} of {total} changes made.\n{}", said.join("\n"));
    if done == 0 && refused > 0 { Err(answer) } else { Ok(Reply::from(answer).about(place)) }
}

fn at(i: usize, c: &Args, e: &str) -> String {
    format!("`changes[{i}]` ({}): {e}", c.text("do"))
}

/// Whether a change has all the fields it needs and none that mean nothing for it.
fn fits(c: &Args) -> Result<(), String> {
    let Some(d) = DOES.iter().find(|d| d.name == c.text("do")) else { return Err("unknown".into()) };
    let missing: Vec<String> = d.needs.iter().filter(|f| c.some(f).is_none()).map(|f| format!("`{f}`")).collect();
    if !missing.is_empty() {
        return Err(format!("it needs {}.", missing.join(" and ")));
    }
    let extra: Vec<String> = CHANGE.iter().map(|f| f.name).filter(|f| *f != "do" && c.has(f) && !d.needs.contains(f) && !d.takes.contains(f)).map(|f| format!("`{f}`")).collect();
    if !extra.is_empty() {
        return Err(format!("{} isn't for it. It takes: {}.", extra.join(", "), d.needs.iter().chain(d.takes).copied().collect::<Vec<_>>().join(", ")));
    }
    Ok(())
}

/// A change's file, as Discord takes it.
enum Ready {
    Picture(String),
    Sticker(Vec<(String, String)>, (String, Vec<u8>, String)),
    Sound(Map<String, Value>),
}

async fn file_of(c: &Args) -> Result<Option<Ready>, String> {
    let Some(given) = c.some("file") else { return Ok(None) };
    let picture = match c.text("do") {
        "set_server" => (1024, 8 << 20),
        "add_emoji" => (128, 256 << 10),
        "create_event" | "edit_event" => (1600, 8 << 20),
        kind => {
            let file = files::to_send(&[given.to_owned()])?.remove(0);
            let (name, emoji, about) = (c.text("name").to_owned(), c.text("emoji").to_owned(), c.text("description").to_owned());
            let sticker = kind == "add_sticker";
            let read = move || match sticker {
                true => sticker_upload(&file.path, &name, &emoji, &about).map(|(fields, file)| Ready::Sticker(fields, file)),
                false => sound_upload(&file.path, &name).map(Ready::Sound),
            };
            return tokio::task::spawn_blocking(read).await.map_err(|e| e.to_string())?.map(Some);
        }
    };
    files::picture(given, picture.0, picture.1).await.map(|uri| Some(Ready::Picture(uri)))
}

/// Something a change is about: there already, or made by an earlier change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ref {
    Known(Id),
    New(usize),
}

impl Ref {
    fn id(self, made: &[Option<Id>]) -> Result<Id, String> {
        match self {
            Ref::Known(id) => Ok(id),
            Ref::New(i) => made[i].ok_or_else(|| format!("change {} that it builds on wasn't made.", i + 1)),
        }
    }
}

enum Request {
    Api(Method, String, Option<Value>),
    Upload { path: String, fields: Vec<(String, String)>, file: (String, Vec<u8>, String) },
}

/// Gives the request, once what the changes before it made has an ID.
type Make = Box<dyn FnOnce(&[Option<Id>]) -> Result<Request, String> + Send>;

/// A change, ready to be made.
struct Step {
    /// What the question and the answer say about it.
    line: String,
    removes: bool,
    first: Make,
    /// Discord's web client makes some things bare and sets them up after.
    then: Option<Make>,
}

async fn make(call: &Call, step: Step, i: usize, made: &mut [Option<Id>]) -> Result<String, String> {
    let answer = send(call, (step.first)(made)?).await?;
    made[i] = Id::from_value(&answer["id"]).or(Id::from_value(&answer["sound_id"]));
    if let Some(then) = step.then {
        send(call, then(made)?).await.map_err(|e| format!("it was made (ID {}), but not set up: {e}", made[i].map(|i| i.to_string()).unwrap_or_default()))?;
    }
    // (Who has a webhook's address can write with it: it's said once, here.)
    let address = answer["token"].as_str().filter(|_| answer["channel_id"].is_string()).zip(made[i]);
    Ok(address.map(|(token, id)| format!(", address: https://discord.com/api/webhooks/{id}/{token}")).unwrap_or_default())
}

async fn send(call: &Call, request: Request) -> Result<Value, String> {
    call.pace_all(Pace::Change).await?;
    // (A channel that is changed is in the list, if its server is open.)
    if let Request::Api(_, path, _) = &request {
        if let Some(channel) = path.strip_prefix("/channels/").and_then(|p| p.split(['/', '?']).next()).and_then(|id| id.parse().ok()) {
            call.shows(Place::Channel(Id(channel)), None).await?;
        }
    }
    let answer = match request {
        Request::Api(method, path, body) => call.api(method, path, body).await,
        Request::Upload { path, fields, file } => call.command(move |tag| Command::ApiUpload { tag, path, fields, file }).await,
    };
    answer.map_err(|e| format!("Discord refused: {e}"))
}

/// What an earlier change makes.
struct Made {
    at: usize,
    role: bool,
    kind: u8,
    name: String,
    category: Option<Ref>,
    private: bool,
}

/// A list channels stand in: its category, and whether it's of categories (0), voice channels (1) or
/// others (2).
type List = (Option<Ref>, u8);

/// The lists that earlier changes moved a channel in, as they will be then.
#[derive(Default)]
struct Order(Vec<(List, Vec<Id>)>);

impl Order {
    /// Moves `id` to `place` (None: the end) of `list`, which has `now` in it at the moment. Gives
    /// the whole list, and the place it got.
    fn put(&mut self, list: List, now: Vec<Id>, id: Id, place: Option<usize>) -> (Vec<Id>, usize) {
        let mut order = match self.0.iter().position(|(l, _)| *l == list) {
            Some(i) => self.0.remove(i).1,
            // (What an earlier change took out of it isn't in it any more.)
            None => now.into_iter().filter(|c| !self.0.iter().any(|(_, o)| o.contains(c))).collect(),
        };
        self.0.iter_mut().for_each(|(_, o)| o.retain(|c| *c != id));
        order.retain(|c| *c != id);
        let place = place.unwrap_or(order.len()).min(order.len());
        order.insert(place, id);
        self.0.push((list, order.clone()));
        (order, place)
    }
}

struct Plan<'a> {
    app: &'a RustCord,
    guild: Id,
    made: Vec<Made>,
    order: Order,
    /// What the changes so far say about who (a role or person) may do what
    /// in which channel: allowed and denied.
    access: Vec<((Ref, Ref), (u64, u64))>,
}

fn plan(app: &RustCord, guild: Id, changes: &[Args], files: Vec<Option<Ready>>) -> Result<Vec<Step>, String> {
    let mut plan = Plan { app, guild, made: Vec::new(), order: Order::default(), access: Vec::new() };
    let (mut steps, mut wrong) = (Vec::new(), Vec::new());
    for (i, (c, file)) in changes.iter().zip(files).enumerate() {
        match plan.step(i, c, file) {
            Ok(step) => steps.push(step),
            Err(e) => wrong.push(at(i, c, &e)),
        }
    }
    if wrong.is_empty() { Ok(steps) } else { Err(format!("Nothing was changed yet.\n{}", wrong.join("\n"))) }
}

/// What a change sets, for the question: "Slowmode: 10 s".
#[derive(Default)]
struct Said(Vec<String>);

impl Said {
    fn set(&mut self, label: &str, value: impl std::fmt::Display) {
        self.0.push(format!("{}: {value}", tr(label)));
    }

    fn mark(&mut self, label: &str, on: bool) {
        self.set(label, if on { "✓" } else { "✗" });
    }

    /// Permissions given and taken, by the names RustCord's pages have for them.
    fn access(&mut self, allow: u64, deny: u64, neutral: u64, channel: bool) {
        for (sign, bits) in [("✓", allow), ("✗", deny), ("–", neutral)] {
            let names: Vec<&str> = (0..PERMISSIONS.len() as u32).filter(|b| bits & (1 << b) != 0).map(|b| permission_name(b, channel).map_or(PERMISSIONS[b as usize], tr)).collect();
            if !names.is_empty() {
                self.0.push(format!("{sign} {}", names.join(", ")));
            }
        }
    }
}

fn iso(t: chrono::DateTime<chrono::Local>) -> String {
    t.with_timezone(&chrono::Utc).to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// A colour as people write it: "#5865F2"; "none" for none.
fn color(s: &str) -> Result<u32, String> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("none") {
        return Ok(0);
    }
    let hex = s.trim_start_matches('#');
    if hex.len() != 6 {
        return Err(format!("\"{s}\" isn't a colour. Write it like #5865F2, or \"none\"."));
    }
    u32::from_str_radix(hex, 16).map_err(|_| format!("\"{s}\" isn't a colour. Write it like #5865F2, or \"none\"."))
}

fn is_none(s: &str) -> bool {
    s.trim().eq_ignore_ascii_case("none")
}

/// Those of a category that stand in one list with a channel of this kind:
/// Discord keeps voice channels below the others.
fn beside<'a>(app: &'a RustCord, guild: Id, kind: u8, category: Option<Id>, but: Id) -> Vec<&'a Channel> {
    let ids = app.store.guilds.get(&guild).map_or(&[][..], |g| g.channels.as_slice());
    let of = |c: &&Channel| match kind {
        channel_kind::GUILD_CATEGORY => c.kind == kind,
        _ => c.kind != channel_kind::GUILD_CATEGORY && !channel_kind::is_thread(c.kind) && c.parent_id == category && channel_kind::is_voice(c.kind) == channel_kind::is_voice(kind),
    };
    let mut all: Vec<&Channel> = ids.iter().filter_map(|c| app.store.channels.get(c)).filter(of).filter(|c| c.id != but).collect();
    all.sort_by_key(|c| (c.position, c.id));
    all
}

impl<'a> Plan<'a> {
    fn allowed(&self, bits: u64) -> Result<(), String> {
        self.allowed_by(self.app.store.guild_perms(self.guild), bits)
    }

    fn allowed_in(&self, channel: Ref, bits: u64) -> Result<(), String> {
        let of = |id: Id| self.app.store.channels.get(&id).and_then(|c| self.app.store.channel_perms(c));
        let mine = match channel {
            Ref::Known(id) => of(id).unwrap_or_else(|| self.app.store.guild_perms(self.guild)),
            Ref::New(_) => self.app.store.guild_perms(self.guild),
        };
        self.allowed_by(mine, bits)
    }

    /// Any one of `bits` is enough.
    fn allowed_by(&self, mine: u64, bits: u64) -> Result<(), String> {
        if mine & (bits | permissions::ADMINISTRATOR) != 0 {
            return Ok(());
        }
        Err(format!("your user may not do that there. It takes the permission {}.", super::servers::permission_names(bits).replace(", ", " or ")))
    }

    /// Only what your user may do themselves can be given or taken.
    fn mine_to_give(&self, bits: u64) -> Result<(), String> {
        let mine = self.app.store.guild_perms(self.guild);
        let missing = if mine & permissions::ADMINISTRATOR != 0 { 0 } else { bits & !mine };
        if missing == 0 { Ok(()) } else { Err(format!("your user can't change these permissions, as they don't have them: {}.", super::servers::permission_names(missing))) }
    }

    fn made_before(&self, s: &str, of: impl Fn(&Made) -> bool) -> Option<Ref> {
        let plain = |s: &str| channel_slug(s.trim().trim_start_matches(['#', '@']));
        self.made.iter().rev().find(|m| of(m) && plain(&m.name) == plain(s)).map(|m| Ref::New(m.at))
    }

    /// A channel or category.
    fn channel(&self, s: &str) -> Result<Ref, String> {
        if let Some(new) = self.made_before(s, |m| !m.role) {
            return Ok(new);
        }
        let found = named::channel(self.app, s, Some(self.guild)).or_else(|e| named::category(self.app, s, self.guild).map_err(|_| e))?;
        match self.app.store.channels.get(&found).and_then(|c| c.guild_id) == Some(self.guild) {
            true => Ok(Ref::Known(found)),
            false => Err("that channel isn't in this server.".into()),
        }
    }

    fn category(&self, s: &str) -> Result<Ref, String> {
        match self.made_before(s, |m| !m.role && m.kind == channel_kind::GUILD_CATEGORY) {
            Some(new) => Ok(new),
            None => named::category(self.app, s, self.guild).map(Ref::Known),
        }
    }

    fn known_channel(&self, s: &str) -> Result<&'a Channel, String> {
        match self.channel(s)? {
            Ref::Known(id) => self.app.store.channels.get(&id).ok_or_else(|| "RustCord doesn't know that channel.".into()),
            Ref::New(i) => Err(format!("change {} makes that channel: say there how it should be.", i + 1)),
        }
    }

    /// A role that is there already, and below your user's highest.
    fn known_role(&self, s: &str) -> Result<&'a Role, String> {
        if let Some(Ref::New(i)) = self.made_before(s, |m| m.role) {
            return Err(format!("change {} makes that role: say there how it should be.", i + 1));
        }
        let id = named::role(self.app, s, self.guild)?;
        let role = self.app.store.guilds.get(&self.guild).and_then(|g| g.guild.roles.iter().find(|r| r.id == id)).ok_or("RustCord doesn't know that role.")?;
        if RoleRank::of(role) >= self.app.store.my_top_role(self.guild) {
            return Err(format!("{} isn't below your user's highest role, so they can't change it.", text::short(&role.name, 60)));
        }
        Ok(role)
    }

    fn name_of(&self, what: Ref) -> String {
        match what {
            Ref::Known(id) if id == self.guild => "@everyone".into(),
            Ref::Known(id) if self.app.store.channels.contains_key(&id) => text::channel_name(self.app, id),
            Ref::Known(id) => self.app.store.role_name(Some(self.guild), id).map_or_else(|| text::person_by_id(self.app, id), |r| format!("@{}", text::short(&r, 60))),
            Ref::New(i) => self.made.iter().find(|m| m.at == i).map(|m| text::short(&m.name, 60)).unwrap_or_default(),
        }
    }

    /// Who may do what in a channel now: what was allowed and denied them there.
    fn access_of(&self, channel: Ref, who: Ref) -> (u64, u64) {
        if let Some((_, bits)) = self.access.iter().rev().find(|(of, _)| *of == (channel, who)) {
            return *bits;
        }
        match channel {
            Ref::Known(id) => {
                let own = self.app.store.channels.get(&id).map_or(&[][..], |c| c.permission_overwrites.as_slice());
                own.iter().find(|o| Ref::Known(o.id) == who).map_or((0, 0), |o| (o.allow_bits(), o.deny_bits()))
            }
            Ref::New(i) => match self.made.iter().find(|m| m.at == i) {
                Some(m) if m.private && who == Ref::Known(self.guild) => (0, permissions::VIEW_CHANNEL),
                Some(m) if m.private => if self.app.store.me_id().map(Ref::Known) == Some(who) { (permissions::VIEW_CHANNEL, 0) } else { (0, 0) },
                // (A new channel starts with what its category has.)
                Some(Made { category: Some(parent), .. }) => self.access_of(*parent, who),
                _ => (0, 0),
            },
        }
    }

    /// What a channel's own settings page would send.
    fn channel_settings(c: &Args, kind: u8, said: &mut Said) -> Result<Map<String, Value>, String> {
        let voice = channel_kind::is_voice(kind);
        let mut body = Map::new();
        if c.has("topic") {
            if voice || kind == channel_kind::GUILD_CATEGORY {
                return Err("voice channels and categories have no `topic`.".into());
            }
            let topic = c.text("topic").trim();
            if topic.chars().count() > 1024 && !matches!(kind, channel_kind::GUILD_FORUM | channel_kind::GUILD_MEDIA) {
                return Err("a `topic` has 1024 characters at most.".into());
            }
            body.insert("topic".into(), topic.into());
            said.set("Channel Topic", text::short(topic, 120));
        }
        if let Some(seconds) = c.whole("slowmode") {
            body.insert("rate_limit_per_user".into(), seconds.into());
            said.set("Slowmode", format!("{seconds} s"));
        }
        if let Some(on) = c.flag("age_restricted") {
            body.insert("nsfw".into(), on.into());
            said.mark("Age-Restricted Channel", on);
        }
        for (field, key, label, times, unit) in [("user_limit", "user_limit", "User Limit", 1, ""), ("bitrate", "bitrate", "Bitrate", 1000, " kbps")] {
            if let Some(n) = c.whole(field) {
                if !voice {
                    return Err(format!("only voice channels have a `{field}`."));
                }
                body.insert(key.into(), (n * times).into());
                said.set(label, format!("{n}{unit}"));
            }
        }
        Ok(body)
    }

    fn bits(c: &Args, field: &str) -> Result<u64, String> {
        permission_bits(&c.list(field)).map_err(|e| format!("`{field}`: {e}"))
    }

    fn step(&mut self, at: usize, c: &Args, file: Option<Ready>) -> Result<Step, String> {
        let (app, guild, act) = (self.app, self.guild, c.text("do"));
        let entry = DOES.iter().find(|d| d.name == act).map_or(0, |d| d.entry);
        let mut said = Said::default();
        // (What it is about, for the line; then what is set.)
        let step = |about: &str, said: Said, first: Make, then: Option<Make>| {
            let mut line = format!("{}: {about}", tr(audit_action(entry)));
            if !said.0.is_empty() {
                line.push_str(&format!(" ({})", said.0.join("; ")));
            }
            Step { line, removes: act.starts_with("delete") || act == "cancel_event", first, then }
        };
        let simple = |method: Method, path: String, body: Option<Value>| -> Make { Box::new(move |_| Ok(Request::Api(method, path, body))) };
        let name = c.some("name").map(str::trim);
        let picture = |file: Option<Ready>| match file {
            Some(Ready::Picture(uri)) => Some(uri),
            _ => None,
        };

        Ok(match act {
            "set_server" => {
                self.allowed(permissions::MANAGE_GUILD)?;
                let mut body = Map::new();
                if let Some(name) = name {
                    if name.chars().count() < 2 {
                        return Err("a server's name has at least 2 characters.".into());
                    }
                    body.insert("name".into(), name.into());
                    said.set("Server Name", name);
                }
                if c.has("description") {
                    let about = c.text("description").trim();
                    body.insert("description".into(), if about.is_empty() { Value::Null } else { about.into() });
                    said.set("Server Description", text::short(about, 120));
                }
                if let Some(uri) = picture(file) {
                    body.insert("icon".into(), uri.into());
                    said.set("Icon", text::short(c.text("file"), 120));
                }
                if let Some(level) = LEVELS.iter().position(|l| *l == c.text("verification")) {
                    body.insert("verification_level".into(), level.into());
                    said.set("Verification Level", tr(["None", "Low", "Medium", "High", "Highest"][level]));
                }
                if let Some(which) = c.some("notifications") {
                    let only = which == "only_mentions";
                    body.insert("default_message_notifications".into(), u8::from(only).into());
                    said.set("Default Notification Settings", tr(if only { "Only @mentions" } else { "All Messages" }));
                }
                if let Some(of) = ["off", "members_without_roles", "everyone"].iter().position(|f| *f == c.text("media_filter")) {
                    body.insert("explicit_content_filter".into(), of.into());
                    said.set("Sensitive content filters", tr(["Do not filter", "Filter messages from server members without roles", "Filter messages from all members"][of]));
                }
                for (field, key, label) in [("afk_channel", "afk_channel_id", "Inactive Channel"), ("welcome_channel", "system_channel_id", "System Messages Channel")] {
                    let Some(given) = c.some(field) else { continue };
                    if is_none(given) {
                        body.insert(key.into(), Value::Null);
                        said.set(label, tr("None"));
                        continue;
                    }
                    let ch = self.known_channel(given)?;
                    if (ch.kind == channel_kind::GUILD_VOICE) != (field == "afk_channel") {
                        return Err(format!("`{field}` has to be a {} channel.", if field == "afk_channel" { "voice" } else { "text" }));
                    }
                    body.insert(key.into(), ch.id.to_string().into());
                    said.set(label, text::channel_name(app, ch.id));
                }
                if let Some(minutes) = c.whole("afk_minutes") {
                    if !AFK_MINUTES.contains(&minutes) {
                        return Err("`afk_minutes` is 1, 5, 15, 30 or 60.".into());
                    }
                    body.insert("afk_timeout".into(), (minutes * 60).into());
                    said.set("Inactive Timeout", trf("{n} minutes", &[("n", &minutes)]));
                }
                if body.is_empty() {
                    return Err("it says nothing to change.".into());
                }
                step(&text::server(app, guild), said, simple(Method::PATCH, format!("/guilds/{guild}"), Some(Value::Object(body))), None)
            }

            "create_channel" => {
                self.allowed(permissions::MANAGE_CHANNELS)?;
                let kind = c.some("kind").and_then(|k| KINDS.iter().find(|(name, _)| *name == k)).map_or(channel_kind::GUILD_TEXT, |(_, kind)| *kind);
                let (voice, group) = (channel_kind::is_voice(kind), kind == channel_kind::GUILD_CATEGORY);
                let community = app.store.guilds.get(&guild).is_some_and(|g| g.guild.has_feature("COMMUNITY"));
                if matches!(kind, channel_kind::GUILD_ANNOUNCEMENT | channel_kind::GUILD_STAGE_VOICE) && !community {
                    return Err("only community servers have announcement and stage channels.".into());
                }
                let called = name.unwrap_or_default();
                let called = if voice || group { called.to_owned() } else { channel_slug(called) };
                let category = match c.some("category").filter(|s| !is_none(s)) {
                    Some(_) if group => return Err("a category can't be in another.".into()),
                    Some(s) => Some(self.category(s)?),
                    None => None,
                };
                let private = c.on("private");
                if let Some(into) = category {
                    said.set("Category", self.name_of(into));
                }
                if private {
                    said.mark("Private Channel", true);
                }
                let more = Self::channel_settings(c, kind, &mut said)?;
                let mut body = json!({ "type": kind, "name": called, "permission_overwrites": [] });
                if private {
                    // (As Create Channel does: hidden from everyone, and open to yourself.)
                    let mut only = vec![json!({ "id": guild.to_string(), "type": 0, "allow": "0", "deny": permissions::VIEW_CHANNEL.to_string() })];
                    if !app.store.has_perm(guild, permissions::ADMINISTRATOR) {
                        only.extend(app.store.me_id().map(|me| json!({ "id": me.to_string(), "type": 1, "allow": permissions::VIEW_CHANNEL.to_string(), "deny": "0" })));
                    }
                    body["permission_overwrites"] = only.into();
                } else if let Some(o) = body.as_object_mut().filter(|_| category.is_some()) {
                    // (Left out, it gets its category's.)
                    o.remove("permission_overwrites");
                }
                let shown = if voice || group { called.clone() } else { format!("#{called}") };
                self.made.push(Made { at, role: false, kind, name: called, category, private });
                let first: Make = Box::new(move |made| {
                    if let Some(parent) = category {
                        body["parent_id"] = parent.id(made)?.to_string().into();
                    }
                    Ok(Request::Api(Method::POST, format!("/guilds/{guild}/channels"), Some(body)))
                });
                let then: Option<Make> = (!more.is_empty()).then(|| -> Make { Box::new(move |made| Ok(Request::Api(Method::PATCH, format!("/channels/{}", Ref::New(at).id(made)?), Some(Value::Object(more))))) });
                step(&shown, said, first, then)
            }

            "edit_channel" => {
                let ch = self.known_channel(c.text("what"))?;
                let (id, kind) = (ch.id, ch.kind);
                self.allowed_in(Ref::Known(id), permissions::MANAGE_CHANNELS)?;
                let mut body = Map::new();
                if let Some(name) = name {
                    let called = if channel_kind::is_voice(kind) || kind == channel_kind::GUILD_CATEGORY { name.to_owned() } else { channel_slug(name) };
                    said.set("Channel Name", &called);
                    body.insert("name".into(), called.into());
                }
                body.extend(Self::channel_settings(c, kind, &mut said)?);
                let edit = (!body.is_empty()).then(|| simple(Method::PATCH, format!("/channels/{id}"), Some(Value::Object(body))));
                // Another category or place: what dragging it there sends.
                let moved: Option<Make> = if c.has("category") || c.has("position") {
                    let into = match c.some("category") {
                        Some(_) if kind == channel_kind::GUILD_CATEGORY => return Err("a category can't be in another.".into()),
                        Some(s) if is_none(s) => None,
                        Some(s) => Some(self.category(s)?),
                        None => ch.parent_id.map(Ref::Known),
                    };
                    if c.has("category") {
                        said.set("Category", into.map_or_else(|| tr("None").to_owned(), |into| self.name_of(into)));
                    }
                    let others: Vec<Id> = match into {
                        Some(Ref::New(_)) => Vec::new(),
                        Some(Ref::Known(parent)) => beside(app, guild, kind, Some(parent), id).iter().map(|c| c.id).collect(),
                        None => beside(app, guild, kind, None, id).iter().map(|c| c.id).collect(),
                    };
                    let list = match kind {
                        channel_kind::GUILD_CATEGORY => 0,
                        _ if channel_kind::is_voice(kind) => 1,
                        _ => 2,
                    };
                    let (order, place) = self.order.put((into, list), others, id, c.whole("position").map(|p| p as usize));
                    if c.has("position") {
                        said.0.push(format!("{} {}", tr("Move Channel"), place + 1));
                    }
                    Some(Box::new(move |made| {
                        let parent = into.map(|into| into.id(made)).transpose()?;
                        let list = order.iter().enumerate().map(|(i, c)| {
                            let mut one = json!({ "id": c.to_string(), "position": i });
                            if *c == id && kind != channel_kind::GUILD_CATEGORY {
                                one["parent_id"] = parent.map_or(Value::Null, |p| p.to_string().into());
                                one["lock_permissions"] = false.into();
                            }
                            one
                        });
                        Ok(Request::Api(Method::PATCH, format!("/guilds/{guild}/channels"), Some(Value::Array(list.collect()))))
                    }))
                } else {
                    None
                };
                let (first, then) = match (edit, moved) {
                    (Some(edit), moved) => (edit, moved),
                    (None, Some(moved)) => (moved, None),
                    (None, None) => return Err("it says nothing to change.".into()),
                };
                step(&text::channel_name(app, id), said, first, then)
            }

            "delete_channel" => {
                let ch = self.known_channel(c.text("what"))?;
                self.allowed_in(Ref::Known(ch.id), permissions::MANAGE_CHANNELS)?;
                step(&text::channel_name(app, ch.id), said, simple(Method::DELETE, format!("/channels/{}", ch.id), None), None)
            }

            "set_access" => {
                let channel = self.channel(c.text("what"))?;
                self.allowed_in(channel, permissions::MANAGE_ROLES)?;
                let given = c.text("who").trim();
                let (who, member) = if matches!(given.to_lowercase().as_str(), "@everyone" | "everyone") {
                    (Ref::Known(guild), false)
                } else if let Some(new) = self.made_before(given, |m| m.role) {
                    (new, false)
                } else {
                    // (A plain name is a role's first; one with @ is as likely a person's.)
                    match (named::role(app, given.trim_start_matches('@'), guild), named::person(app, given, Some(guild))) {
                        (Ok(role), person) if !given.starts_with('@') || person.is_err() => (Ref::Known(role), false),
                        (_, Ok(person)) => (Ref::Known(person), true),
                        (Err(e), Err(_)) => return Err(e),
                        (Ok(role), Err(_)) => (Ref::Known(role), false),
                    }
                };
                let (allow, deny, neutral) = (Self::bits(c, "allow")?, Self::bits(c, "deny")?, Self::bits(c, "neutral")?);
                if allow & deny | allow & neutral | deny & neutral != 0 {
                    return Err("the same permission is in two of the lists.".into());
                }
                if allow | deny | neutral == 0 {
                    return Err("it says no permissions: give `allow`, `deny` or `neutral`.".into());
                }
                self.mine_to_give(allow | deny | neutral)?;
                let (had, lacked) = self.access_of(channel, who);
                let now = ((had | allow) & !(deny | neutral), (lacked | deny) & !(allow | neutral));
                self.access.push(((channel, who), now));
                said.access(allow, deny, neutral, true);
                let about = format!("{}, {}", self.name_of(channel), self.name_of(who));
                let first: Make = Box::new(move |made| {
                    let path = format!("/channels/{}/permissions/{}", channel.id(made)?, who.id(made)?);
                    Ok(match now {
                        // (Nothing of its own is left: the page takes the entry away.)
                        (0, 0) => Request::Api(Method::DELETE, path, None),
                        (allow, deny) => Request::Api(Method::PUT, path, Some(json!({ "type": u8::from(member), "allow": allow.to_string(), "deny": deny.to_string() }))),
                    })
                });
                step(&about, said, first, None)
            }

            "create_role" | "edit_role" => {
                self.allowed(permissions::MANAGE_ROLES)?;
                let role = if act == "edit_role" { Some(self.known_role(c.text("what"))?) } else { None };
                let everyone = app.store.guilds.get(&guild).and_then(|g| g.guild.roles.iter().find(|r| r.id == guild)).map_or(0, Role::permission_bits);
                let (allow, deny) = (Self::bits(c, "allow")?, Self::bits(c, "deny")?);
                if allow & deny != 0 {
                    return Err("the same permission is in `allow` and `deny`.".into());
                }
                self.mine_to_give(allow | deny)?;
                let mut body = Map::new();
                if let Some(name) = name.filter(|_| role.is_some()) {
                    body.insert("name".into(), name.into());
                    said.set("Name", name);
                }
                // (A new role starts with what @everyone may do.)
                let had = role.map_or(everyone, Role::permission_bits);
                let now = (had | allow) & !deny;
                if now != had {
                    body.insert("permissions".into(), now.to_string().into());
                }
                said.access(allow, deny, 0, false);
                if let Some(shade) = c.some("color").map(color).transpose()? {
                    body.insert("color".into(), shade.into());
                    body.insert("colors".into(), json!({ "primary_color": shade, "secondary_color": null, "tertiary_color": null }));
                    said.set("Role Color", if shade == 0 { tr("None").to_owned() } else { format!("#{shade:06X}") });
                }
                for (field, key, label) in [("shown_apart", "hoist", "Display role members separately from online members"), ("mentionable", "mentionable", "Allow anyone to @mention this role")] {
                    if let Some(on) = c.flag(field) {
                        body.insert(key.into(), on.into());
                        said.mark(label, on);
                    }
                }
                let Some(role) = role else {
                    let called = name.unwrap_or_default().to_owned();
                    self.made.push(Made { at, role: true, kind: 0, name: called.clone(), category: None, private: false });
                    let first = simple(Method::POST, format!("/guilds/{guild}/roles"), Some(json!({ "name": called, "color": 0 })));
                    let then: Option<Make> = (!body.is_empty()).then(|| -> Make { Box::new(move |made| Ok(Request::Api(Method::PATCH, format!("/guilds/{guild}/roles/{}", Ref::New(at).id(made)?), Some(Value::Object(body))))) });
                    return Ok(step(&called, said, first, then));
                };
                let edit = (!body.is_empty()).then(|| simple(Method::PATCH, format!("/guilds/{guild}/roles/{}", role.id), Some(Value::Object(body))));
                let moved = match c.whole("position") {
                    Some(to) => {
                        let moves = roles_moved(app, guild, role.id, to as usize)?;
                        said.0.push(format!("{} {}", tr("Move Role"), to + 1));
                        let list: Vec<Value> = moves.iter().map(|(id, position)| json!({ "id": id.to_string(), "position": position })).collect();
                        (!list.is_empty()).then(|| simple(Method::PATCH, format!("/guilds/{guild}/roles"), Some(Value::Array(list))))
                    }
                    None => None,
                };
                let (first, then) = match (edit, moved) {
                    (Some(edit), moved) => (edit, moved),
                    (None, Some(moved)) => (moved, None),
                    (None, None) => return Err("it says nothing that isn't so already.".into()),
                };
                step(&format!("@{}", text::short(&role.name, 60)), said, first, then)
            }

            "delete_role" => {
                self.allowed(permissions::MANAGE_ROLES)?;
                let role = self.known_role(c.text("what"))?;
                if role.id == guild || (role.managed && !role.is_linked()) {
                    return Err("that role can't be deleted: Discord or an app keeps it.".into());
                }
                let path = format!("/guilds/{guild}/roles/{}", role.id);
                let delete = simple(Method::DELETE, path.clone(), None);
                // (A linked role asks for no connection any more first, as on RustCord's own page.)
                let unlink = role.is_linked().then(|| simple(Method::PUT, format!("{path}/connections/configuration"), Some(json!([]))));
                let (first, then) = match unlink {
                    Some(unlink) => (unlink, Some(delete)),
                    None => (delete, None),
                };
                step(&format!("@{}", text::short(&role.name, 60)), said, first, then)
            }

            "add_emoji" => {
                self.allowed(permissions::CREATE_GUILD_EXPRESSIONS | permissions::MANAGE_GUILD_EXPRESSIONS)?;
                let called = emoji_name(name.unwrap_or_default())?;
                let Some(uri) = picture(file) else { return Err("it has no picture.".into()) };
                said.0.push(text::short(c.text("file"), 120));
                step(&format!(":{called}:"), said, simple(Method::POST, format!("/guilds/{guild}/emojis"), Some(json!({ "image": uri, "name": called, "roles": [] }))), None)
            }

            "rename_emoji" | "delete_emoji" => {
                self.allowed(permissions::CREATE_GUILD_EXPRESSIONS | permissions::MANAGE_GUILD_EXPRESSIONS)?;
                let all = app.store.guilds.get(&guild).map_or(&[][..], |g| g.guild.emojis.as_slice());
                let wanted = c.text("what").trim();
                // (As it is written in a message, `<:name:id>`, by ID or by name.)
                let id = wanted.trim_end_matches('>').rsplit(':').next().and_then(|i| i.parse().ok()).map(Id);
                let found = all.iter().find(|e| id.is_some() && e.id == id).or_else(|| all.iter().find(|e| e.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(wanted.trim_matches(':')))));
                let (Some(id), was) = (found.and_then(|e| e.id), found.and_then(|e| e.name.clone()).unwrap_or_default()) else { return Err(format!("the server has no emoji \"{wanted}\".")) };
                let path = format!("/guilds/{guild}/emojis/{id}");
                if act == "delete_emoji" {
                    return Ok(step(&format!(":{was}:"), said, simple(Method::DELETE, path, None), None));
                }
                let called = emoji_name(name.unwrap_or_default())?;
                step(&format!(":{was}: → :{called}:"), said, simple(Method::PATCH, path, Some(json!({ "name": called }))), None)
            }

            "add_sticker" => {
                self.allowed(permissions::CREATE_GUILD_EXPRESSIONS | permissions::MANAGE_GUILD_EXPRESSIONS)?;
                let Some(Ready::Sticker(fields, file)) = file else { return Err("it has no picture.".into()) };
                said.0.push(text::short(c.text("file"), 120));
                let first: Make = Box::new(move |_| Ok(Request::Upload { path: format!("/guilds/{guild}/stickers"), fields, file }));
                step(name.unwrap_or_default(), said, first, None)
            }

            "delete_sticker" => {
                self.allowed(permissions::CREATE_GUILD_EXPRESSIONS | permissions::MANAGE_GUILD_EXPRESSIONS)?;
                let (wanted, all) = (c.text("what").trim(), app.store.guilds.get(&guild).map_or(&[][..], |g| g.guild.stickers.as_slice()));
                let found = all.iter().find(|s| s.id.to_string() == wanted).or_else(|| all.iter().find(|s| s.name.eq_ignore_ascii_case(wanted)));
                let found = found.ok_or_else(|| format!("the server has no sticker \"{wanted}\"."))?;
                step(&text::short(&found.name, 60), said, simple(Method::DELETE, format!("/guilds/{guild}/stickers/{}", found.id), None), None)
            }

            "add_sound" => {
                self.allowed(permissions::CREATE_GUILD_EXPRESSIONS | permissions::MANAGE_GUILD_EXPRESSIONS)?;
                let Some(Ready::Sound(mut body)) = file else { return Err("it has no sound.".into()) };
                if let Some(given) = c.some("emoji") {
                    let emoji = text::read_emoji(app, given, None)?;
                    body.insert("emoji_id".into(), emoji.id.map_or(Value::Null, |i| i.to_string().into()));
                    body.insert("emoji_name".into(), if emoji.id.is_some() { Value::Null } else { emoji.name.into() });
                }
                said.0.push(text::short(c.text("file"), 120));
                step(name.unwrap_or_default(), said, simple(Method::POST, format!("/guilds/{guild}/soundboard-sounds"), Some(Value::Object(body))), None)
            }

            "delete_sound" | "delete_webhook" => {
                self.allowed(if act == "delete_sound" { permissions::CREATE_GUILD_EXPRESSIONS | permissions::MANAGE_GUILD_EXPRESSIONS } else { permissions::MANAGE_WEBHOOKS })?;
                let id: u64 = c.text("what").trim().parse().map_err(|_| "`what` has to be its ID here: get_server lists them.")?;
                let path = if act == "delete_sound" { format!("/guilds/{guild}/soundboard-sounds/{id}") } else { format!("/webhooks/{id}") };
                step(&id.to_string(), said, simple(Method::DELETE, path, None), None)
            }

            "create_event" | "edit_event" => {
                let was = if act == "edit_event" { Some(self.event(c.text("what"))?) } else { None };
                self.allowed(permissions::CREATE_EVENTS | permissions::MANAGE_EVENTS)?;
                let body = self.event_body(c, was, picture(file), &mut said)?;
                let (method, path) = match was {
                    Some(e) => (Method::PATCH, format!("/guilds/{guild}/scheduled-events/{}", e.id)),
                    None => (Method::POST, format!("/guilds/{guild}/scheduled-events")),
                };
                let about = was.map_or_else(|| name.unwrap_or_default().to_owned(), |e| e.name.clone());
                step(&text::short(&about, 100), said, simple(method, path, Some(body)), None)
            }

            "cancel_event" => {
                self.allowed(permissions::CREATE_EVENTS | permissions::MANAGE_EVENTS)?;
                let event = self.event(c.text("what"))?;
                step(&text::short(&event.name, 100), said, simple(Method::DELETE, format!("/guilds/{guild}/scheduled-events/{}", event.id), None), None)
            }

            "create_webhook" => {
                let channel = self.channel(c.text("what"))?;
                self.allowed_in(channel, permissions::MANAGE_WEBHOOKS)?;
                let body = json!({ "name": name });
                let first: Make = Box::new(move |made| Ok(Request::Api(Method::POST, format!("/channels/{}/webhooks", channel.id(made)?), Some(body))));
                step(&format!("{}, {}", name.unwrap_or_default(), self.name_of(channel)), said, first, None)
            }

            "delete_invite" => {
                self.allowed(permissions::MANAGE_GUILD | permissions::MANAGE_CHANNELS)?;
                let code = discord::http::invite_code(c.text("what")).ok_or("`what` has to be the invite's link or code.")?;
                step(&format!("discord.gg/{code}"), said, simple(Method::DELETE, format!("/invites/{code}"), None), None)
            }
            _ => return Err("RustCord doesn't know that change.".into()),
        })
    }

    fn event(&self, s: &str) -> Result<&'a ScheduledEvent, String> {
        let (all, wanted) = (self.app.store.guild_events(self.guild), s.trim());
        let found = all.iter().find(|e| e.id.to_string() == wanted).or_else(|| all.iter().find(|e| e.name.eq_ignore_ascii_case(wanted)));
        found.ok_or_else(|| format!("the server has no event \"{wanted}\"."))
    }

    /// All of an event, as Discord's page sends it, also when only a part of
    /// it changes.
    fn event_body(&self, c: &Args, was: Option<&ScheduledEvent>, cover: Option<String>, said: &mut Said) -> Result<Value, String> {
        let local = |t: chrono::DateTime<chrono::Utc>| t.with_timezone(&chrono::Local);
        let name = c.some("name").map_or_else(|| was.map(|e| e.name.clone()).unwrap_or_default(), |n| n.trim().to_owned());
        if was.is_some() && c.has("name") {
            said.set("Name", &name);
        }
        let start = match c.some("start") {
            Some(s) => text::when(s)?,
            None => was.and_then(|e| e.start).map(local).ok_or("it needs a `start`.")?,
        };
        if c.has("start") {
            if start <= chrono::Local::now() {
                return Err("the `start` has to be in the future.".into());
            }
            said.set("Start", start.format("%Y-%m-%d %H:%M"));
        }
        let end = match c.some("end") {
            Some(s) => Some(text::when(s)?),
            None => was.and_then(|e| e.end).map(local),
        };
        if end.is_some_and(|end| end <= start) {
            return Err("the `end` has to be after the `start`.".into());
        }
        if let Some(end) = end.filter(|_| c.has("end")) {
            said.set("End Time", end.format("%Y-%m-%d %H:%M"));
        }
        let mut body = json!({ "name": name, "privacy_level": 2 });
        let channel = match c.some("channel") {
            Some(s) => Some(self.known_channel(s)?.id),
            None if c.has("place") => None,
            None => was.and_then(|e| e.channel_id),
        };
        let place = c.some("place").map(str::trim).or(was.map(|e| e.location.as_str())).unwrap_or_default();
        body["scheduled_start_time"] = iso(start).into();
        if let Some(about) = c.some("description").or(was.map(|e| e.description.as_str()).filter(|d| !d.is_empty())) {
            body["description"] = about.trim().into();
            if c.has("description") {
                said.set("Description", text::short(about, 120));
            }
        }
        match channel {
            Some(id) => {
                let kind = self.app.store.channels.get(&id).map_or(0, |c| c.kind);
                body["entity_type"] = match kind {
                    channel_kind::GUILD_VOICE => 2.into(),
                    channel_kind::GUILD_STAGE_VOICE => 1.into(),
                    _ => return Err("an event's `channel` has to be a voice or stage channel. Give a `place` for one that is elsewhere.".into()),
                };
                body["channel_id"] = id.to_string().into();
                said.set("Location", text::channel_name(self.app, id));
            }
            None if place.is_empty() => return Err("say where it is: a voice or stage `channel`, or a `place`.".into()),
            None => {
                body["entity_type"] = 3.into();
                body["entity_metadata"] = json!({ "location": place });
                body["scheduled_end_time"] = iso(end.ok_or("an event with a `place` needs an `end`.")?).into();
                said.set("Location", text::short(place, 100));
            }
        }
        if let Some(uri) = cover {
            body["image"] = uri.into();
            said.set("Cover Image", text::short(c.text("file"), 120));
        }
        body["recurrence_rule"] = was.and_then(|e| e.recurrence.clone()).unwrap_or(Value::Null);
        Ok(body)
    }
}

fn emoji_name(s: &str) -> Result<String, String> {
    let s = s.trim().trim_matches(':');
    match (2..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        true => Ok(s.to_owned()),
        false => Err("an emoji's `name` has 2 to 32 letters, digits and underscores.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_moves_in_one_go_build_on_each_other() {
        let ids = |list: &[u64]| list.iter().map(|n| Id(*n)).collect::<Vec<_>>();
        let (texts, games) = ((None, 2), (Some(Ref::Known(Id(9))), 2));
        let mut order = Order::default();
        assert_eq!(order.put(texts, ids(&[1, 2, 3]), Id(3), Some(0)), (ids(&[3, 1, 2]), 0));
        // The server still has the old order; the first move counts anyway.
        assert_eq!(order.put(texts, ids(&[1, 2, 3]), Id(1), None), (ids(&[3, 2, 1]), 2));
        // Out of one category into another: gone from the first, whichever comes next.
        assert_eq!(order.put(games, ids(&[4, 5]), Id(3), Some(1)), (ids(&[4, 3, 5]), 1));
        assert_eq!(order.put(texts, ids(&[1, 2, 3]), Id(2), Some(7)), (ids(&[1, 2]), 1));
        // A list first looked at after something moved out of it.
        let mut order = Order::default();
        order.put(games, ids(&[4, 5]), Id(1), None);
        assert_eq!(order.put(texts, ids(&[1, 2, 3]), Id(3), Some(0)), (ids(&[3, 2]), 0));
    }
}
