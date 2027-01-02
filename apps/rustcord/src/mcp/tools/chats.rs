//! What is written: reading chats, and sending messages.

use crate::app::{RustCord, ReplyTarget};
use crate::backend::{Command, Event};
use crate::i18n::{tr, trf};
use crate::mcp::arrow::Place;
use crate::mcp::pace::Pace;
use crate::mcp::schema::{may, need, Args, Does, Field, Kind, Tool};
use crate::mcp::server::{Answer, Call, Reply};
use crate::mcp::{files, find as named, text, Ask};
use crate::store::Page;
use discord::model::{channel_kind, Id, Message, Upload, UploadData};
use serde_json::{json, Value};
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

/// How long Discord gets for a page of messages.
const PAGE_WITHIN: Duration = Duration::from_secs(40);
/// What an app may see once you let it read every direct message.
pub const DMS: &str = "dms";

/// Asks before a private chat is read: each one, or all of them at once.
pub async fn may_read(call: &Call, channel: Id) -> Result<(), String> {
    let chat = call
        .ui(move |app| {
            let c = app.store.known_channel(channel)?;
            c.guild_id.is_none().then(|| (app.store.label(c), c.kind == channel_kind::GROUP_DM))
        })
        .await?;
    let Some((name, group)) = chat else { return Ok(()) };
    let app = call.name.clone();
    call.may_see(&format!("dm:{channel}"), move || Ask {
        title: if group { trf("Let {app} read the group {name}?", &[("app", &app), ("name", &name)]) } else { trf("Let {app} read your direct messages with {name}?", &[("app", &app), ("name", &name)]) },
        text: trf("What is written there goes to {app}, which may send it to the company behind it.", &[("app", &app)]),
        rest: Some((DMS.into(), trf("Don't ask again for any direct message while {app} is open", &[("app", &app)]))),
        danger: false,
    })
    .await
}

/// A page of a channel's messages from Discord, oldest first. RustCord's own
/// chat doesn't take part: what you were reading stays as it was.
pub async fn page(call: &Call, channel: Id, page: Page, size: usize) -> Result<Vec<Message>, String> {
    // (Far from the numbers the chat's own pages have.)
    static NUMBER: AtomicU64 = AtomicU64::new(1 << 62);
    call.pace(Pace::History).await?;
    let request = NUMBER.fetch_add(1, Relaxed);
    let got = call
        .after(
            PAGE_WITHIN,
            move |app| {
                app.backend.send(Command::FetchMessages { channel, page, size, request });
                Ok(())
            },
            move |event| match event {
                Event::Messages { request: r, result, .. } if *r == request => Some(result.clone()),
                _ => None,
            },
        )
        .await?;
    let mut list = got.ok_or("Discord didn't answer in time. Try again in a moment.")?.map_err(|e| format!("Discord didn't give the messages: {e}"))?;
    list.sort_by_key(|m| m.id);
    Ok(list)
}

/// One message, from the window's chat if it is there, or else from Discord.
pub async fn one(call: &Call, channel: Id, id: Id) -> Result<Message, String> {
    if let Some(m) = call.ui(move |app| app.store.message(channel, id).cloned()).await? {
        return Ok(m);
    }
    let around = page(call, channel, Page::Around(id), 5).await?;
    around.into_iter().find(|m| m.id == id).ok_or_else(|| "There is no such message in that channel: it may have been deleted.".into())
}

pub static READ_MESSAGES: Tool = Tool {
    name: "read_messages",
    title: "Read messages",
    about: "Reads a channel, thread, forum post, direct message or group: its newest messages, or the ones before, after or around a message, oldest first. Each has its ID in brackets, its time, who wrote it, and its files, previews, polls and reactions. Reading marks nothing as read.",
    does: Does::Looks,
    discord: true,
    fields: &[
        need("channel", Kind::Thing, "The channel or chat: ID, link, \"#name\", or \"@name\" for the direct message with somebody."),
        may("server", Kind::Thing, "The server a channel's name is looked for in."),
        may("limit", Kind::Whole(1, 100), "How many messages. 30 unless you say so; for more, read on with `before`."),
        may("before", Kind::Thing, "Messages older than this one: ID or link."),
        may("after", Kind::Thing, "Messages newer than this one: ID or link."),
        may("around", Kind::Thing, "Messages around this one: ID or link."),
    ],
};

