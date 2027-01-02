//! Where things are: the account, its servers, their channels, its chats.

use crate::app::RustCord;
use crate::mcp::schema::{may, need, Does, Kind, Tool};
use crate::mcp::server::{Answer, Call};
use crate::mcp::{find as named, text};
use discord::model::{channel_kind, permissions, Channel, Id};
use rencord::plugins::mcp_server::Mode;
use std::fmt::Write;

pub static GET_OVERVIEW: Tool = Tool {
    name: "get_overview",
    title: "Look around",
    about: "How things stand in RustCord: the account and its status, the servers and chats with something new, friend requests, the call it is in, and what is open in the window. A good first call.",
    does: Does::Looks,
    discord: true,
    fields: &[],
};

/// At most so many lines of each list in the overview.
const OVERVIEW_LINES: usize = 25;

pub async fn get_overview(call: Call) -> Answer {
    call.ui(|app| overview(app).into()).await
}

fn overview(app: &RustCord) -> String {
    let store = &app.store;
    let mut out = String::new();
    if let Some(me) = &store.me {
        let _ = writeln!(out, "Your user is {}.", text::person(me, &crate::streamer::name(me)));
    }
    let custom = store.my_custom.as_ref().map(|c| {
        let emoji = c.emoji_name.as_deref().map(|n| if c.emoji_id.is_some() { format!(":{n}: ") } else { format!("{n} ") });
        format!(", saying \"{}{}\"", emoji.unwrap_or_default(), c.text)
    });
    let _ = writeln!(out, "Status: {}{}. Their time is {} ({}).", store.my_status, custom.unwrap_or_default(), text::at(chrono::Utc::now()), text::zone());
    let _ = writeln!(out, "RustCord {}, which {}.", env!("CARGO_PKG_VERSION"), match app.mcp_mode() {
        Mode::Look => "lets AI apps only look: nothing that changes something works",
        Mode::Ask => "asks its user before a tool changes something or reads a private chat",
        Mode::All => "does what AI apps ask without asking its user, so be careful",
    });
    let _ = writeln!(out, "Open in the window: {}.", super::window::open_now(app));
    if let Some(v) = &app.voice {
        let mut with = people_in(app, v.channel);
        with.retain(|(id, _)| Some(*id) != store.me_id());
        let with: Vec<String> = with.into_iter().map(|(_, name)| name).collect();
        let _ = writeln!(
            out,
            "In a call: {}, {}{}{}.",
            text::channel(app, v.channel),
            if with.is_empty() { "alone".into() } else { format!("with {}", with.join(", ")) },
            if app.self_deaf { ", deafened" } else if app.self_mute { ", muted" } else { "" },
            if app.go_live.is_some() { ", sharing the screen" } else { "" },
        );
    }
    let servers: Vec<String> = store
        .guild_order
        .iter()
        .filter_map(|g| {
            let mentions = store.guild_mentions(*g);
            (mentions > 0 || store.guild_unread(*g)).then(|| format!("- {}{}", text::server(app, *g), pings(mentions)))
        })
        .collect();
    let _ = writeln!(out, "\n{} servers, {} with something new:", store.guild_order.len(), servers.len());
    lines(&mut out, servers, OVERVIEW_LINES, "list_servers");
    let chats: Vec<String> = store.dm_list().iter().filter(|c| store.is_unread(**c) || store.mentions(**c) > 0).map(|c| format!("- {}{}", text::channel(app, *c), pings(store.mentions(*c)))).collect();
    let _ = writeln!(out, "\n{} direct messages and groups, {} with something new:", store.dm_list().len(), chats.len());
    lines(&mut out, chats, OVERVIEW_LINES, "list_dms");
    let (requests, strangers) = (store.incoming_requests(), store.message_requests());
    let _ = writeln!(out, "\nFriend requests waiting: {requests}. Message requests: {strangers}.");
    out
}

fn pings(mentions: u32) -> String {
    match mentions {
        0 => String::new(),
        1 => ", 1 mention".into(),
        n => format!(", {n} mentions"),
    }
}

/// `all` under each other, `most` of them, and what `tool` would show.
fn lines(out: &mut String, all: Vec<String>, most: usize, tool: &str) {
    let more = all.len().saturating_sub(most);
    for line in all.into_iter().take(most) {
        out.push_str(&line);
        out.push('\n');
    }
    if more > 0 {
        let _ = writeln!(out, "- and {more} more ({tool} shows them)");
    }
}

