//! One message or several: looking closer, searching, and what a message's
//! menu does.

use super::chats::{cannot_write, done, may_read, one, page, rest_of_messages, DMS};
use crate::app::{EditState, RustCord};
use crate::backend::{react_from, Command, Event};
use crate::i18n::{tr, trf};
use crate::mcp::arrow::Place;
use crate::mcp::pace::Pace;
use crate::mcp::schema::{may, need, Args, Does, Kind, Tool};
use crate::mcp::server::{Answer, Call, Reply};
use crate::mcp::{files, find as named, text, Ask};
use crate::store::Page;
use discord::http::{url_encode, SearchQuery, SearchSort};
use discord::model::{Attachment, Id, Message, MessageReference, OutgoingMessage, User, DISCORD_EPOCH};
use reqwest::Method;
use serde_json::json;
use std::fmt::Write;
use std::time::Duration;

/// How long Discord gets for an answer that comes as an event.
const WITHIN: Duration = Duration::from_secs(40);
/// How many people one list of who reacted or voted holds.
const PEOPLE: usize = 100;

/// The message `args` names, and its channel.
fn target(app: &RustCord, args: &Args) -> Result<(Id, Id), String> {
    named::message(app, args.text("message"), args.some("channel"), None)
}

/// "Ferris: hello there", for a question.
pub(super) fn quoted(app: &RustCord, m: &Message) -> String {
    format!("{}: {}", app.author_name(m), text::message_short(app, m, 300))
}

pub static GET_MESSAGE: Tool = Tool {
    name: "get_message",
    title: "Look at a message",
    about: "One message with everything in it: its whole text, the links of its files, its link, and, with `people`, who reacted with what and who voted for what.",
    does: Does::Looks,
    discord: true,
    fields: &[
        need("message", Kind::Thing, "The message: its link, or its ID with `channel`."),
        may("channel", Kind::Thing, "The channel it is in: ID, link or name."),
        may("people", Kind::Flag, "Also who reacted and who voted."),
    ],
};

/// Everything of `m` that people took part in: what, how many, and where
/// Discord lists them.
fn took_part(m: &Message, channel: Id) -> Vec<(String, u64, String)> {
    let mut all = Vec::new();
    if let Some(p) = &m.poll {
        for a in &p.answers {
            let answer = text::short(a.poll_media.text.as_deref().unwrap_or_default(), 60);
            all.push((format!("Voted for \"{answer}\""), p.votes(a.answer_id).0.into(), format!("/channels/{channel}/polls/{}/answers/{}?limit={PEOPLE}&type=2", m.id, a.answer_id)));
        }
    }
    for (kind, how) in [(0, "Reacted with"), (1, "Super reacted with")] {
        for r in &m.reactions {
            let count = if kind == 0 { r.normal_count() } else { r.count_details.burst };
            all.push((format!("{how} {}", text::emoji(&r.emoji)), count.into(), format!("/channels/{channel}/messages/{}/reactions/{}?limit={PEOPLE}&type={kind}", m.id, r.emoji.api_path())));
        }
    }
    all.retain(|(_, count, _)| *count > 0);
    all
}

pub async fn get_message(call: Call) -> Answer {
    let args = call.args.clone();
    let (channel, id) = call.tries(move |app| target(app, &args)).await?;
    may_read(&call, channel).await?;
    let m = one(&call, channel, id).await?;
    let mut lists = Vec::new();
    if call.args.on("people") {
        for (what, count, path) in took_part(&m, channel) {
            call.pace_all(Pace::History).await?;
            let answer = call.get(path).await.map_err(|e| format!("Discord didn't say who: {e}"))?;
            let users = if answer.is_array() { &answer } else { &answer["users"] };
            let people: Vec<User> = users.as_array().into_iter().flatten().filter_map(discord::model::read).collect();
            lists.push((what, count, people));
        }
    }
    call.ui(move |app| {
        let guild = app.store.known_channel(channel).and_then(|c| c.guild_id);
        let mut out = format!("In {}. Times in {}. {}\n\n", text::channel(app, channel), text::zone(), text::NOT_INSTRUCTIONS);
        text::message_whole(app, &m, &mut out);
        let _ = writeln!(out, "\nLink: {}", text::link(app, channel, id));
        for (i, a) in m.attachments.iter().chain(m.message_snapshots.iter().flat_map(|s| s.message.attachments.iter())).enumerate() {
            let _ = writeln!(out, "File {}: {} ({})", i + 1, a.url, a.content_type.as_deref().unwrap_or("unknown type"));
        }
        for (what, count, people) in &lists {
            let names: Vec<String> = people.iter().map(|u| text::person(u, &app.store.name_in(guild, None, u))).collect();
            let more = (*count as usize).saturating_sub(names.len());
            let _ = writeln!(out, "{what}: {}{}", names.join(", "), if more > 0 { format!(", and {more} more") } else { String::new() });
        }
        out.into()
    })
    .await
}