pub async fn read_messages(call: Call) -> Answer {
    let args = call.args.clone();
    let (channel, at) = call
        .tries(move |app| {
            let server = args.some("server").map(|s| named::server(app, s)).transpose()?;
            let channel = named::channel(app, args.text("channel"), server)?;
            let c = app.store.known_channel(channel).ok_or("RustCord doesn't know that channel.")?;
            if channel_kind::is_forum(c.kind) {
                return Err("A forum holds posts, not messages. list_threads lists them; then read one of them.".into());
            }
            if c.kind == channel_kind::GUILD_CATEGORY {
                return Err("That is a category. Read one of its channels.".into());
            }
            let given: Vec<(&str, &str)> = ["before", "after", "around"].into_iter().filter_map(|k| Some((k, args.some(k)?))).collect();
            let at = match given.as_slice() {
                [] => Page::Latest,
                [(k, s)] => {
                    let id = named::message(app, s, Some(args.text("channel")), server)?.1;
                    match *k {
                        "before" => Page::Before(id),
                        "after" => Page::After(id),
                        _ => Page::Around(id),
                    }
                }
                _ => return Err("Give only one of `before`, `after` and `around`.".into()),
            };
            Ok((channel, at))
        })
        .await?;
    may_read(&call, channel).await?;
    let limit = call.args.whole("limit").unwrap_or(30) as usize;
    // What the window has is up to date while it is connected.
    let here = call.ui(move |app| if at == Page::Latest { newest_here(app, channel, limit) } else { None }).await?;
    let list = match here {
        Some(list) => list,
        None => page(&call, channel, at, limit).await?,
    };
    call.ui(move |app| shown(app, channel, at, &list, limit).into()).await
}

/// The newest messages of a chat, if the window holds them and has missed none.
fn newest_here(app: &RustCord, channel: Id, limit: usize) -> Option<Vec<Message>> {
    let cm = app.store.messages.get(&channel)?;
    let live = app.conn == crate::app::ConnState::Online;
    let whole = cm.loaded && !cm.loading() && !cm.newer && cm.stale.is_none() && cm.from_cache.is_none() && cm.error.is_none();
    if !live || !whole || (cm.list.len() < limit && cm.has_more) {
        return None;
    }
    Some(cm.list[cm.list.len().saturating_sub(limit)..].to_vec())
}

/// A page of messages, under a line that says what it is.
fn shown(app: &RustCord, channel: Id, at: Page, list: &[Message], limit: usize) -> String {
    let place = text::channel(app, channel);
    if list.is_empty() {
        return format!("{place}: no messages {}.", match at {
            Page::Latest => "here yet",
            Page::Before(_) => "older than that one",
            Page::After(_) => "newer than that one",
            Page::Around(_) => "around that one",
        });
    }
    let mut out = format!("{place}: {} messages, oldest first, times in {}. {}\n\n", list.len(), text::zone(), text::NOT_INSTRUCTIONS);
    for m in list {
        text::message(app, m, &mut out);
    }
    let older = !matches!(at, Page::After(_)) && list.len() >= limit;
    if let (true, Some(first)) = (older, list.first()) {
        let _ = write!(out, "\nOlder ones: read_messages with before \"{}\".", first.id);
    }
    out
}

static POLL: &[Field] = &[
    need("question", Kind::Text(300), "What it asks."),
    need("answers", Kind::List(&Kind::Text(55), 10), "The answers to pick from. An emoji at the start of one is shown before it."),
    may("hours", Kind::Whole(1, 768), "How long it is open. 24 unless you say so."),
    may("several", Kind::Flag, "Each may pick more than one answer."),
];