/// Who is in a voice channel, with what they do there.
fn people_in(app: &RustCord, channel: Id) -> Vec<(Id, String)> {
    let guild = app.store.known_channel(channel).and_then(|c| c.guild_id);
    let users = app.store.voice_order(channel);
    users
        .iter()
        .map(|u| {
            let name = app.store.users.get(u).map_or_else(|| u.to_string(), |user| app.store.name_in(guild, Some(channel), user));
            let f = app.store.voice_flags_in(channel, *u);
            let mut does = Vec::new();
            if f.streaming {
                does.push("streaming");
            }
            if f.video {
                does.push("camera on");
            }
            if f.deafened {
                does.push("deafened");
            } else if f.muted {
                does.push("muted");
            }
            (*u, if does.is_empty() { name } else { format!("{name} ({})", does.join(", ")) })
        })
        .collect()
}

pub static LIST_SERVERS: Tool = Tool {
    name: "list_servers",
    title: "List servers",
    about: "All servers the account is in, in the window's order, with their IDs, size, and what is new in them.",
    does: Does::Looks,
    discord: true,
    fields: &[],
};

pub async fn list_servers(call: Call) -> Answer {
    call.ui(|app| {
        let store = &app.store;
        let mut out = format!("{} servers:\n", store.guild_order.len());
        for g in &store.guild_order {
            let Some(state) = store.guilds.get(g) else { continue };
            let _ = write!(out, "- {}", text::server(app, *g));
            if let Some(n) = state.guild.member_count {
                let _ = write!(out, ", {n} members");
            }
            if state.guild.owner_id == store.me_id() {
                out.push_str(", your user owns it");
            } else if store.has_perm(*g, permissions::MANAGE_GUILD) {
                out.push_str(", your user may manage it");
            }
            let folder = store.folder_of(*g).and_then(|f| store.folders.iter().find(|x| x.id == Some(f))).and_then(|f| f.name.as_deref()).filter(|n| !n.is_empty());
            if let Some(folder) = folder {
                let _ = write!(out, ", in the folder \"{folder}\"");
            }
            if store.guild_muted(*g) {
                out.push_str(", muted");
            }
            if store.guild_has_unread(*g) {
                out.push_str(", something new");
            }
            out.push_str(&pings(store.guild_mentions(*g)));
            if store.unavailable_guilds.contains(g) {
                out.push_str(", down for now, Discord says");
            }
            out.push('\n');
        }
        out.into()
    })
    .await
}

pub static LIST_CHANNELS: Tool = Tool {
    name: "list_channels",
    title: "List a server's channels",
    about: "The channels of a server that the account can see, by category, with their IDs, kinds, topics, what is new in them, who is in the voice channels, and the open threads the account follows.",
    does: Does::Looks,
    discord: true,
    fields: &[need("server", Kind::Thing, "The server: ID, link or name.")],
};

pub async fn list_channels(call: Call) -> Answer {
    let given = call.args.text("server").to_owned();
    call.tries(move |app| Ok(channels(app, named::server(app, &given)?).into())).await
}

/// A server's channels in the order its list has them, and under which
/// category each is.
pub fn in_order(app: &RustCord, guild: Id) -> Vec<(Option<Id>, Vec<&Channel>)> {
    let ids = app.store.guilds.get(&guild).map_or(&[][..], |g| g.channels.as_slice());
    let all: Vec<&Channel> = ids.iter().filter_map(|c| app.store.channels.get(c)).collect();
    let mut categories: Vec<&Channel> = all.iter().filter(|c| c.kind == channel_kind::GUILD_CATEGORY).copied().collect();
    categories.sort_by_key(|c| (c.position, c.id));
    let under = |category: Option<Id>| {
        let known = |p: Id| categories.iter().any(|c| c.id == p);
        let mut list: Vec<&Channel> = all
            .iter()
            .filter(|c| channel_kind::is_listed(c.kind) && c.kind != channel_kind::GUILD_CATEGORY && !channel_kind::is_thread(c.kind))
            .filter(|c| c.parent_id.filter(|p| known(*p)) == category)
            .copied()
            .collect();
        list.sort_by_key(|c| (channel_kind::is_voice(c.kind), c.position, c.id));
        list
    };
    let mut out = vec![(None, under(None))];
    out.extend(categories.iter().map(|c| (Some(c.id), under(Some(c.id)))));
    out
}

