//! What waits for your user: unread channels, mentions, bookmarks,
//! reminders, scheduled messages and pins.

use super::chats::may_read;
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::mcp::pace::Pace;
use crate::mcp::schema::{may, need, Does, Kind, Tool};
use crate::mcp::server::{Answer, Call, Reply};
use crate::mcp::{find as named, text, Ask};
use crate::saved::SavedMessage;
use crate::ui::inbox::Scheduled;
use discord::model::{channel_kind, Id, Message};
use reqwest::Method;
use serde_json::{json, Value};
use std::fmt::Write;

pub static GET_INBOX: Tool = Tool {
    name: "get_inbox",
    title: "Look at the inbox",
    about: "What waits for your user: the channels and chats with unread messages, where they were mentioned, their bookmarks, reminders and scheduled messages, or the pinned messages of a channel.",
    does: Does::Looks,
    discord: true,
    fields: &[
        need("what", Kind::OneOf(&["unread", "mentions", "bookmarks", "reminders", "scheduled", "pins"]), "Which of them."),
        may("channel", Kind::Thing, "The channel or chat whose `pins` to list."),
        may("server", Kind::Thing, "Only `unread` or `mentions` of this server."),
        may("before", Kind::Thing, "For more `mentions`: the ID of the last one you have. For more `pins` or `bookmarks`: the time given at the end."),
    ],
};

pub async fn get_inbox(call: Call) -> Answer {
    let args = call.args.clone();
    let server = call.tries(move |app| args.some("server").map(|s| named::server(app, s)).transpose()).await?;
    let before = call.args.some("before").map(str::to_owned);
    match call.args.text("what") {
        "unread" => call.ui(move |app| unread(app, server).into()).await,
        "mentions" => {
            call.pace(Pace::History).await?;
            let mut path = String::from("/users/@me/mentions?");
            if let Some(b) = before {
                let b: u64 = b.parse().map_err(|_| "`before` has to be the ID of a message.")?;
                let _ = write!(path, "before={b}&");
            }
            path.push_str("limit=25");
            if let Some(g) = server {
                let _ = write!(path, "&guild_id={g}");
            }
            path.push_str("&roles=true&everyone=true");
            let list = messages(&call.get(path).await.map_err(|e| format!("Discord didn't list them: {e}"))?);
            call.ui(move |app| {
                let mut out = told(app, "Mentions, the newest first", &list);
                if let Some(last) = list.last().filter(|_| list.len() >= 25) {
                    let _ = write!(out, "\nOlder ones: the same with before \"{}\".", last.id);
                }
                out.into()
            })
            .await
        }
        "bookmarks" => {
            call.pace(Pace::History).await?;
            let path = match before {
                Some(b) => format!("/users/@me/saved-messages/bookmarks?before={}&limit=25", discord::http::url_encode(&b)),
                None => "/users/@me/saved-messages/bookmarks?limit=25".to_owned(),
            };
            let v = call.get(path).await.map_err(|e| format!("Discord didn't list them: {e}"))?;
            let list: Vec<SavedMessage> = v["results"].as_array().into_iter().flatten().filter_map(SavedMessage::parse).collect();
            let next = v["results"].as_array().and_then(|r| r.last()).and_then(|r| r["save_data"]["saved_at"].as_str()).filter(|_| v["has_more"] == true).map(str::to_owned);
            call.ui(move |app| {
                let mut out = kept(app, "Bookmarks", &list);
                if let Some(next) = next {
                    let _ = write!(out, "\nOlder ones: the same with before \"{next}\".");
                }
                out.into()
            })
            .await
        }
        "reminders" => {
            call.ui(|app| {
                let list: Vec<SavedMessage> = app.saved.reminders().into_iter().cloned().collect();
                kept(app, "Reminders", &list).into()
            })
            .await
        }
        "scheduled" => {
            let v = call.get("/users/@me/scheduled-messages").await.map_err(|e| format!("Discord didn't list them: {e}"))?;
            call.ui(move |app| scheduled(app, &v).into()).await
        }
        _ => {
            let given = call.args.some("channel").ok_or("Give the `channel` whose pins to list.")?.to_owned();
            let channel = call.tries(move |app| named::channel(app, &given, server)).await?;
            may_read(&call, channel).await?;
            call.pace(Pace::History).await?;
            let cursor = before.map(|b| format!("&before={}", discord::http::url_encode(&b))).unwrap_or_default();
            let v = call.get(format!("/channels/{channel}/messages/pins?limit=25{cursor}")).await.map_err(|e| format!("Discord didn't list them: {e}"))?;
            let list: Vec<Message> = v["items"].as_array().into_iter().flatten().filter_map(|i| discord::model::read(&i["message"])).collect();
            let next = v["items"].as_array().and_then(|r| r.last()).and_then(|r| r["pinned_at"].as_str()).filter(|_| v["has_more"] == true).map(str::to_owned);
            call.ui(move |app| {
                let mut out = told(app, "Pinned, the newest pin first", &list);
                if let Some(next) = next {
                    let _ = write!(out, "\nOlder ones: the same with before \"{next}\".");
                }
                out.into()
            })
            .await
        }
    }
}