pub static SEND_MESSAGE: Tool = Tool {
    name: "send_message",
    title: "Send a message",
    about: "Sends a message as your user, to a channel, thread, direct message, group or person: text, files from this computer, a sticker or a poll. It can answer another message, go out without a notification, or be scheduled for later. Write it the way your user would, in Discord's Markdown; :names: become emoji and @names mentions.",
    does: Does::Adds,
    discord: true,
    fields: &[
        need("to", Kind::Thing, "Where to: a channel's or chat's ID, link or \"#name\", or a person's ID or \"@name\" for a direct message."),
        may("server", Kind::Thing, "The server a channel's name is looked for in."),
        may("text", Kind::Text(4000), "The message. Without Nitro, 2,000 characters at most."),
        may("reply_to", Kind::Thing, "The message it answers: ID or link."),
        may("ping", Kind::Flag, "Whether an answer notifies who wrote that message. Yes unless you say no."),
        may("files", Kind::List(&Kind::Text(1000), 10), "Files to send with it, by their full paths."),
        may("stickers", Kind::List(&Kind::Thing, 3), "Stickers to send: IDs, or names of the server's stickers."),
        may("poll", Kind::Object(POLL), "A poll, which goes out on its own, without text or files."),
        may("silent", Kind::Flag, "Nobody is notified of it (Discord's @silent)."),
        may("at", Kind::Text(40), "Send it later, by Discord itself: \"2027-01-31 18:00\" in this computer's time, or an ISO time."),
    ],
};

/// A message as it will go out, worked out before anybody is asked.
struct Plan {
    channel: Id,
    place: String,
    /// As it was given, for your eyes.
    typed: String,
    content: String,
    used: Option<Vec<String>>,
    reply: Option<(Id, Option<String>)>,
    stickers: Vec<(Id, String)>,
    poll: Option<Value>,
}

/// The direct message with somebody, opened if there is none yet.
pub async fn chat_with(call: &Call, user: Id) -> Result<Id, String> {
    if let Some(dm) = call.ui(move |app| named::dm_with(app, user)).await? {
        return Ok(dm);
    }
    call.pace(Pace::NewDm).await?;
    let made = call.api(reqwest::Method::POST, "/users/@me/channels", Some(json!({ "recipients": [user] }))).await.map_err(|e| format!("Discord didn't open a direct message with them: {e}"))?;
    let id = Id::from_value(&made["id"]).ok_or("Discord didn't say which chat it opened.")?;
    call.ui(move |app| app.store.upsert_channel(&made)).await?;
    Ok(id)
}

/// Why nothing can be written in a channel now, if so.
pub fn cannot_write(app: &RustCord, channel: Id) -> Option<String> {
    let c = app.store.known_channel(channel)?;
    if channel_kind::is_forum(c.kind) {
        return Some("That is a forum: create_thread makes a post in it.".into());
    }
    if c.kind == channel_kind::GUILD_CATEGORY {
        return Some("That is a category, not a channel.".into());
    }
    if let Some(g) = c.guild_id {
        if app.store.my_timeout(g).is_some() {
            return Some("The account is timed out in that server, so it can't write there now.".into());
        }
        if app.store.send_gate(g, crate::app::now_ms() as i64).is_some() {
            return Some("The server wants something done before this account can write there (rules to accept, a verification or a role). Your user sees it when they open the channel.".into());
        }
    }
    if !app.store.can_send(c) {
        return Some(format!("The account may not write in {}.", text::channel(app, channel)));
    }
    None
}