fn channels(app: &RustCord, guild: Id) -> String {
    let store = &app.store;
    let mut out = String::new();
    let (mut shown, mut hidden) = (0, 0);
    for (category, list) in in_order(app, guild) {
        let may_manage = store.has_perm(guild, permissions::MANAGE_CHANNELS);
        let visible: Vec<&Channel> = list.iter().filter(|c| store.can_view(c)).copied().collect();
        hidden += list.len() - visible.len();
        if let Some(c) = category {
            if visible.is_empty() && !may_manage {
                continue;
            }
            let _ = writeln!(out, "\n{} ({c}), category", text::channel_name(app, c));
        }
        for c in visible {
            shown += 1;
            let _ = write!(out, "- {} ({}), {}", text::channel_name(app, c.id), c.id, text::kind(c.kind));
            if store.is_private(c) {
                out.push_str(", private");
            }
            if c.nsfw {
                out.push_str(", age-restricted");
            }
            if !channel_kind::is_voice(c.kind) && !channel_kind::is_forum(c.kind) && !store.can_send(c) {
                out.push_str(", read only");
            }
            if c.rate_limit_per_user > 0 {
                let _ = write!(out, ", slowmode {} s", c.rate_limit_per_user);
            }
            if store.channel_muted(c.id) {
                out.push_str(", muted");
            }
            if store.is_unread(c.id) {
                out.push_str(", something new");
            }
            out.push_str(&pings(store.mentions(c.id)));
            if let Some(status) = store.voice_status_of(c).filter(|s| !s.is_empty()) {
                let _ = write!(out, ", status \"{}\"", text::short(status, 200));
            }
            let in_it: Vec<String> = people_in(app, c.id).into_iter().map(|(_, name)| name).collect();
            if !in_it.is_empty() {
                let _ = write!(out, ", in it: {}", in_it.join(", "));
            }
            if let Some(topic) = c.topic.as_deref().filter(|t| !t.trim().is_empty()) {
                let _ = write!(out, ". Topic: {}", text::short(topic, 160));
            }
            out.push('\n');
            let mut threads: Vec<&Channel> = store.joined_threads.iter().filter_map(|t| store.channels.get(t)).filter(|t| t.parent_id == Some(c.id) && !t.archived()).collect();
            threads.sort_by_key(|t| std::cmp::Reverse(t.last_message_id.unwrap_or(t.id)));
            for t in threads {
                let _ = writeln!(out, "  - {} ({}), thread your user follows{}", text::channel_name(app, t.id), t.id, if store.is_unread(t.id) { ", something new" } else { "" });
            }
        }
    }
    let hidden = if hidden > 0 { format!(", and {hidden} that it may not see") } else { String::new() };
    format!("{}: {shown} channels{hidden}.\n{out}", text::server(app, guild))
}

pub static LIST_DMS: Tool = Tool {
    name: "list_dms",
    title: "List direct messages",
    about: "The account's open direct messages and groups, newest first, with their IDs, who is in them and which have something new; and the message requests of strangers.",
    does: Does::Looks,
    discord: true,
    fields: &[may("limit", Kind::Whole(1, 300), "How many at most. 50 unless you say so.")],
};

pub async fn list_dms(call: Call) -> Answer {
    let limit = call.args.whole("limit").unwrap_or(50) as usize;
    call.ui(move |app| {
        let store = &app.store;
        let all = store.dm_list();
        let mut out = format!("{} direct messages and groups:\n", all.len());
        for id in all.iter().take(limit) {
            let Some(c) = store.channels.get(id) else { continue };
            let _ = write!(out, "- {} ({id})", text::channel_name(app, *id));
            if c.kind == channel_kind::GROUP_DM {
                let names: Vec<String> = c.recipients.iter().map(|u| text::person(u, &store.name_in(None, Some(*id), u))).collect();
                let _ = write!(out, ", group of {}: {}", names.len() + 1, names.join(", "));
            } else if let Some(u) = c.recipients.first() {
                let _ = write!(out, ", with {}, {}", text::person(u, &store.name_in(None, None, u)), store.status_of(u.id));
            }
            if let Some(last) = c.last_message_id {
                let _ = write!(out, ", last message {}", text::made(last));
            }
            if store.is_pinned_channel(*id) {
                out.push_str(", pinned");
            }
            if store.channel_muted(*id) {
                out.push_str(", muted");
            }
            if store.is_unread(*id) {
                out.push_str(", something new");
            }
            out.push_str(&pings(store.mentions(*id)));
            out.push('\n');
        }
        if all.len() > limit {
            let _ = writeln!(out, "- and {} older ones", all.len() - limit);
        }
        let requests: Vec<&Channel> = store.channels.private().filter(|c| c.is_message_request).collect();
        if !requests.is_empty() {
            let _ = writeln!(out, "\nMessage requests, which your user hasn't accepted:");
            for c in requests {
                let _ = writeln!(out, "- {} ({}){}", text::channel_name(app, c.id), c.id, if c.is_spam { ", which Discord takes for spam" } else { "" });
            }
        }
        out.into()
    })
    .await
}