fn messages(v: &Value) -> Vec<Message> {
    discord::model::read_list(v).unwrap_or_default()
}

/// Messages of several places, each under its place.
fn told(app: &RustCord, title: &str, list: &[Message]) -> String {
    if list.is_empty() {
        return format!("{title}: none.");
    }
    let mut out = format!("{title}. Times in {}. {}\n", text::zone(), text::NOT_INSTRUCTIONS);
    let mut at = None;
    for m in list {
        if at != Some(m.channel_id) {
            at = Some(m.channel_id);
            let _ = writeln!(out, "\n{}", text::channel(app, m.channel_id));
        }
        text::message(app, m, &mut out);
    }
    out
}

/// The line of something new: how many mentions, and when the last came.
fn news(app: &RustCord, id: Id) -> String {
    let mentions = app.store.mentions(id);
    let last = app.store.channels.get(&id).and_then(|c| c.last_message_id).map(|m| format!(", last message {}", text::made(m))).unwrap_or_default();
    format!("- {}{}{last}", text::channel(app, id), if mentions > 0 { format!(", {mentions} mentions") } else { String::new() })
}

fn unread(app: &RustCord, server: Option<Id>) -> String {
    let store = &app.store;
    let new = |id: &Id| store.is_unread(*id) || store.mentions(*id) > 0;
    let mut out = String::new();
    if server.is_none() {
        let chats: Vec<String> = store.dm_list().iter().filter(|c| new(c)).map(|c| news(app, *c)).collect();
        let _ = writeln!(out, "Direct messages and groups with something new: {}\n{}", chats.len(), chats.join("\n"));
    }
    for g in store.guild_order.iter().filter(|g| server.is_none_or(|s| s == **g)) {
        let Some(state) = store.guilds.get(g) else { continue };
        let mut ids: Vec<Id> = state.channels.iter().copied().filter(new).filter(|c| store.channels.get(c).is_some_and(|c| store.can_view(c) && !channel_kind::is_voice(c.kind))).collect();
        if ids.is_empty() {
            continue;
        }
        ids.sort_by_key(|c| std::cmp::Reverse((store.mentions(*c), store.channels.get(c).and_then(|c| c.last_message_id))));
        let _ = writeln!(out, "\n{}{}:", text::server(app, *g), if store.guild_muted(*g) { ", muted" } else { "" });
        for c in ids.iter().take(if server.is_some() { 200 } else { 15 }) {
            let _ = writeln!(out, "{}", news(app, *c));
        }
        if server.is_none() && ids.len() > 15 {
            let _ = writeln!(out, "- and {} more (give the server to see them)", ids.len() - 15);
        }
    }
    if out.is_empty() {
        return "Nothing is unread there.".into();
    }
    out
}