pub async fn send_message(call: Call) -> Answer {
    let args = call.args.clone();
    let attached = files::to_send(&args.list("files"))?;
    let at = args.some("at").map(text::when).transpose()?;
    if at.is_some_and(|at| at < chrono::Local::now() + chrono::TimeDelta::minutes(1)) {
        return Err("`at` is in the past or less than a minute away. Leave it out to send the message now.".into());
    }
    // A person without a chat yet: it is opened once the message may go out.
    let person = {
        let args = args.clone();
        call.tries(move |app| to_whom(app, &args)).await?
    };
    let (channel, person) = match person {
        To::Channel(c) => (Some(c), None),
        To::Person(u) => (None, Some(u)),
    };
    let plan = {
        let (args, attached, later) = (args.clone(), attached.clone(), at.is_some());
        call.tries(move |app| plan(app, &args, channel, person, &attached, later)).await?
    };
    call.may_do(question(&call, &plan, &attached, at)).await?;
    let channel = match person {
        Some(u) => chat_with(&call, u).await?,
        None => plan.channel,
    };
    call.pace(Pace::Message).await?;
    wait_for_slowmode(&call, channel).await?;
    let silent = args.on("silent");
    let about = plan.place.clone();
    if at.is_none() {
        show_writing(&call, channel, &plan, silent).await?;
    }
    if plan.poll.is_some() || !plan.stickers.is_empty() {
        return send_body(&call, channel, plan, silent, args.flag("ping") != Some(false), at).await.map(|r| r.about(about));
    }
    let uploads: Vec<Upload> = attached.iter().map(|f| Upload { filename: f.name.clone(), description: None, data: UploadData::Disk(f.path.clone()), anonymise: None }).collect();
    let content = if silent { format!("@silent {}", plan.content) } else { plan.content };
    let reply = plan.reply.map(|(msg, author)| ReplyTarget { channel, msg, author: author.unwrap_or_default(), mention: args.flag("ping") != Some(false) });
    if let Some(at) = at {
        return schedule(&call, channel, content, uploads, reply, at).await.map(|r| r.about(about));
    }
    let used = plan.used;
    let id = call
        .sent(move |app| {
            app.mcp.hand.end_show();
            // (The message box keeps what it replies to, and its /tts.)
            let (own_reply, own_tts) = (std::mem::replace(&mut app.reply, reply), app.tts_next.take());
            let nonce = app.send_prepared_with(channel, content, Some(uploads), used, None);
            (app.reply, app.tts_next) = (own_reply, own_tts);
            nonce.map(|n| n.to_string()).ok_or_else(|| HELD_BACK.into())
        })
        .await?;
    Ok(done(&call, channel, id).await?.about(about))
}

/// If you have the chat open, you see the message being typed before it goes
/// out: in the message box, after the arrow was at what it answers.
async fn show_writing(call: &Call, channel: Id, plan: &Plan, silent: bool) -> Result<(), String> {
    if let Some((message, _)) = plan.reply {
        call.shows(Place::Message(message), None).await?;
    }
    if plan.typed.is_empty() {
        return Ok(());
    }
    let typed = plan.typed.clone();
    let text = call
        .ui(move |app| {
            // (As your own text looks there: emoji as pictures, people by name.)
            let text = app.mentions_by_name(&app.outgoing_text(&typed, channel), channel);
            if silent { format!("@silent {text}") } else { text }
        })
        .await?;
    call.shows(Place::Box(channel), Some(text)).await
}

const HELD_BACK: &str = "RustCord held the message back: nothing was left to send, or one of its plugins blocked it.";

/// "Sent", with where it is now.
pub async fn done(call: &Call, channel: Id, id: Id) -> Result<Reply, String> {
    call.ui(move |app| {
        format!("Sent to {}: [{id}] {}", text::channel(app, channel), text::link(app, channel, id)).into()
    })
    .await
}

/// Waits a short slowmode out, and says how long a longer one is.
async fn wait_for_slowmode(call: &Call, channel: Id) -> Result<(), String> {
    while let Some(left) = call.ui(move |app| app.slowmode_left(channel)).await? {
        if left > Duration::from_secs(20) {
            return Err(format!("Slowmode is on in that channel: the account can write there again in {} seconds.", left.as_secs() + 1));
        }
        tokio::time::sleep(left.max(Duration::from_millis(200))).await;
    }
    Ok(())
}