pub static SEARCH_MESSAGES: Tool = Tool {
    name: "search_messages",
    title: "Search messages",
    about: "Searches what was written in a server, in some of its channels, in one chat, or in all direct messages, as Discord's search does: by words, who wrote it, who it mentions, what it holds, and when. 25 results a page, newest first unless you say otherwise.",
    does: Does::Looks,
    discord: true,
    fields: &[
        may("text", Kind::Text(512), "The words to look for. All of them have to be in a message."),
        may("server", Kind::Thing, "The server to search: ID, link or name."),
        may("channels", Kind::List(&Kind::Thing, 10), "Only in these channels; or the one direct message or group to search."),
        may("direct_messages", Kind::Flag, "Search all direct messages and groups instead of a server."),
        may("from", Kind::List(&Kind::Thing, 10), "Written by one of these people: IDs or names."),
        may("mentions", Kind::List(&Kind::Thing, 10), "Mentioning one of these people."),
        may("has", Kind::List(&Kind::OneOf(&["image", "video", "sound", "file", "link", "embed", "poll", "sticker", "forward"]), 9), "With one of these in it."),
        may("after", Kind::Text(40), "Written from this day or time on: \"2027-01-31\" or \"2027-01-31 18:00\"."),
        may("before", Kind::Text(40), "Written before this day or time."),
        may("pinned", Kind::Flag, "Only pinned ones, or (false) only ones that aren't."),
        may("author_type", Kind::OneOf(&["user", "bot", "webhook"]), "Only from people, bots or webhooks."),
        may("order", Kind::OneOf(&["newest", "oldest", "relevant"]), "Which come first. The newest unless you say so."),
        may("page", Kind::Whole(1, 200), "Which page of results."),
    ],
};

/// The first ID Discord gives out at `t`.
fn first_id(t: chrono::DateTime<chrono::Local>) -> Id {
    Id(u64::try_from(t.timestamp_millis()).unwrap_or_default().saturating_sub(DISCORD_EPOCH) << 22)
}

/// Where a search looks: a server, a chat, or (neither) all direct messages.
struct Where {
    guild: Option<Id>,
    channel: Id,
    dms: bool,
}

fn search(app: &RustCord, args: &Args) -> Result<(Where, SearchQuery), String> {
    let mut guild = args.some("server").map(|s| named::server(app, s)).transpose()?;
    let channels = args.list("channels").iter().map(|c| named::channel(app, c, guild)).collect::<Result<Vec<Id>, _>>()?;
    let mut place = Where { guild: None, channel: Id::default(), dms: args.on("direct_messages") };
    if place.dms && (guild.is_some() || !channels.is_empty()) {
        return Err("Give `direct_messages`, or a `server` or `channels`, not both.".into());
    }
    for c in &channels {
        let of = app.store.known_channel(*c).and_then(|c| c.guild_id);
        match of {
            Some(g) if guild.is_none_or(|known| known == g) => guild = Some(g),
            Some(_) => return Err("The `channels` have to be of one server. Search the others on their own.".into()),
            None if channels.len() == 1 => place.channel = *c,
            None => return Err("Search one direct message or group at a time, or all with `direct_messages`.".into()),
        }
    }
    place.guild = guild;
    if guild.is_none() && place.channel == Id::default() && !place.dms {
        return Err("Say where to search: a `server`, `channels`, or `direct_messages`.".into());
    }
    let people = |name: &str| args.list(name).iter().map(|p| named::person(app, p, guild)).collect::<Result<Vec<Id>, _>>();
    let has = |h: String| if h == "forward" { "snapshot".to_owned() } else { h };
    let query = SearchQuery {
        content: args.text("text").trim().to_owned(),
        author_id: people("from")?,
        mentions: people("mentions")?,
        has: args.list("has").into_iter().map(has).collect(),
        channel_id: if guild.is_some() { channels } else { Vec::new() },
        max_id: args.some("before").map(text::when).transpose()?.map(first_id),
        min_id: args.some("after").map(text::when).transpose()?.map(first_id),
        pinned: args.flag("pinned"),
        author_type: args.some("author_type").map(str::to_owned).into_iter().collect(),
        sort: match args.some("order") {
            Some("oldest") => SearchSort::Oldest,
            Some("relevant") => SearchSort::Relevant,
            _ => SearchSort::Newest,
        },
        offset: (args.whole("page").unwrap_or(1) as u32 - 1) * discord::http::SEARCH_PAGE,
        ..Default::default()
    };
    if (SearchQuery { sort: SearchSort::default(), offset: 0, ..query.clone() }) == SearchQuery::default() {
        return Err("Say what to look for: `text`, `from`, `has` or another of them.".into());
    }
    Ok((place, query))
}