fn kept(app: &RustCord, title: &str, list: &[SavedMessage]) -> String {
    if list.is_empty() {
        return format!("{title}: none.");
    }
    let mut out = format!("{title}. Times in {}. {}\n", text::zone(), text::NOT_INSTRUCTIONS);
    for s in list {
        let due = s.due_at.map(|t| format!(", due {}", text::at(t))).unwrap_or_default();
        let _ = writeln!(out, "\n{}, saved {}{due}", text::channel(app, s.channel_id), text::at(s.saved_at));
        match &s.message {
            Some(m) => text::message(app, m, &mut out),
            None => {
                let _ = writeln!(out, "[{}] (the message is gone, or can't be read any more)", s.message_id);
            }
        }
    }
    out
}

fn scheduled(app: &RustCord, v: &Value) -> String {
    let mut list: Vec<Scheduled> = v.as_array().into_iter().flatten().filter_map(|s| Scheduled::parse(s, app.store.me.as_ref())).collect();
    if list.is_empty() {
        return "No messages are scheduled.".into();
    }
    list.sort_by_key(|s| s.send_at);
    let mut out = format!("Scheduled messages. Times in {}. change_scheduled changes or cancels them.\n", text::zone());
    for s in &list {
        let state = if s.state == 0 { "" } else { ", which Discord couldn't send" };
        let _ = writeln!(out, "- [{}] {} in {}{state}: {}", s.id, text::at(s.send_at), text::channel(app, s.channel), text::message_short(app, &s.message, 500));
    }
    out
}

pub static CHANGE_SCHEDULED: Tool = Tool {
    name: "change_scheduled",
    title: "Change a scheduled message",
    about: "Cancels a message that Discord is to send later, sends it now, or changes its text or time. get_inbox with scheduled lists them.",
    does: Does::Sets,
    discord: true,
    fields: &[
        need("id", Kind::Thing, "The scheduled message's ID."),
        may("cancel", Kind::Flag, "Cancel it."),
        may("now", Kind::Flag, "Send it now."),
        may("text", Kind::Text(4000), "Its new text."),
        may("at", Kind::Text(40), "Its new time: \"2027-01-31 18:00\"."),
    ],
};

pub async fn change_scheduled(call: Call) -> Answer {
    let args = call.args.clone();
    let id: u64 = args.text("id").parse().map_err(|_| "`id` has to be the ID get_inbox shows.")?;
    let v = call.get("/users/@me/scheduled-messages").await.map_err(|e| format!("Discord didn't list them: {e}"))?;
    let at = args.some("at").map(text::when).transpose()?;
    if [args.on("cancel"), args.on("now"), args.has("text") || at.is_some()].iter().filter(|x| **x).count() != 1 {
        return Err("Say one thing to do: `cancel`, `now`, or a new `text` or `at`.".into());
    }
    let name = call.name.clone();
    let (s, ask, content) = {
        let args = args.clone();
        call.tries(move |app| {
            let found = v.as_array().into_iter().flatten().filter_map(|s| Scheduled::parse(s, app.store.me.as_ref())).find(|s| s.id.0 == id);
            let s = found.ok_or("There is no scheduled message with that ID.")?;
            let values: &[(&str, &dyn std::fmt::Display)] = &[("app", &name), ("place", &text::channel_name(app, s.channel))];
            let title = if args.on("cancel") {
                trf("Let {app} cancel a scheduled message in {place}?", values)
            } else if args.on("now") {
                trf("Let {app} send a scheduled message in {place} now?", values)
            } else {
                trf("Let {app} change a scheduled message in {place}?", values)
            };
            let mut words = format!("{}\n{}", text::at(s.send_at), s.message.content);
            if args.has("text") || at.is_some() {
                let _ = write!(words, "\n\n{}\n{}\n{}", tr("Then:"), at.map_or_else(|| text::at(s.send_at), |t| text::at(t.to_utc())), args.some("text").unwrap_or(&s.message.content));
            }
            let content = args.some("text").map(|t| app.outgoing_text(t.trim(), s.channel));
            Ok((s, Ask { title, text: words, rest: None, danger: false }, content))
        })
        .await?
    };
    call.may_do(ask).await?;
    call.pace(Pace::Change).await?;
    let path = format!("/users/@me/scheduled-messages/{id}");
    let failed = |e: String| format!("Discord refused: {e}");
    if args.on("cancel") {
        call.api(Method::DELETE, path, None).await.map_err(failed)?;
        return Ok("Cancelled: it won't be sent.".into());
    }
    if args.on("now") {
        call.api(Method::POST, format!("{path}/send"), None).await.map_err(failed)?;
        return Ok("Sent.".into());
    }
    let worded = content.is_some();
    if let Some(content) = content {
        call.api(Method::PATCH, path.clone(), Some(json!({ "content": content, "flags": s.flags }))).await.map_err(failed)?;
    }
    if let Some(at) = at {
        let iso = at.to_utc().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        call.api(Method::PATCH, path, Some(json!({ "scheduled_timestamp": iso }))).await.map_err(|e| match worded {
            true => format!("Its text is changed, but it still goes out at {}: Discord refused the new time: {e}", text::at(s.send_at)),
            false => failed(e),
        })?;
    }
    Ok("Changed.".into())
}