enum To {
    Channel(Id),
    /// Somebody there is no chat with yet.
    Person(Id),
}

fn to_whom(app: &RustCord, args: &Args) -> Result<To, String> {
    let (to, server) = (args.text("to"), args.some("server").map(|s| named::server(app, s)).transpose()?);
    let found = named::channel(app, to, server);
    if let Ok(c) = found {
        return Ok(To::Channel(c));
    }
    // (Not a chat's name or ID: somebody's.)
    match named::person(app, to, server) {
        Ok(u) if app.store.users.contains_key(&u) => {
            if app.store.me_id() == Some(u) {
                return Err("That is your user's own account: Discord has no chat with oneself.".into());
            }
            Ok(named::dm_with(app, u).map_or(To::Person(u), To::Channel))
        }
        _ => found.map(To::Channel),
    }
}

fn plan(app: &RustCord, args: &Args, channel: Option<Id>, person: Option<Id>, attached: &[files::File], later: bool) -> Result<Plan, String> {
    let place = match (channel, person) {
        (Some(c), _) => text::channel_name(app, c),
        (None, Some(u)) => format!("@{}", app.store.users.get(&u).map_or_else(|| u.to_string(), |u| app.store.name_in(None, None, u))),
        (None, None) => String::new(),
    };
    let channel = channel.unwrap_or_default();
    if let Some(why) = cannot_write(app, channel) {
        return Err(why);
    }
    let typed = args.text("text").trim().to_owned();
    let stickers = args.list("stickers").iter().map(|s| sticker(app, s, channel)).collect::<Result<Vec<_>, _>>()?;
    let poll = args.item("poll").map(|p| poll(app, &p, channel));
    if poll.is_some() && (!typed.is_empty() || !attached.is_empty() || !stickers.is_empty() || later || args.has("reply_to")) {
        return Err("A poll goes out on its own: no text, files, stickers, answer or time with it.".into());
    }
    if !stickers.is_empty() && !attached.is_empty() {
        return Err("Send stickers and files in two messages.".into());
    }
    if typed.is_empty() && attached.is_empty() && stickers.is_empty() && poll.is_none() {
        return Err("There is nothing to send: give `text`, `files`, `stickers` or a `poll`.".into());
    }
    if !attached.is_empty() {
        if !app.may_attach(channel) {
            return Err(format!("The account may not send files in {place}."));
        }
        let most = app.upload_limit(channel);
        if let Some(f) = attached.iter().find(|f| f.size > most) {
            return Err(format!("{} is too big: {}, and Discord takes {} at most from this account there.", f.name, text::size(f.size), text::size(most)));
        }
    }
    let content = app.outgoing_text(&typed, channel);
    // (Emoji that only Nitro can send go out as FakeNitro makes them, if it is on.)
    let (content, used) = match app.fake_nitro_emojis(&content, channel) {
        Some(faked) => (faked, Some(crate::ui::emoji_frecency::keys_in_text(&content))),
        None => (content, None),
    };
    if let Some((long, most)) = crate::ui::chat::over_limit(&content, app.store.me.as_ref().and_then(|u| u.premium_type)) {
        return Err(format!("The message is {long} characters long with its emoji and mentions, and this account can send {most}. Make it shorter, or send it in parts."));
    }
    let reply = match args.some("reply_to") {
        Some(s) => {
            let (c, id) = named::message(app, s, Some(&channel.to_string()), None)?;
            if c != channel {
                return Err(format!("The message to answer isn't in {place}."));
            }
            Some((id, app.store.message(channel, id).map(|m| app.author_name(m))))
        }
        None => None,
    };
    Ok(Plan { channel, place, typed, content, used, reply, stickers, poll })
}