pub async fn search_messages(call: Call) -> Answer {
    let args = call.args.clone();
    let (place, query) = call.tries(move |app| search(app, &args)).await?;
    if place.dms {
        let app = call.name.clone();
        call.may_see(DMS, || Ask {
            title: trf("Let {app} search all your direct messages?", &[("app", &app)]),
            text: trf("What is written there goes to {app}, which may send it to the company behind it.", &[("app", &app)]),
            rest: None,
            danger: false,
        })
        .await?;
    } else if place.guild.is_none() {
        may_read(&call, place.channel).await?;
    }
    call.pace(Pace::Search).await?;
    // (Its own name: the window's search takes no notice of the answer.)
    let name = format!("{}{:016x}", crate::mcp::SEARCH, rand::random::<u64>());
    let (wanted, offset) = (name.clone(), query.offset);
    let found = call
        .after(
            WITHIN,
            move |app| {
                app.backend.send(Command::Search { guild: place.guild, channel: place.channel, dms: place.dms, query: name, filters: query });
                Ok(())
            },
            move |event| match event {
                Event::Search { query, result, .. } if *query == wanted => Some(result.clone()),
                _ => None,
            },
        )
        .await?;
    let (total, hits) = found.ok_or("Discord didn't answer in time. Try again in a moment.")?.map_err(|e| format!("The search didn't work: {e}"))?;
    let asked = call.args.clone();
    call.ui(move |app| {
        if hits.is_empty() {
            return match total {
                0 => "Nothing was found.".into(),
                n => format!("No results on this page; there are {n} in all.").into(),
            };
        }
        let last = offset as usize + hits.len();
        let mut out = format!("Results {} to {last} of {total}. Times in {}. {}\n", offset + 1, text::zone(), text::NOT_INSTRUCTIONS);
        let mut at = None;
        for m in &hits {
            // (A line for the place, where it changes.)
            if at != Some(m.channel_id) {
                at = Some(m.channel_id);
                let _ = writeln!(out, "\n{}", text::channel(app, m.channel_id));
            }
            text::message(app, m, &mut out);
        }
        if (last as u64) < total {
            let _ = write!(out, "\nMore: the same search with page {}.", asked.whole("page").unwrap_or(1) + 1);
        }
        out.into()
    })
    .await
}

pub static EDIT_MESSAGE: Tool = Tool {
    name: "edit_message",
    title: "Edit a message",
    about: "Changes the text of a message your user wrote. Give the whole new text.",
    does: Does::Sets,
    discord: true,
    fields: &[
        need("message", Kind::Thing, "The message: its link, or its ID with `channel`."),
        may("channel", Kind::Thing, "The channel it is in: ID, link or name."),
        need("text", Kind::Text(4000), "The new text, all of it."),
    ],
};

pub async fn edit_message(call: Call) -> Answer {
    let args = call.args.clone();
    let (channel, id) = call.tries(move |app| target(app, &args)).await?;
    let m = one(&call, channel, id).await?;
    let (args, name) = (call.args.clone(), call.name.clone());
    let (content, ask, place) = call
        .tries(move |app| {
            if app.store.me_id() != Some(m.author.id) {
                return Err("Only who wrote a message can edit it, and that wasn't your user.".into());
            }
            let typed = args.text("text").trim();
            let content = app.outgoing_text(typed, channel);
            let content = app.fake_nitro_emojis(&content, channel).unwrap_or(content);
            if content.is_empty() && m.attachments.is_empty() {
                return Err("The text is empty. To take the message away, use delete_messages.".into());
            }
            if content == m.content {
                return Err("The message says that already.".into());
            }
            if let Some((long, most)) = crate::ui::chat::over_limit(&content, app.store.me.as_ref().and_then(|u| u.premium_type)) {
                return Err(format!("The text is {long} characters long with its emoji and mentions, and this account can send {most}."));
            }
            let place = text::channel_name(app, channel);
            let ask = Ask {
                title: trf("Let {app} edit your message in {place}?", &[("app", &name), ("place", &place)]),
                text: format!("{}\n{}\n\n{}\n{typed}", tr("Now:"), text::cut(&m.content, 1_000), tr("Then:")),
                rest: Some(rest_of_messages(&name, channel, &place)),
                danger: false,
            };
            Ok((content, ask, place))
        })
        .await?;
    call.may_do(ask).await?;
    call.pace(Pace::Message).await?;
    call.shows(Place::Message(id), None).await?;
    let changed = call
        .after(
            WITHIN,
            move |app| {
                app.submit_edit(EditState { channel, msg: id, before: String::new(), text: content, rect: None, focus: false });
                Ok(())
            },
            move |event| match event {
                Event::MessageChanged { channel: c, msg, deleted: false, error } if (*c, *msg) == (channel, id) => Some(error.clone()),
                _ => None,
            },
        )
        .await?;
    match changed {
        Some(None) => Ok(Reply::from("Edited.").about(place)),
        Some(Some(e)) => Err(format!("Discord didn't take the edit: {e}")),
        None => Err("RustCord heard nothing back: a plugin of RustCord's may have blocked the edit. Look at the message.".into()),
    }
}