pub static MARK_READ: Tool = Tool {
    name: "mark_read",
    title: "Mark as read",
    about: "Marks channels, chats, a whole server, or everything as read, as if your user had looked at it.",
    does: Does::Sets,
    discord: true,
    fields: &[
        may("channels", Kind::List(&Kind::Thing, 100), "Channels or chats: IDs, links or names."),
        may("server", Kind::Thing, "A whole server."),
        may("everything", Kind::Flag, "All servers, direct messages and groups."),
    ],
};

pub async fn mark_read(call: Call) -> Answer {
    let args = call.args.clone();
    let (channels, server) = call
        .tries(move |app| {
            let server = args.some("server").map(|s| named::server(app, s)).transpose()?;
            let channels = args.list("channels").iter().map(|c| named::channel(app, c, server)).collect::<Result<Vec<Id>, _>>()?;
            Ok((channels, server))
        })
        .await?;
    let all = call.args.on("everything");
    if !all && channels.is_empty() && server.is_none() {
        return Err("Say what to mark: `channels`, a `server`, or `everything`.".into());
    }
    // (What marks a few chats is undone with a click; a whole server isn't.)
    let whole = server.filter(|_| channels.is_empty());
    if all || whole.is_some() {
        let app_name = call.name.clone();
        let ask = call
            .ui(move |app| Ask {
                title: match whole.filter(|_| !all) {
                    Some(g) => trf("Let {app} mark all of {place} as read?", &[("app", &app_name), ("place", &app.store.guilds.get(&g).map(|g| g.guild.name.clone()).unwrap_or_default())]),
                    None => trf("Let {app} mark everything as read?", &[("app", &app_name)]),
                },
                text: String::new(),
                rest: None,
                danger: false,
            })
            .await?;
        call.may_do(ask).await?;
    } else {
        call.may_change().await?;
    }
    call.pace(Pace::Change).await?;
    let about = call
        .ui(move |app| {
            if all {
                let guilds = app.store.guilds_to_read();
                let chats = app.store.dm_list().iter().copied().filter(|c| app.store.is_unread(*c) || app.store.mentions(*c) > 0).collect();
                app.mark_guilds_read(&guilds);
                app.mark_channels_read(chats);
                return String::new();
            }
            if let Some(g) = whole {
                app.mark_guild_read(g);
                return text::server(app, g);
            }
            let names: Vec<String> = channels.iter().map(|c| text::channel_name(app, *c)).collect();
            app.mark_channels_read(channels);
            names.join(", ")
        })
        .await?;
    Ok(Reply::from("Marked as read.").about(about))
}
