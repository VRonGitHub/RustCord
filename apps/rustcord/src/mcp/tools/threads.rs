//! Threads and forum posts.

use super::chats::{done, one};
use crate::app::RustCord;
use crate::backend::Command;
use crate::i18n::{tr, trf};
use crate::mcp::arrow::Place;
use crate::mcp::pace::Pace;
use crate::mcp::schema::{may, need, Args, Does, Kind, Tool};
use crate::mcp::server::{Answer, Call, Reply};
use crate::mcp::{files, find as named, text, Ask};
use discord::http::url_encode;
use discord::model::{channel_kind, Channel, ForumTag, Id, Message, Upload, UploadData};
use reqwest::Method;
use serde_json::{json, Value};
use std::fmt::Write;

/// How many posts Discord lists at a time.
const PAGE: usize = 25;
/// How many tags a post may have.
const MOST_TAGS: usize = 5;

pub static LIST_THREADS: Tool = Tool {
    name: "list_threads",
    title: "List threads and posts",
    about: "The threads of a channel or the posts of a forum, those with the latest messages first: open ones and closed ones, with their IDs, tags and first messages. 25 a page. Can look for a name. Read one with read_messages.",
    does: Does::Looks,
    discord: true,
    fields: &[
        need("channel", Kind::Thing, "The channel or forum: ID, link or name."),
        may("server", Kind::Thing, "The server a name is looked for in."),
        may("name", Kind::Text(100), "Only those with this in their name."),
        may("tags", Kind::List(&Kind::Thing, 20), "A forum's posts with one of these tags: names or IDs."),
        may("closed", Kind::Flag, "Only closed (archived) ones, or (false) only open ones. Both unless you say so."),
        may("page", Kind::Whole(1, 100), "Which page."),
    ],
};

/// A forum's tag, by name or ID.
fn tag<'a>(forum: &'a Channel, s: &str) -> Result<&'a ForumTag, String> {
    let wanted = s.trim().trim_matches(['#', '"']).to_lowercase();
    let found = forum.available_tags.iter().find(|t| t.id.to_string() == wanted || t.name.to_lowercase() == wanted);
    found.ok_or_else(|| match forum.available_tags.as_slice() {
        [] => "That forum has no tags.".into(),
        all => format!("The forum has no tag \"{s}\". There are: {}.", all.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ")),
    })
}

fn ids(tags: &[Id]) -> String {
    tags.iter().map(Id::to_string).collect::<Vec<_>>().join(",")
}

pub async fn list_threads(call: Call) -> Answer {
    let args = call.args.clone();
    let (channel, forum, tags) = call
        .tries(move |app| {
            let server = args.some("server").map(|s| named::server(app, s)).transpose()?;
            let channel = named::channel(app, args.text("channel"), server)?;
            let c = app.store.known_channel(channel).ok_or("RustCord doesn't know that channel.")?;
            if c.guild_id.is_none() {
                return Err("Direct messages and groups have no threads.".into());
            }
            if channel_kind::is_thread(c.kind) {
                return Err("That is a thread itself: read_messages reads it.".into());
            }
            let tags = args.list("tags").iter().map(|t| tag(c, t).map(|t| t.id)).collect::<Result<Vec<Id>, _>>()?;
            Ok((channel, channel_kind::is_forum(c.kind), tags))
        })
        .await?;
    let offset = (call.args.whole("page").unwrap_or(1) as usize - 1) * PAGE;
    let of_tags = if tags.is_empty() { String::new() } else { format!("&tag={}", ids(&tags)) };
    let mut lists = Vec::new();
    if let Some(name) = call.args.some("name") {
        lists.push((None, format!("/channels/{channel}/threads/search?name={}&tag_setting=match_some{of_tags}", url_encode(name.trim()))));
    } else {
        // (As RustCord's own list asks: open and closed ones each on their own.)
        for closed in [false, true] {
            if call.args.flag("closed").is_none_or(|only| only == closed) {
                lists.push((Some(closed), format!("/channels/{channel}/threads/search?archived={closed}&sort_by=last_message_time&sort_order=desc&limit={PAGE}&tag_setting=match_some&offset={offset}{of_tags}")));
            }
        }
    }
    let mut out = call.ui(move |app| format!("{} of {}. Times in {}. {}\n", if forum { "Posts" } else { "Threads" }, text::channel(app, channel), text::zone(), text::NOT_INSTRUCTIONS)).await?;
    for (closed, path) in lists {
        call.pace_all(Pace::History).await?;
        let v = call.get(path).await.map_err(|e| format!("Discord didn't list them: {e}"))?;
        let list = call.ui(move |app| listed(app, &v)).await?;
        let title = match closed {
            Some(true) => "Closed",
            Some(false) => "Open",
            None => "With that in their name",
        };
        let _ = write!(out, "\n{title}:\n{}", if list.is_empty() { "- none\n" } else { &list });
    }
    Ok(out.into())
}