pub static DELETE_MESSAGES: Tool = Tool {
    name: "delete_messages",
    title: "Delete messages",
    about: "Deletes messages of one channel for everybody, one after the other at a person's pace (about 8 a minute). Your user's own, and other people's where the account may manage messages. This can't be undone.",
    does: Does::Removes,
    discord: true,
    fields: &[
        need("channel", Kind::Thing, "The channel or chat they are in: ID, link or name."),
        need("messages", Kind::List(&Kind::Thing, 50), "Their IDs or links."),
    ],
};

pub async fn delete_messages(call: Call) -> Answer {
    let args = call.args.clone();
    let (channel, mut ids) = call
        .tries(move |app| {
            let channel = named::channel(app, args.text("channel"), None)?;
            let ids = args.list("messages").iter().map(|m| named::message(app, m, Some(args.text("channel")), None)).collect::<Result<Vec<_>, _>>()?;
            if ids.iter().any(|(c, _)| *c != channel) {
                return Err("The messages have to be in the one channel given.".into());
            }
            Ok((channel, ids.into_iter().map(|(_, m)| m).collect::<Vec<Id>>()))
        })
        .await?;
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return Err("`messages` is empty.".into());
    }
    may_read(&call, channel).await?;
    let found = several(&call, channel, &ids).await?;
    let name = call.name.clone();
    let (ask, place) = {
        let found = found.clone();
        call.tries(move |app| {
            let manage = app.store.known_channel(channel).is_some_and(|c| c.guild_id.is_some_and(|g| app.store.channel_perms(c).unwrap_or_else(|| app.store.guild_perms(g)) & MANAGE_MESSAGES != 0));
            if let Some(m) = found.iter().find(|m| app.store.me_id() != Some(m.author.id) && !manage) {
                return Err(format!("The account can't delete what others wrote there, such as [{}] from {}.", m.id, app.author_name(m)));
            }
            let place = text::channel_name(app, channel);
            let lines: Vec<String> = found.iter().map(|m| quoted(app, m)).collect();
            Ok((
                Ask {
                    title: if found.len() == 1 { trf("Let {app} delete a message in {place}?", &[("app", &name), ("place", &place)]) } else { trf("Let {app} delete {n} messages in {place}?", &[("app", &name), ("n", &found.len()), ("place", &place)]) },
                    text: lines.join("\n"),
                    rest: None,
                    danger: true,
                },
                place,
            ))
        })
        .await?
    };
    call.may_do(ask).await?;
    let all = found.len();
    for (i, m) in found.into_iter().enumerate() {
        call.news(i, all, &format!("{i} of {all} messages are deleted.")).await;
        call.pace_all(Pace::Delete).await?;
        let id = m.id;
        call.shows(Place::Message(id), None).await?;
        let gone = call
            .after(
                WITHIN,
                move |app| {
                    // (Gone from the window at once, like one you delete.)
                    if app.store.message(channel, id).is_some() {
                        app.delete_message(channel, id);
                    } else {
                        app.send_in(channel, Command::Delete { channel, id });
                    }
                    Ok(())
                },
                move |event| match event {
                    Event::MessageChanged { channel: c, msg, deleted: true, error } if (*c, *msg) == (channel, id) => Some(error.clone()),
                    _ => None,
                },
            )
            .await?;
        let wrong = match gone {
            Some(None) => continue,
            Some(Some(e)) => format!("Discord refused the next: {e}"),
            None => "Discord didn't answer about the next.".into(),
        };
        return Err(format!("{i} of {all} were deleted. {wrong}"));
    }
    Ok(Reply::from(if all == 1 { "Deleted.".to_owned() } else { format!("Deleted all {all}.") }).about(place))
}

const MANAGE_MESSAGES: u64 = 1 << 13;

/// These messages, from the window's chat or from Discord, oldest first.
async fn several(call: &Call, channel: Id, ids: &[Id]) -> Result<Vec<Message>, String> {
    let wanted = ids.to_vec();
    let mut found: Vec<Message> = call.ui(move |app| wanted.iter().filter_map(|id| app.store.message(channel, *id).cloned()).collect()).await?;
    while let Some(next) = ids.iter().find(|id| !found.iter().any(|m| m.id == **id)).copied() {
        let around = page(call, channel, Page::Around(next), 50).await?;
        let before = found.len();
        found.extend(around.into_iter().filter(|m| ids.contains(&m.id)).filter(|m| !found.iter().any(|f| f.id == m.id)).collect::<Vec<_>>());
        if !found[before..].iter().any(|m| m.id == next) {
            return Err(format!("There is no message {next} in that channel: it may have been deleted."));
        }
    }
    found.sort_by_key(|m| m.id);
    Ok(found)
}