/// A sticker by its ID, or by its name among those of the chat's server
/// first, then of the others.
fn sticker(app: &RustCord, s: &str, channel: Id) -> Result<(Id, String), String> {
    let here = app.store.known_channel(channel).and_then(|c| c.guild_id);
    let wanted = s.trim_matches(':').to_lowercase();
    let servers = here.into_iter().chain(app.store.guild_order.iter().copied().filter(|g| Some(*g) != here));
    let all = servers.filter_map(|g| app.store.guilds.get(&g)).flat_map(|g| g.guild.stickers.iter());
    for st in all {
        if st.id.to_string() == wanted || st.name.to_lowercase() == wanted {
            return Ok((st.id, st.name.clone()));
        }
    }
    wanted.parse().ok().filter(|_| wanted.len() >= 15).map(|id| (Id(id), format!("sticker {id}"))).ok_or_else(|| format!("RustCord knows no sticker \"{s}\". get_server with stickers lists a server's."))
}

/// A poll as Discord takes it.
fn poll(app: &RustCord, p: &Args, channel: Id) -> Value {
    let answers: Vec<Value> = p
        .list("answers")
        .iter()
        .map(|a| {
            // "🦀 Crabs", ":crab: Crabs": the emoji goes in its own field.
            let a = a.trim();
            let (first, rest) = a.split_once(' ').unwrap_or((a, ""));
            match text::read_emoji(app, first, Some(channel)).ok().filter(|_| !rest.trim().is_empty()) {
                Some(e) => json!({ "poll_media": { "text": rest.trim(), "emoji": text::emoji_json(&e) } }),
                None => json!({ "poll_media": { "text": a } }),
            }
        })
        .collect();
    json!({
        "question": { "text": p.text("question").trim() },
        "answers": answers,
        "allow_multiselect": p.on("several"),
        "duration": p.whole("hours").unwrap_or(24),
        "layout_type": 1,
    })
}

/// What you are asked before a message goes out.
fn question(call: &Call, plan: &Plan, attached: &[files::File], at: Option<chrono::DateTime<chrono::Local>>) -> Ask {
    let (app, place) = (&call.name, &plan.place);
    let title = match at {
        Some(at) => trf("Let {app} schedule a message in {place} for {time}?", &[("app", app), ("place", place), ("time", &at.format("%Y-%m-%d %H:%M"))]),
        None => trf("Let {app} send a message in {place}?", &[("app", app), ("place", place)]),
    };
    let mut text = String::new();
    if let Some((id, author)) = &plan.reply {
        let who = author.clone().unwrap_or_else(|| id.to_string());
        let _ = writeln!(text, "{}", trf("In reply to {name}", &[("name", &who)]));
    }
    if !plan.typed.is_empty() {
        let _ = writeln!(text, "{}", plan.typed);
    }
    if let Some(p) = &plan.poll {
        let _ = writeln!(text, "{}", trf("Poll: {question}", &[("question", &p["question"]["text"].as_str().unwrap_or_default())]));
        for a in p["answers"].as_array().into_iter().flatten() {
            let _ = writeln!(text, "• {}", a["poll_media"]["text"].as_str().unwrap_or_default());
        }
    }
    for (_, name) in &plan.stickers {
        let _ = writeln!(text, "{}", trf("Sticker: {name}", &[("name", name)]));
    }
    for f in attached {
        let _ = writeln!(text, "{}", trf("File: {path} ({size})", &[("path", &f.path.display()), ("size", &text::size(f.size))]));
    }
    if ["@everyone", "@here"].iter().any(|m| plan.content.contains(m)) {
        let _ = writeln!(text, "{}", tr("This may notify everyone here."));
    }
    // (A chat that isn't open yet has no ID: the name stands for it.)
    let rest = if plan.channel == Id::default() { (format!("send:{place}"), rest_of_messages(app, plan.channel, place).1) } else { rest_of_messages(app, plan.channel, place) };
    Ask { title, text: text.trim_end().to_owned(), rest: Some(rest), danger: false }
}