/// Discord's answer about threads, kept and told.
fn listed(app: &mut RustCord, v: &Value) -> String {
    let firsts: Vec<Message> = v["first_messages"].as_array().into_iter().flatten().filter_map(discord::model::read).collect();
    let mut out = String::new();
    for t in v["threads"].as_array().into_iter().flatten() {
        app.store.upsert_channel(t);
        let Some(c) = Id::from_value(&t["id"]).and_then(|id| app.store.known_channel(id)) else { continue };
        let _ = write!(out, "- {} ({})", text::channel_name(app, c.id), c.id);
        if let Some(owner) = c.owner_id {
            let _ = write!(out, ", by {}", app.store.users.get(&owner).map_or_else(|| owner.to_string(), |u| app.store.name_in(c.guild_id, None, u)));
        }
        if let Some(n) = c.message_count {
            let _ = write!(out, ", {n} messages");
        }
        let _ = write!(out, ", last one {}", text::made(c.last_message_id.unwrap_or(c.id)));
        let forum = c.parent_id.and_then(|p| app.store.known_channel(p));
        let tags: Vec<&str> = c.applied_tags.iter().filter_map(|t| forum?.available_tags.iter().find(|x| x.id == *t)).map(|t| t.name.as_str()).collect();
        if !tags.is_empty() {
            let _ = write!(out, ", tags: {}", tags.join(", "));
        }
        for (mark, on) in [("pinned", c.flags & Channel::FLAG_PINNED != 0), ("locked", c.locked()), ("private", c.kind == channel_kind::PRIVATE_THREAD), ("something new", app.store.is_unread(c.id))] {
            if on {
                let _ = write!(out, ", {mark}");
            }
        }
        out.push('\n');
        if let Some(first) = firsts.iter().find(|m| m.channel_id == c.id) {
            let _ = writeln!(out, "    {}", text::message_short(app, first, 200));
        }
    }
    if v["has_more"] == true {
        out.push_str("- and more: see the next page\n");
    }
    out
}

pub static CREATE_THREAD: Tool = Tool {
    name: "create_thread",
    title: "Start a thread or post",
    about: "Makes a post in a forum, or a thread in a channel: one of its own, or from a message that is there. The text becomes its first message.",
    does: Does::Adds,
    discord: true,
    fields: &[
        need("channel", Kind::Thing, "The channel or forum: ID, link or name."),
        may("server", Kind::Thing, "The server a name is looked for in."),
        need("name", Kind::Text(100), "Its name, or the post's title."),
        may("text", Kind::Text(4000), "Its first message. A post needs one (or files)."),
        may("message", Kind::Thing, "Start the thread from this message: ID or link."),
        may("files", Kind::List(&Kind::Text(1000), 10), "Files for the first message, by their full paths."),
        may("tags", Kind::List(&Kind::Thing, 5), "A post's tags: names or IDs. Some forums need one."),
        may("private", Kind::Flag, "Only people who are invited and moderators can see the thread."),
        may("hide_after", Kind::OneOf(&["1 hour", "24 hours", "3 days", "1 week"]), "When it leaves the channel list if nobody writes."),
    ],
};

/// Discord's choices for when a thread leaves the channel list, in minutes.
fn minutes(hide_after: &str) -> Option<u32> {
    match hide_after {
        "1 hour" => Some(60),
        "24 hours" => Some(1440),
        "3 days" => Some(4320),
        "1 week" => Some(10080),
        _ => None,
    }
}

/// What a new thread will be, worked out before anybody is asked.
struct New {
    channel: Id,
    forum: bool,
    place: String,
    name: String,
    content: String,
    kind: u8,
    hide_after: u32,
    tags: Vec<Id>,
    from: Option<Id>,
}