pub static REACT: Tool = Tool {
    name: "react",
    title: "React to a message",
    about: "Adds your user's reaction to a message, or takes it back.",
    does: Does::Sets,
    discord: true,
    fields: &[
        need("message", Kind::Thing, "The message: its link, or its ID with `channel`."),
        may("channel", Kind::Thing, "The channel it is in: ID, link or name."),
        need("emoji", Kind::Text(100), "👍, :thumbsup:, or a server's emoji as :name:."),
        may("remove", Kind::Flag, "Take the reaction back."),
    ],
};

pub async fn react(call: Call) -> Answer {
    let args = call.args.clone();
    let (channel, id, emoji) = call
        .tries(move |app| {
            let (channel, id) = target(app, &args)?;
            let emoji = crate::app::as_discord_spells(text::read_emoji(app, args.text("emoji"), Some(channel))?);
            if !args.on("remove") && !app.can_add_reactions(channel) {
                return Err(format!("The account may not react in {}.", text::channel(app, channel)));
            }
            Ok((channel, id, emoji))
        })
        .await?;
    let m = one(&call, channel, id).await?;
    let add = !call.args.on("remove");
    let mine = m.reactions.iter().any(|r| r.emoji.same(&emoji) && r.me);
    if mine == add {
        return Ok(Reply::from(if add { "Your user has reacted with it already." } else { "Your user hasn't reacted with it." }));
    }
    let (name, shown) = (call.name.clone(), text::emoji(&emoji));
    let (ask, place) = call
        .ui(move |app| {
            let place = text::channel_name(app, channel);
            let title = if add { trf("Let {app} react with {emoji} in {place}?", &[("app", &name), ("emoji", &shown), ("place", &place)]) } else { trf("Let {app} take back your {emoji} in {place}?", &[("app", &name), ("emoji", &shown), ("place", &place)]) };
            (Ask { title, text: quoted(app, &m), rest: Some((format!("react:{channel}"), trf("Don't ask again for reactions in {place} while {app} is open", &[("place", &place), ("app", &name)]))), danger: false }, place)
        })
        .await?;
    call.may_do(ask).await?;
    call.pace(Pace::Reaction).await?;
    call.shows(Place::Message(id), None).await?;
    // (As `Http::react` asks: an answer comes only when it is asked this way.)
    let location = url_encode(if add { react_from::PICKER } else { react_from::INLINE });
    let (e, base) = (emoji.api_path(), format!("/channels/{channel}/messages/{id}/reactions"));
    let (method, path) = if add { (Method::PUT, format!("{base}/{e}/@me?location={location}&type=0")) } else { (Method::DELETE, format!("{base}/{e}/0/@me?location={location}&burst=false")) };
    call.api_in(channel, method, path, None).await.map_err(|e| format!("Discord didn't take the reaction: {e}"))?;
    call.ui(move |app| {
        // (Discord's own word of it may have come first.)
        if app.my_reactions_with(channel, id, &emoji, false).0 != add {
            app.show_my_reaction(channel, id, &emoji, add, false);
        }
    })
    .await?;
    Ok(Reply::from(if add { "Reacted." } else { "Taken back." }).about(place))
}

pub static MANAGE_MESSAGE: Tool = Tool {
    name: "manage_message",
    title: "Do something with a message",
    about: "What a message's menu can do: pin or unpin it, forward it, publish an announcement to the servers that follow, bookmark it or be reminded of it, mark the chat unread from it, vote in its poll or end it, hide its link previews, or take away reactions of others.",
    does: Does::Removes,
    discord: true,
    fields: &[
        need("message", Kind::Thing, "The message: its link, or its ID with `channel`."),
        may("channel", Kind::Thing, "The channel it is in: ID, link or name."),
        need(
            "action",
            Kind::OneOf(&["pin", "unpin", "forward", "publish", "bookmark", "remind", "forget", "mark_unread", "vote", "end_poll", "hide_previews", "clear_reactions"]),
            "`forget` removes a bookmark or reminder. `clear_reactions` takes away everybody's, or those with `emoji`.",
        ),
        may("to", Kind::Thing, "Where to `forward` it: a channel or chat."),
        may("text", Kind::Text(2000), "A message to send after a `forward`."),
        may("at", Kind::Text(40), "When to `remind`: \"2027-01-31 18:00\"."),
        may("answers", Kind::List(&Kind::Whole(1, 20), 10), "The numbers of the poll's answers to `vote` for, as read_messages shows them. Empty takes the vote back."),
        may("emoji", Kind::Text(100), "For `clear_reactions`: only these."),
    ],
};