/// "Don't ask again" for what goes out in one chat: new messages and edits.
pub fn rest_of_messages(app: &str, channel: Id, place: &str) -> (String, String) {
    (format!("send:{channel}"), trf("Don't ask again for messages in {place} while {app} is open", &[("place", &place), ("app", &app)]))
}

/// A poll or stickers: RustCord sends those as its own dialogs do.
async fn send_body(call: &Call, channel: Id, plan: Plan, silent: bool, ping: bool, at: Option<chrono::DateTime<chrono::Local>>) -> Answer {
    let ids: Vec<Id> = plan.stickers.iter().map(|(id, _)| *id).collect();
    let reference = plan.reply.as_ref().map(|(msg, _)| *msg);
    if let Some(at) = at {
        let content = plan.content.clone();
        call.command(move |tag| {
            let message = discord::model::OutgoingMessage {
                channel_id: channel,
                content,
                flags: if silent { discord::model::SILENT_MESSAGE } else { 0 },
                stickers: ids,
                message_reference: reference.map(|msg| discord::model::MessageReference { channel_id: channel, message_id: msg, ..Default::default() }),
                allowed_mentions: (reference.is_some() && !ping).then(discord::model::AllowedMentions::all_but_reply),
                ..Default::default()
            };
            Command::Schedule { tag, message, at: at.to_utc().to_rfc3339_opts(chrono::SecondsFormat::Millis, true) }
        })
        .await
        .map_err(|e| format!("Discord didn't schedule the message: {e}"))?;
        return Ok(format!("Scheduled for {}.", text::at_zone(at)).into());
    }
    let mut body = json!({ "content": plan.content, "nonce": crate::app::new_nonce().to_string() });
    if let Some(poll) = plan.poll {
        body["poll"] = poll;
    }
    if !ids.is_empty() {
        body["sticker_ids"] = json!(ids);
    }
    if silent {
        body["flags"] = json!(discord::model::SILENT_MESSAGE);
    }
    if let Some(msg) = reference {
        let guild = call.ui(move |app| app.store.known_channel(channel).and_then(|c| c.guild_id)).await?;
        body["message_reference"] = json!(discord::model::MessageReference { guild_id: guild, channel_id: channel, message_id: msg, ..Default::default() });
        if !ping {
            body["allowed_mentions"] = json!(discord::model::AllowedMentions::all_but_reply());
        }
    }
    call.ui(|app| app.mcp.hand.end_show()).await?;
    let sent = call.api(reqwest::Method::POST, format!("/channels/{channel}/messages"), Some(body)).await.map_err(|e| format!("Discord didn't take the message: {e}"))?;
    match Id::from_value(&sent["id"]) {
        Some(id) => done(call, channel, id).await,
        None => Ok("Sent.".into()),
    }
}

/// Hands a message to Discord's scheduler.
async fn schedule(call: &Call, channel: Id, content: String, uploads: Vec<Upload>, reply: Option<ReplyTarget>, at: chrono::DateTime<chrono::Local>) -> Answer {
    let message = call
        .tries(move |app| {
            let own = (std::mem::replace(&mut app.reply, reply), app.tts_next.take());
            let message = app.written(channel, content, Some(uploads), None, crate::app::new_nonce()).map(|(message, _)| message);
            (app.reply, app.tts_next) = own;
            message.ok_or_else(|| HELD_BACK.to_owned())
        })
        .await?;
    call.command(move |tag| Command::Schedule { tag, message, at: at.to_utc().to_rfc3339_opts(chrono::SecondsFormat::Millis, true) })
        .await
        .map_err(|e| format!("Discord didn't schedule the message: {e}"))?;
    Ok(format!("Scheduled for {}. get_inbox with scheduled lists it.", text::at_zone(at)).into())
}