fn new_thread(app: &RustCord, args: &Args, attached: &[files::File]) -> Result<New, String> {
    let server = args.some("server").map(|s| named::server(app, s)).transpose()?;
    let channel = named::channel(app, args.text("channel"), server)?;
    let c = app.store.known_channel(channel).ok_or("RustCord doesn't know that channel.")?;
    if c.guild_id.is_none() || !(channel_kind::is_forum(c.kind) || matches!(c.kind, channel_kind::GUILD_TEXT | channel_kind::GUILD_ANNOUNCEMENT)) {
        return Err("There are no threads in that kind of channel. Give a text channel, an announcement channel or a forum.".into());
    }
    const CREATE_PUBLIC: u64 = 1 << 35;
    const CREATE_PRIVATE: u64 = 1 << 36;
    let forum = channel_kind::is_forum(c.kind);
    let private = args.on("private");
    if private && (c.kind != channel_kind::GUILD_TEXT || args.has("message")) {
        return Err("Only a thread of its own in a text channel can be private.".into());
    }
    let may = app.store.channel_perms(c).unwrap_or(u64::MAX);
    let needed = if forum { discord::model::permissions::SEND_MESSAGES } else if private { CREATE_PRIVATE } else { CREATE_PUBLIC };
    if may & needed == 0 {
        return Err(format!("The account may not do that in {}.", text::channel(app, channel)));
    }
    let typed = args.text("text").trim();
    if forum && typed.is_empty() && attached.is_empty() {
        return Err("A post needs a `text` (or `files`).".into());
    }
    let most = app.upload_limit(channel);
    if let Some(f) = attached.iter().find(|f| f.size > most) {
        return Err(format!("{} is too big: {}, and Discord takes {} at most.", f.name, text::size(f.size), text::size(most)));
    }
    let tags = args.list("tags").iter().map(|t| tag(c, t).map(|t| t.id)).collect::<Result<Vec<Id>, _>>()?;
    if forum && c.flags & Channel::FLAG_REQUIRE_TAG != 0 && tags.is_empty() {
        return Err(format!("Posts there need a tag. There are: {}.", c.available_tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ")));
    }
    let content = app.outgoing_text(typed, channel);
    if let Some((long, most)) = crate::ui::chat::over_limit(&content, app.store.me.as_ref().and_then(|u| u.premium_type)) {
        return Err(format!("The text is {long} characters long with its emoji and mentions, and this account can send {most}."));
    }
    let from = match args.some("message") {
        Some(m) => {
            let (of, id) = named::message(app, m, Some(&channel.to_string()), None)?;
            if of != channel {
                return Err("That message isn't in that channel.".into());
            }
            Some(id)
        }
        None => None,
    };
    Ok(New {
        channel,
        forum,
        place: text::channel_name(app, channel),
        name: args.text("name").trim().to_owned(),
        content,
        kind: match c.kind {
            _ if private => channel_kind::PRIVATE_THREAD,
            channel_kind::GUILD_ANNOUNCEMENT => channel_kind::ANNOUNCEMENT_THREAD,
            _ => channel_kind::PUBLIC_THREAD,
        },
        hide_after: minutes(args.text("hide_after")).or(c.default_auto_archive_duration).unwrap_or(4320),
        tags,
        from,
    })
}

pub async fn create_thread(call: Call) -> Answer {
    let attached = files::to_send(&call.args.list("files"))?;
    let new = {
        let (args, attached) = (call.args.clone(), attached.clone());
        call.tries(move |app| new_thread(app, &args, &attached)).await?
    };
    if new.name.is_empty() {
        return Err("`name` is empty.".into());
    }
    let mut words = new.name.clone();
    for more in [call.args.text("text").trim().to_owned()].into_iter().chain(attached.iter().map(|f| trf("File: {path} ({size})", &[("path", &f.path.display()), ("size", &text::size(f.size))]))).filter(|s| !s.is_empty()) {
        let _ = write!(words, "\n\n{more}");
    }
    let title = if new.forum { "Let {app} make a post in {place}?" } else { "Let {app} start a thread in {place}?" };
    let ask = Ask { title: trf(title, &[("app", &call.name), ("place", &new.place)]), text: words, rest: None, danger: false };
    call.may_do(ask).await?;
    call.pace(Pace::Message).await?;
    let mut uploads: Vec<Upload> = attached.iter().map(|f| Upload { filename: f.name.clone(), description: None, data: UploadData::Disk(f.path.clone()), anonymise: None }).collect();
    let channel = new.channel;
    let failed = |e: String| format!("Discord didn't make it: {e}");
    if new.forum {
        let (words, flags) = discord::model::message_text(&new.content);
        let mut message = json!({ "content": words });
        if flags != 0 {
            message["flags"] = flags.into();
        }
        if !uploads.is_empty() {
            uploads = call
                .ui(move |app| {
                    app.rencord.name_uploads(&mut uploads);
                    uploads
                })
                .await?;
            message["attachments"] = call.command(move |tag| Command::StoreFiles { tag, channel, uploads }).await.map_err(|e| format!("The files didn't get to Discord: {e}"))?;
        }
        let body = json!({
            "name": new.name,
            "auto_archive_duration": new.hide_after,
            "applied_tags": new.tags.iter().map(Id::to_string).collect::<Vec<_>>(),
            "message": message,
        });
        let made = call.api(Method::POST, format!("/channels/{channel}/threads?use_nested_fields=true"), Some(body)).await.map_err(failed)?;
        let id = Id::from_value(&made["id"]).ok_or("Discord didn't say which post it made. Look at the forum.")?;
        call.ui(move |app| app.store.upsert_channel(&made)).await?;
        return Ok(Reply::from(format!("Posted: {}", call.ui(move |app| text::channel(app, id)).await?)).about(new.place));
    }
    if let Some(from) = new.from {
        one(&call, channel, from).await?;
    }
    let path = match new.from {
        Some(message) => format!("/channels/{channel}/messages/{message}/threads"),
        None => format!("/channels/{channel}/threads"),
    };
    let body = json!({
        "name": new.name,
        "type": new.kind,
        "auto_archive_duration": new.hide_after,
        "location": if new.from.is_some() { "Message" } else { "Plus Button" },
    });
    let made = call.api(Method::POST, path, Some(body)).await.map_err(failed)?;
    let id = Id::from_value(&made["id"]).ok_or("Discord didn't say which thread it made. Look at the channel.")?;
    call.ui(move |app| app.store.upsert_channel(&made)).await?;
    let said = format!("Made the thread {}.", call.ui(move |app| text::channel(app, id)).await?);
    if new.content.is_empty() && uploads.is_empty() {
        return Ok(Reply::from(said).about(new.place));
    }
    let content = new.content;
    let first = call.sent(move |app| app.send_prepared_with(id, content, Some(uploads), None, None).map(|n| n.to_string()).ok_or_else(|| "RustCord held its first message back.".into())).await;
    match first {
        Ok(message) => Ok(Reply::from(format!("{said} {}", done(&call, id, message).await?.text)).about(new.place)),
        Err(e) => Ok(Reply::from(format!("{said} Its first message didn't go out: {e}")).about(new.place)),
    }
}

pub static MANAGE_THREAD: Tool = Tool {
    name: "manage_thread",
    title: "Change a thread or post",
    about: "Joins or leaves a thread or forum post, closes, reopens, locks or unlocks it, renames it, changes a post's tags, pins a post in its forum, sets slowmode, adds or removes people, or deletes it.",
    does: Does::Sets,
    discord: true,
    fields: &[
        need("thread", Kind::Thing, "The thread or post: ID, link or name."),
        need("action", Kind::OneOf(&["join", "leave", "close", "reopen", "lock", "unlock", "rename", "tags", "pin", "unpin", "slowmode", "add_people", "remove_people", "delete"]), "`close` hides it until somebody writes; `lock` lets only moderators reopen it. `delete` can't be undone."),
        may("name", Kind::Text(100), "The new name, for `rename`."),
        may("tags", Kind::List(&Kind::Thing, 5), "All the tags the post is to have, for `tags`."),
        may("people", Kind::List(&Kind::Thing, 20), "Whom to add or remove: IDs or names."),
        may("seconds", Kind::Whole(0, 21_600), "How long everybody waits between messages, for `slowmode`. 0 turns it off."),
    ],
};

pub async fn manage_thread(call: Call) -> Answer {
    let args = call.args.clone();
    let (c, place, people, tags) = call
        .tries(move |app| {
            let id = named::channel(app, args.text("thread"), None)?;
            let c = app.store.known_channel(id).filter(|c| channel_kind::is_thread(c.kind)).ok_or("That isn't a thread or post. edit_server changes channels.")?;
            let people = args.list("people").iter().map(|p| named::person(app, p, c.guild_id)).collect::<Result<Vec<Id>, _>>()?;
            let forum = c.parent_id.and_then(|p| app.store.known_channel(p)).filter(|p| channel_kind::is_forum(p.kind));
            let tags = match (args.has("tags"), forum) {
                (true, Some(forum)) => args.list("tags").iter().map(|t| tag(forum, t).map(|t| t.id)).collect::<Result<Vec<Id>, _>>()?,
                (true, None) => return Err("Only a forum's posts have tags.".into()),
                _ => Vec::new(),
            };
            Ok((c.clone(), text::channel_name(app, id), people, tags))
        })
        .await?;
    let (id, post) = (c.id, call.ui({ let p = c.parent_id; move |app| p.and_then(|p| app.store.known_channel(p)).is_some_and(|p| channel_kind::is_forum(p.kind)) }).await?);
    let action = call.args.text("action").to_owned();
    let path = format!("/channels/{id}");
    let label = |thread: &'static str, forum: &'static str| tr(if post { forum } else { thread }).to_owned();
    // What is done, in the words of its menu, and the requests for it.
    let patch = |body: Value| vec![(Method::PATCH, path.clone(), Some(body))];
    let here = |on: bool| vec![(if on { Method::POST } else { Method::DELETE }, format!("{path}/thread-members/@me?location=Context%20Menu"), None)];
    let (words, steps) = match action.as_str() {
        "join" => (label("Join Thread", "Follow Post"), here(true)),
        "leave" => (label("Leave Thread", "Unfollow Post"), here(false)),
        "close" => (label("Close Thread", "Close Post"), patch(json!({ "archived": true }))),
        "reopen" => (label("Open Thread", "Open Post"), patch(json!({ "archived": false }))),
        "lock" | "unlock" => {
            let on = action == "lock";
            // (Discord reopens a closed one before it changes its lock.)
            let mut steps = if c.archived() { patch(json!({ "archived": false })) } else { Vec::new() };
            steps.extend(patch(json!({ "locked": on, "archived": c.archived() })));
            (if on { label("Lock Thread", "Lock Post") } else { label("Unlock Thread", "Unlock Post") }, steps)
        }
        "rename" => {
            let name = call.args.some("name").ok_or("Give the new `name`.")?.trim().to_owned();
            (format!("{}: {name}", label("Edit Thread", "Edit Post")), patch(json!({ "name": name })))
        }
        "tags" => {
            if !post || !call.args.has("tags") {
                return Err("Give a forum's post and the `tags` it is to have.".into());
            }
            if tags.len() > MOST_TAGS {
                return Err(format!("A post has {MOST_TAGS} tags at most."));
            }
            (format!("{}: {}", tr("Edit Tags"), call.args.list("tags").join(", ")), patch(json!({ "applied_tags": tags })))
        }
        "pin" | "unpin" => {
            if !post {
                return Err("Only a forum's posts can be pinned. manage_message pins messages.".into());
            }
            let on = action == "pin";
            let flags = if on { c.flags | Channel::FLAG_PINNED } else { c.flags & !Channel::FLAG_PINNED };
            let mut body = json!({ "flags": flags });
            if on && c.archived() {
                body["archived"] = json!(false);
            }
            (tr(if on { "Pin Post" } else { "Unpin Post" }).to_owned(), patch(body))
        }
        "slowmode" => {
            let secs = call.args.whole("seconds").ok_or("Give the `seconds`.")?;
            (format!("{}: {secs} s", tr("Slowmode")), patch(json!({ "rate_limit_per_user": secs })))
        }
        "add_people" | "remove_people" => {
            if people.is_empty() {
                return Err("Give the `people`.".into());
            }
            let on = action == "add_people";
            let names = call.ui({ let people = people.clone(); move |app| people.iter().map(|u| text::person_by_id(app, *u)).collect::<Vec<_>>() }).await?.join(", ");
            let steps = people.iter().map(|u| (if on { Method::POST } else { Method::DELETE }, format!("{path}/thread-members/{u}?location=Context%20Menu"), None)).collect();
            (format!("{} {names}", if on { "+" } else { "−" }), steps)
        }
        _ => (label("Delete Thread", "Delete Post"), vec![(Method::DELETE, path.clone(), None)]),
    };
    if matches!(action.as_str(), "join" | "leave") {
        call.may_change().await?;
    } else {
        let ask = Ask { title: trf("Let {app} change {place}?", &[("app", &call.name), ("place", &place)]), text: words, rest: None, danger: action == "delete" };
        call.may_do(ask).await?;
    }
    for (method, path, body) in steps {
        call.pace(Pace::Change).await?;
        call.shows(Place::Channel(id), None).await?;
        call.api(method, path, body).await.map_err(|e| format!("Discord refused: {e}"))?;
    }
    Ok(Reply::from("Done.").about(place))
}