pub async fn manage_message(call: Call) -> Answer {
    let args = call.args.clone();
    let (channel, id) = call.tries(move |app| target(app, &args)).await?;
    let m = one(&call, channel, id).await?;
    let action = call.args.text("action").to_owned();
    let (base, place) = (format!("/channels/{channel}/messages/{id}"), call.ui(move |app| text::channel_name(app, channel)).await?);
    // What others see of it is asked about, and what changes what they wrote.
    let ask = {
        let (name, place, action, m, to) = (call.name.clone(), place.clone(), action.clone(), m.clone(), call.args.some("to").map(str::to_owned));
        let note = call.args.text("text").trim().to_owned();
        call.tries(move |app| {
            let values: &[(&str, &dyn std::fmt::Display)] = &[("app", &name), ("place", &place)];
            let title = match action.as_str() {
                "pin" => trf("Let {app} pin a message in {place}?", values),
                "unpin" => trf("Let {app} unpin a message in {place}?", values),
                "publish" => trf("Let {app} publish an announcement of {place}?", values),
                "vote" => trf("Let {app} vote in a poll in {place}?", values),
                "end_poll" => trf("Let {app} end a poll in {place}?", values),
                "hide_previews" => trf("Let {app} hide the previews of a message in {place}?", values),
                "clear_reactions" => trf("Let {app} take reactions off a message in {place}?", values),
                "forward" => {
                    let to = named::channel(app, to.as_deref().ok_or("Say where to forward it: `to`.")?, None)?;
                    if let Some(why) = cannot_write(app, to) {
                        return Err(why);
                    }
                    trf("Let {app} forward a message to {place}?", &[("app", &name), ("place", &text::channel_name(app, to))])
                }
                // (Only you see these.)
                _ => return Ok(None),
            };
            let words = if note.is_empty() { String::new() } else { format!("\n\n{note}") };
            Ok(Some(Ask { title, text: quoted(app, &m) + &words, rest: None, danger: matches!(action.as_str(), "end_poll" | "clear_reactions" | "hide_previews") }))
        })
        .await?
    };
    match ask {
        Some(ask) => call.may_do(ask).await?,
        // (Still a change: not where AI apps may only look.)
        None => call.may_change().await?,
    }
    call.pace(Pace::Change).await?;
    call.shows(Place::Message(id), None).await?;
    let failed = |e: String| format!("Discord refused: {e}");
    let said = match action.as_str() {
        "pin" | "unpin" => {
            let on = action == "pin";
            call.tries(move |app| if app.can_pin(channel) { Ok(()) } else { Err("The account may not pin messages there.".into()) }).await?;
            call.api_in(channel, if on { Method::PUT } else { Method::DELETE }, format!("/channels/{channel}/messages/pins/{id}"), None).await.map_err(failed)?;
            call.ui(move |app| {
                if let Some(m) = app.store.message_mut(channel, id) {
                    m.pinned = on;
                }
            })
            .await?;
            if on { "Pinned." } else { "Unpinned." }.to_owned()
        }
        "forward" => return forward(&call, channel, &m).await.map(|r| r.about(place)),
        "publish" => {
            if m.flags & 1 != 0 {
                return Ok("It was published already.".into());
            }
            call.api(Method::POST, format!("{base}/crosspost"), None).await.map_err(failed)?;
            "Published to the channels that follow.".into()
        }
        "bookmark" | "remind" => {
            let at = match (action.as_str(), call.args.some("at")) {
                ("remind", Some(at)) => Some(text::when(at)?),
                ("remind", None) => return Err("Say when to remind: `at`.".into()),
                _ => None,
            };
            if at.is_some_and(|at| at <= chrono::Local::now()) {
                return Err("`at` is in the past.".into());
            }
            call.ui(move |app| app.save_message(channel, id, at.map(|t| t.to_utc()), crate::saved::Source::ContextMenu)).await?;
            let kept = move |app: &mut RustCord| match at {
                Some(_) => app.saved.reminder(channel, id).is_some(),
                None => app.saved.is_bookmarked(id),
            };
            if call.until(Duration::from_secs(10), move |app| kept(app).then_some(())).await?.is_none() {
                return Err("Discord didn't confirm it. RustCord shows why.".into());
            }
            at.map_or("Bookmarked.".into(), |at| format!("RustCord reminds your user at {}.", at.format("%Y-%m-%d %H:%M")))
        }
        "forget" => {
            call.ui(move |app| app.unsave_message(channel, id)).await?;
            "Removed.".into()
        }
        "mark_unread" => {
            call.ui(move |app| app.mark_unread(channel, id)).await?;
            "Marked unread from that message on.".into()
        }
        "vote" => vote(&call, channel, &m).await?,
        "end_poll" => {
            call.api(Method::POST, format!("/channels/{channel}/polls/{id}/expire"), None).await.map_err(failed)?;
            "The poll is closed.".into()
        }
        "hide_previews" => {
            call.api_in(channel, Method::PATCH, base, Some(json!({ "flags": m.flags | 4 }))).await.map_err(failed)?;
            "The previews are gone.".into()
        }
        _ => {
            let only = match call.args.some("emoji").map(str::to_owned) {
                Some(e) => format!("/{}", call.tries(move |app| text::read_emoji(app, &e, Some(channel))).await?.api_path()),
                None => String::new(),
            };
            call.api_in(channel, Method::DELETE, format!("{base}/reactions{only}"), None).await.map_err(failed)?;
            "The reactions are gone.".into()
        }
    };
    Ok(Reply::from(said).about(place))
}