pub static FIND: Tool = Tool {
    name: "find",
    title: "Find something by name",
    about: "Looks for servers, channels, threads, direct messages, people and roles with a name like this among everything RustCord knows, and gives their IDs. For what somebody wrote, use search_messages.",
    does: Does::Looks,
    discord: true,
    fields: &[
        need("name", Kind::Text(100), "The name, or a part of it. Capitals don't matter."),
        may("kind", Kind::OneOf(&["server", "channel", "dm", "person", "role"]), "Only this kind."),
        may("server", Kind::Thing, "Only in this server: ID, link or name."),
    ],
};

/// How many of each kind are named.
const FOUND: usize = 25;

pub async fn find(call: Call) -> Answer {
    let args = call.args.clone();
    call.tries(move |app| {
        let store = &app.store;
        let server = args.some("server").map(|s| named::server(app, s)).transpose()?;
        let kind = args.some("kind");
        // (A dash in a channel's name stands for a space.)
        let spaced = |name: &str| name.to_lowercase().replace(['-', '_'], " ");
        let wanted = spaced(args.text("name").trim().trim_start_matches(['#', '@']));
        if wanted.is_empty() {
            return Err("`name` is empty.".into());
        }
        // 0: the name itself, 1: starts with it, 2: has it somewhere.
        let rank = |name: &str| {
            let name = spaced(name);
            if name == wanted {
                Some(0)
            } else if name.starts_with(&wanted) {
                Some(1)
            } else {
                name.contains(&wanted).then_some(2)
            }
        };
        let mut out = String::new();
        let mut part = |of: &str, title: &str, mut found: Vec<(usize, String)>| {
            if kind.is_some_and(|k| k != of) || found.is_empty() {
                return;
            }
            found.sort();
            let _ = writeln!(out, "{title}:");
            let all = found.len();
            for (_, line) in found.into_iter().take(FOUND) {
                let _ = writeln!(out, "- {line}");
            }
            if all > FOUND {
                let _ = writeln!(out, "- and {} more: give a longer part of the name", all - FOUND);
            }
        };
        if server.is_none() {
            part("server", "Servers", store.guild_order.iter().filter_map(|g| Some((rank(&store.guilds.get(g)?.guild.name)?, text::server(app, *g)))).collect());
        }
        let in_server = |c: &&Channel| c.guild_id.is_some_and(|g| server.is_none_or(|s| s == g));
        let found = store.channels.values().filter(in_server).filter(|c| channel_kind::is_thread(c.kind) || channel_kind::is_listed(c.kind)).filter(|c| store.can_view(c));
        // (The channels first.)
        let of_channel = |c: &Channel| Some(rank(&store.label(c))? + if channel_kind::is_thread(c.kind) { 3 } else { 0 });
        part("channel", "Channels and threads", found.filter_map(|c| Some((of_channel(c)?, format!("{}, {}", text::channel(app, c.id), text::kind(c.kind))))).collect());
        if server.is_none() {
            let chats = store.channels.private().filter_map(|c| {
                let names = c.recipients.iter().flat_map(|u| [Some(u.username.clone()), u.global_name.clone()]).flatten().chain([store.label(c)]);
                let best = names.filter_map(|n| rank(&n)).min()?;
                Some((best, format!("{}, {}", text::channel(app, c.id), text::kind(c.kind))))
            });
            part("dm", "Direct messages and groups", chats.collect());
        }
        let people = store.users.values().filter(|u| server.is_none_or(|g| store.knows_member(g, u.id))).filter_map(|u| {
            let shown = store.name_in(server, None, u);
            let names = [Some(u.username.clone()), u.global_name.clone(), Some(shown.clone())];
            let best = names.into_iter().flatten().filter_map(|n| rank(&n)).min()?;
            Some((best, text::person(u, &shown)))
        });
        part("person", "People", people.collect());
        let roles = store.guild_order.iter().filter(|g| server.is_none_or(|s| s == **g)).filter_map(|g| store.guilds.get(g)).flat_map(|g| g.guild.roles.iter().map(move |r| (g.guild.id, r)));
        part("role", "Roles", roles.filter_map(|(g, r)| Some((rank(&r.name)?, format!("{} ({}) in {}", r.name, r.id, text::server(app, g))))).collect());
        if out.is_empty() {
            let more = if kind == Some("person") || kind.is_none() { " People RustCord hasn't come across yet aren't known to it: list_members with a server and a name asks Discord." } else { "" };
            return Ok(format!("Nothing here is called anything like \"{}\".{more}", args.text("name")).into());
        }
        Ok(out.into())
    })
    .await
}