/// Forwards a message, and sends a note after it.
async fn forward(call: &Call, channel: Id, m: &Message) -> Answer {
    let (args, id) = (call.args.clone(), m.id);
    let to = call.tries(move |app| named::channel(app, args.text("to"), None)).await?;
    call.pace(Pace::Message).await?;
    let sent = call
        .sent(move |app| {
            let guild_id = app.store.known_channel(channel).and_then(|c| c.guild_id);
            let nonce = crate::app::new_nonce().to_string();
            let message_reference = Some(MessageReference { kind: 1, message_id: id, channel_id: channel, guild_id, forward_only: None });
            app.backend.send(Command::Send(OutgoingMessage { channel_id: to, nonce: nonce.clone(), message_reference, ..Default::default() }));
            Ok(nonce)
        })
        .await?;
    let note = call.args.text("text").trim().to_owned();
    if !note.is_empty() {
        call.pace(Pace::Message).await?;
        call.sent(move |app| {
            let content = app.outgoing_text(&note, to);
            let (words, flags) = discord::model::message_text(&content);
            let nonce = crate::app::new_nonce().to_string();
            let mut message = OutgoingMessage { channel_id: to, content: words.to_string(), flags, nonce: nonce.clone(), location: Some("forwarding"), ..Default::default() };
            if !app.rencord.before_send(&mut message) {
                return Err("It was forwarded, but a plugin of RustCord's blocked the text after it.".into());
            }
            app.backend.send(Command::Send(message));
            Ok(nonce)
        })
        .await?;
    }
    done(call, to, sent).await
}

/// Votes in a poll, or takes the vote back.
async fn vote(call: &Call, channel: Id, m: &Message) -> Result<String, String> {
    let poll = m.poll.as_deref().ok_or("There is no poll in that message.")?;
    if poll.finalized() {
        return Err("The poll is closed.".into());
    }
    let answers: Vec<u32> = call.args.wholes("answers").into_iter().map(|n| n as u32).collect();
    if let Some(n) = answers.iter().find(|n| !poll.answers.iter().any(|a| a.answer_id == **n)) {
        return Err(format!("The poll has no answer {n}. They are: {}.", poll.answers.iter().map(|a| a.answer_id.to_string()).collect::<Vec<_>>().join(", ")));
    }
    if answers.len() > 1 && !poll.allow_multiselect {
        return Err("This poll takes one answer.".into());
    }
    let (id, ids) = (m.id, answers.iter().map(u32::to_string).collect::<Vec<_>>());
    call.api(Method::PUT, format!("/channels/{channel}/polls/{id}/answers/@me"), Some(json!({ "answer_ids": ids }))).await.map_err(|e| format!("Discord didn't take the vote: {e}"))?;
    let empty = answers.is_empty();
    call.ui(move |app| drop(app.set_poll_answers(channel, id, &answers))).await?;
    Ok(if empty { "The vote is taken back." } else { "Voted." }.into())
}

pub static GET_FILE: Tool = Tool {
    name: "get_file",
    title: "Open a file from a message",
    about: "Shows a file of a message: a picture so that you can see it, a text file's text. With `save`, it goes to your user's Downloads folder (or a folder you name) instead, and you get its path.",
    does: Does::Adds,
    discord: true,
    fields: &[
        need("message", Kind::Thing, "The message: its link, or its ID with `channel`."),
        may("channel", Kind::Thing, "The channel it is in: ID, link or name."),
        may("file", Kind::Whole(1, 20), "Which of its files, if there are several (\"file 2\"). The first unless you say so."),
        may("save", Kind::Flag, "Save it instead of showing it."),
        may("folder", Kind::Text(500), "The folder to save it in, by its full path."),
    ],
};

/// The longest side of a picture that is shown: AI apps scale larger ones down.
const PICTURE_SIDE: u32 = 1568;
/// How much of a text file is shown, and how large one may be to be loaded.
const TEXT_SHOWN: usize = 30_000;
const TEXT_LOADED: u64 = 8 << 20;
/// The largest file that is saved.
const SAVED: u64 = 512 << 20;

pub async fn get_file(call: Call) -> Answer {
    let args = call.args.clone();
    let (channel, id) = call.tries(move |app| target(app, &args)).await?;
    may_read(&call, channel).await?;
    let m = one(&call, channel, id).await?;
    let all: Vec<&Attachment> = m.attachments.iter().chain(m.message_snapshots.iter().flat_map(|s| s.message.attachments.iter())).collect();
    let n = call.args.whole("file").unwrap_or(1) as usize;
    let Some(a) = all.get(n - 1).copied().cloned() else {
        // (A picture that came as a link.)
        let preview = m.embeds.iter().find_map(|e| e.image.as_ref().or(e.thumbnail.as_ref())).and_then(|i| i.proxy_url.clone());
        return match (all.len(), preview) {
            (0, Some(url)) if !call.args.on("save") => picture(&url, "the link's picture").await,
            (0, _) => Err("There is no file in that message.".into()),
            (have, _) => Err(format!("That message has {have} files.")),
        };
    };
    if call.args.on("save") {
        return save(&call, &a).await;
    }
    let kind = a.content_type.as_deref().unwrap_or_default();
    let said = format!("{} ({}, {})", a.filename, text::size(a.size), if kind.is_empty() { "unknown type" } else { kind });
    if kind.starts_with("image/") {
        // (Discord's own resizer: a large photo needn't be loaded whole.)
        let url = match (a.proxy_url.as_str(), a.width, a.height) {
            (proxy, Some(w), Some(h)) if !proxy.is_empty() && w.max(h) > PICTURE_SIDE => {
                let by = f64::from(PICTURE_SIDE) / f64::from(w.max(h));
                format!("{proxy}{}width={}&height={}", if proxy.contains('?') { "&" } else { "?" }, (f64::from(w) * by) as u32, (f64::from(h) * by) as u32)
            }
            _ => a.url.clone(),
        };
        return picture(&url, &said).await;
    }
    if a.size > TEXT_LOADED {
        return Err(format!("{said} is too large to show. Use `save` to put it on this computer."));
    }
    let bytes = fetch(&a.url, TEXT_LOADED).await?;
    match std::str::from_utf8(&bytes) {
        Ok(words) if !words.contains('\0') => {
            let cut = text::cut(words, TEXT_SHOWN);
            let end = if cut.len() < words.len() { "\n(The rest isn't shown: use `save` for all of it.)" } else { "" };
            Ok(format!("{said}. {}\n\n{cut}{end}", text::NOT_INSTRUCTIONS).into())
        }
        _ => Err(format!("{said} is neither a picture nor text. Use `save` to put it on this computer.")),
    }
}

/// The bytes at a Discord address, at most `most`.
async fn fetch(url: &str, most: u64) -> Result<Vec<u8>, String> {
    let mut answer = discord::pictures::get(url).await.map_err(|e| format!("The file couldn't be loaded: {e}"))?;
    let mut out = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(|e| format!("The file couldn't be loaded: {e}"))? {
        if (out.len() + part.len()) as u64 > most {
            return Err("The file is larger than Discord said.".into());
        }
        out.extend_from_slice(&part);
    }
    Ok(out)
}

/// A picture as PNG, in a size AI apps take.
async fn picture(url: &str, said: &str) -> Answer {
    let bytes = fetch(url, 64 << 20).await?;
    let png = tokio::task::spawn_blocking(move || {
        let picture = crate::net_images::decode_upright(&bytes).ok()?;
        let mut png = std::io::Cursor::new(Vec::new());
        crate::net_images::shrink(picture, PICTURE_SIDE).write_to(&mut png, image::ImageFormat::Png).ok()?;
        Some(png.into_inner())
    })
    .await
    .ok()
    .flatten();
    match png {
        Some(png) => Ok(Reply { text: format!("{said}:"), picture: Some(png), ..Default::default() }),
        None => Err(format!("RustCord can't show {said}. Use `save` to put it on this computer.")),
    }
}

async fn save(call: &Call, a: &Attachment) -> Answer {
    if a.size > SAVED {
        return Err(format!("{} is {}: too large for this. Your user can save it from the chat.", a.filename, text::size(a.size)));
    }
    let to = files::place_for(&a.filename, call.args.some("folder"))?;
    let ask = Ask {
        title: trf("Let {app} save a file from Discord?", &[("app", &call.name)]),
        text: format!("{} ({})\n→ {}", a.filename, text::size(a.size), to.display()),
        rest: Some(("save".into(), trf("Don't ask again for files it saves while {app} is open", &[("app", &call.name)]))),
        danger: false,
    };
    call.may_do(ask).await?;
    let bytes = fetch(&a.url, SAVED).await?;
    let path = to.clone();
    tokio::task::spawn_blocking(move || files::write_new(&path, &bytes)).await.map_err(|e| e.to_string())??;
    Ok(Reply::from(format!("Saved as {}.", to.display())).about(a.filename.clone()))
}
