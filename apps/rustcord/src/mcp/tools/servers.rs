//! Servers: looking at one, making, joining and leaving one, and invites.
//! (Changing one is in server_edit.rs.)

use super::people::named_roles;
use crate::app::RustCord;
use crate::backend::{Command, Event};
use crate::features::AddServerRequest;
use crate::i18n::{tr, trf};
use crate::invites::{Answer as Looked, State};
use crate::mcp::pace::Pace;
use crate::mcp::schema::{may, need, Does, Kind, Tool};
use crate::mcp::server::{Answer, Call, Reply};
use crate::mcp::{files, find as named, text, Ask};
use crate::ui::lock_window::Risky;
use crate::ui::server_settings::{audit_action, overwrites_synced};
use discord::http::{invite_code, InviteRequest};
use discord::model::{channel_kind, permissions, Id, User};
use serde::Deserialize;
use serde_json::Value;
use std::fmt::Write;
use std::time::Duration;

/// Discord's names for the permissions, by their bit.
pub const PERMISSIONS: [&str; 53] = [
    "CREATE_INSTANT_INVITE",
    "KICK_MEMBERS",
    "BAN_MEMBERS",
    "ADMINISTRATOR",
    "MANAGE_CHANNELS",
    "MANAGE_GUILD",
    "ADD_REACTIONS",
    "VIEW_AUDIT_LOG",
    "PRIORITY_SPEAKER",
    "STREAM",
    "VIEW_CHANNEL",
    "SEND_MESSAGES",
    "SEND_TTS_MESSAGES",
    "MANAGE_MESSAGES",
    "EMBED_LINKS",
    "ATTACH_FILES",
    "READ_MESSAGE_HISTORY",
    "MENTION_EVERYONE",
    "USE_EXTERNAL_EMOJIS",
    "VIEW_GUILD_INSIGHTS",
    "CONNECT",
    "SPEAK",
    "MUTE_MEMBERS",
    "DEAFEN_MEMBERS",
    "MOVE_MEMBERS",
    "USE_VAD",
    "CHANGE_NICKNAME",
    "MANAGE_NICKNAMES",
    "MANAGE_ROLES",
    "MANAGE_WEBHOOKS",
    "MANAGE_GUILD_EXPRESSIONS",
    "USE_APPLICATION_COMMANDS",
    "REQUEST_TO_SPEAK",
    "MANAGE_EVENTS",
    "MANAGE_THREADS",
    "CREATE_PUBLIC_THREADS",
    "CREATE_PRIVATE_THREADS",
    "USE_EXTERNAL_STICKERS",
    "SEND_MESSAGES_IN_THREADS",
    "USE_EMBEDDED_ACTIVITIES",
    "MODERATE_MEMBERS",
    "VIEW_CREATOR_MONETIZATION_ANALYTICS",
    "USE_SOUNDBOARD",
    "CREATE_GUILD_EXPRESSIONS",
    "CREATE_EVENTS",
    "USE_EXTERNAL_SOUNDS",
    "SEND_VOICE_MESSAGES",
    "",
    "SET_VOICE_CHANNEL_STATUS",
    "SEND_POLLS",
    "USE_EXTERNAL_APPS",
    "PIN_MESSAGES",
    "BYPASS_SLOWMODE",
];

/// The permissions with these names.
pub fn permission_bits(names: &[String]) -> Result<u64, String> {
    let mut bits = 0;
    for name in names {
        let plain = name.trim().to_uppercase().replace([' ', '-'], "_");
        match PERMISSIONS.iter().position(|p| *p == plain && !p.is_empty()) {
            Some(i) => bits |= 1 << i,
            None => return Err(format!("there is no permission \"{name}\". These are all: {}.", permission_names(u64::MAX))),
        }
    }
    Ok(bits)
}

/// The names of the permissions in `bits`.
pub fn permission_names(bits: u64) -> String {
    let names: Vec<&str> = PERMISSIONS.iter().enumerate().filter(|(i, name)| bits & (1 << i) != 0 && !name.is_empty()).map(|(_, name)| *name).collect();
    if names.is_empty() { "none".into() } else { names.join(", ") }
}

pub static GET_SERVER: Tool = Tool {
    name: "get_server",
    title: "Look at a server",
    about: "A part of a server: its settings and what your user may do there, its roles with their permissions, one channel's settings and who may do what in it, emojis, stickers, sounds, events, invites, webhooks, bans or the audit log. Channels are in list_channels and people in list_members. Discord gives some parts only to those who may manage them.",
    does: Does::Looks,
    discord: true,
    fields: &[
        need("server", Kind::Thing, "The server: ID or name."),
        may("what", Kind::OneOf(&["overview", "roles", "channel", "emojis", "stickers", "sounds", "events", "invites", "webhooks", "bans", "audit_log"]), "Which part: `overview` unless you say so."),
        may("channel", Kind::Thing, "With `channel`: which one."),
        may("limit", Kind::Whole(1, 200), "For `bans` and `audit_log`: at most how many, 50 unless you say so."),
    ],
};

pub async fn get_server(call: Call) -> Answer {
    let args = call.args.clone();
    let what = call.args.some("what").unwrap_or("overview").to_owned();
    let limit = call.args.whole("limit").unwrap_or(50);
    let guild = call.tries(move |app| named::server(app, args.text("server"))).await?;
    let path = match what.as_str() {
        "sounds" => "soundboard-sounds".to_owned(),
        "invites" | "webhooks" => what.clone(),
        "bans" => format!("bans?limit={limit}"),
        "audit_log" => format!("audit-logs?limit={}", limit.min(100)),
        "channel" => {
            let args = call.args.clone();
            return call
                .tries(move |app| {
                    let c = named::channel(app, args.some("channel").ok_or("Say which `channel`.")?, Some(guild)).or_else(|e| named::category(app, args.text("channel"), guild).map_err(|_| e))?;
                    Ok(channel(app, guild, c).into())
                })
                .await;
        }
        _ => return call.ui(move |app| part(app, guild, &what).into()).await,
    };
    let found = call.get(format!("/guilds/{guild}/{path}")).await.map_err(|e| format!("Discord didn't give that (your user may not be allowed to see it): {e}"))?;
    call.ui(move |app| {
        let (count, lines) = match what.as_str() {
            "sounds" => listed(&found["items"], |v| sound(app, v)),
            "invites" => listed(&found, |v| invite(app, v)),
            "webhooks" => listed(&found, |v| webhook(app, v)),
            "bans" => listed(&found, |v| format!("{}{}", user(v), v["reason"].as_str().map(|r| format!(": {}", text::short(r, 200))).unwrap_or_default())),
            _ => listed(&found["audit_log_entries"], |v| audit(app, v, &found["users"])),
        };
        format!("{} of {}: {count}. Times in {}.\n{lines}", what.replace('_', " "), text::server(app, guild), text::zone()).into()
    })
    .await
}

/// A list from Discord, a line for each.
fn listed(list: &Value, line: impl Fn(&Value) -> String) -> (usize, String) {
    let all = list.as_array().map(Vec::as_slice).unwrap_or_default();
    (all.len(), all.iter().map(|v| format!("- {}\n", line(v))).collect())
}

fn user(v: &Value) -> String {
    User::deserialize(&v["user"]).map_or_else(|_| "somebody".into(), |u| text::person(&u, u.display_name()))
}

fn named_by(v: &Value, key: &str) -> String {
    User::deserialize(&v[key]).map(|u| format!(", by @{} ({})", u.username, u.id)).unwrap_or_default()
}

fn sound(app: &RustCord, v: &Value) -> String {
    let emoji = v["emoji_name"].as_str().map(|e| format!(" {e}")).unwrap_or_default();
    let by = Id::from_value(&v["user_id"]).or(Id::from_value(&v["user"]["id"])).map(|u| format!(", by {}", text::person_by_id(app, u))).unwrap_or_default();
    format!("\"{}\" ({}){emoji}, volume {:.0} %{by}", text::short(v["name"].as_str().unwrap_or_default(), 60), v["sound_id"].as_str().unwrap_or_default(), v["volume"].as_f64().unwrap_or(1.0) * 100.0)
}

fn invite(app: &RustCord, v: &Value) -> String {
    let channel = Id::from_value(&v["channel"]["id"]).map(|c| text::channel_name(app, c)).unwrap_or_default();
    let uses = match v["max_uses"].as_u64() {
        Some(most) if most > 0 => format!("{} of {most} uses", v["uses"].as_u64().unwrap_or(0)),
        _ => format!("{} uses", v["uses"].as_u64().unwrap_or(0)),
    };
    let ends = v["expires_at"].as_str().map_or_else(|| "never ends".into(), |t| format!("ends {}", text::time(t)));
    format!("https://discord.gg/{} to {channel}: {uses}, {ends}{}", v["code"].as_str().unwrap_or_default(), named_by(v, "inviter"))
}

fn webhook(app: &RustCord, v: &Value) -> String {
    let channel = Id::from_value(&v["channel_id"]).map(|c| text::channel(app, c)).unwrap_or_default();
    // (Its address isn't said: whoever has it can write there.)
    format!("\"{}\" ({}) for {channel}{}", text::short(v["name"].as_str().unwrap_or_default(), 80), v["id"].as_str().unwrap_or_default(), named_by(v, "user"))
}

/// One line of the audit log: who did what to whom.
fn audit(app: &RustCord, v: &Value, users: &Value) -> String {
    let person = |id: &Value| -> Option<String> {
        let id = Id::from_value(id)?;
        let named = users.as_array()?.iter().find(|u| Id::from_value(&u["id"]) == Some(id)).and_then(|u| u["username"].as_str());
        Some(named.map_or_else(|| text::person_by_id(app, id), |n| format!("@{n} ({id})")))
    };
    let made = Id::from_value(&v["id"]).map(text::made).unwrap_or_default();
    let what = audit_action(v["action_type"].as_u64().unwrap_or_default());
    let target = Id::from_value(&v["target_id"]).map(|id| {
        let role = app.store.guilds.values().find_map(|g| g.guild.roles.iter().find(|r| r.id == id)).map(|r| format!("the role {}", text::short(&r.name, 60)));
        let channel = app.store.channels.contains_key(&id).then(|| text::channel_name(app, id));
        person(&v["target_id"]).filter(|_| app.store.users.contains_key(&id) || role.is_none() && channel.is_none()).or(role).or(channel).unwrap_or_else(|| id.to_string())
    });
    let changes: Vec<String> = v["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let short = |v: &Value| if v.is_null() { "nothing".to_owned() } else { text::short(&v.as_str().map_or_else(|| v.to_string(), str::to_owned), 80) };
            Some(format!("{}: {} → {}", c["key"].as_str()?, short(&c["old_value"]), short(&c["new_value"])))
        })
        .collect();
    let mut line = format!("[{made}] {} {what}{}", person(&v["user_id"]).unwrap_or_else(|| "Discord".into()), target.map(|t| format!(" → {t}")).unwrap_or_default());
    if !changes.is_empty() {
        let _ = write!(line, " ({})", text::short(&changes.join("; "), 400));
    }
    if let Some(reason) = v["reason"].as_str() {
        let _ = write!(line, ", reason: {}", text::short(reason, 200));
    }
    line
}

/// What RustCord knows of a server without asking.
fn part(app: &RustCord, guild: Id, what: &str) -> String {
    let store = &app.store;
    let Some(state) = store.guilds.get(&guild) else { return String::new() };
    let g = &state.guild;
    let mut out = format!("{}. ", text::server(app, guild));
    match what {
        "roles" => {
            let mut roles: Vec<_> = g.roles.iter().collect();
            roles.sort_by_key(|r| (std::cmp::Reverse(r.position), r.id));
            let _ = writeln!(out, "Roles: {}, the highest first. Everybody has @everyone.", roles.len());
            for r in roles {
                let mut about = Vec::new();
                if r.color != 0 {
                    about.push(format!("#{:06X}", r.color));
                }
                let flags = [(r.hoist, "shown apart"), (r.mentionable, "anyone may mention it"), (r.managed, "managed by an app or Discord"), (r.is_linked(), "linked to an account"), (r.id != guild && app.mod_can_give(guild, r), "your user can give it")];
                about.extend(flags.into_iter().filter(|(on, _)| *on).map(|(_, words)| words.to_owned()));
                let bits = r.permission_bits();
                let may = if bits & permissions::ADMINISTRATOR != 0 { "ADMINISTRATOR (everything)".into() } else { permission_names(bits) };
                let _ = writeln!(out, "- {} ({}){}{}: {may}", text::short(&r.name, 100), r.id, if about.is_empty() { "" } else { ", " }, about.join(", "));
            }
        }
        "emojis" => {
            let _ = writeln!(out, "Emojis: {}.", g.emojis.len());
            for e in &g.emojis {
                let _ = writeln!(out, "- :{}: ({}){}", e.name.as_deref().unwrap_or_default(), e.id.map(|i| i.to_string()).unwrap_or_default(), if e.animated { ", animated" } else { "" });
            }
        }
        "stickers" => {
            let _ = writeln!(out, "Stickers: {}.", g.stickers.len());
            for s in &g.stickers {
                let _ = writeln!(out, "- \"{}\" ({})", text::short(&s.name, 60), s.id);
            }
        }
        "events" => {
            let events = store.guild_events(guild);
            let _ = writeln!(out, "Events: {}. Times in {}.", events.len(), text::zone());
            for e in events {
                let place = e.channel_id.map_or_else(|| e.location.clone(), |c| text::channel(app, c));
                let when = |t: Option<chrono::DateTime<chrono::Utc>>| t.map(text::at).unwrap_or_else(|| "?".into());
                let _ = writeln!(
                    out,
                    "- \"{}\" ({}){}: {}{}, at {}{}",
                    text::short(&e.name, 100),
                    e.id,
                    if e.status == 2 { ", on now" } else { "" },
                    when(e.start),
                    e.end.map(|t| format!(" until {}", text::at(t))).unwrap_or_default(),
                    text::short(&place, 120),
                    if e.description.trim().is_empty() { String::new() } else { format!(". {}", text::short(&e.description, 200)) },
                );
            }
        }
        _ => {
            let me = store.me_id();
            let people = g.member_count.map(|n| format!("{n} members, ")).unwrap_or_default();
            let kinds = |f: &dyn Fn(u8) -> bool| state.channels.iter().filter(|c| store.channels.get(c).is_some_and(|c| f(c.kind))).count();
            let _ = writeln!(out, "Made {}. {people}owner: {}.", text::made(guild), g.owner_id.map_or_else(|| "unknown".into(), |o| text::person_by_id(app, o)));
            let _ = writeln!(
                out,
                "{} text and {} voice channels in {} categories, {} roles, {} emojis, {} stickers, {} events.",
                kinds(&|k| !channel_kind::is_voice(k) && k != channel_kind::GUILD_CATEGORY && !channel_kind::is_thread(k)),
                kinds(&channel_kind::is_voice),
                kinds(&|k| k == channel_kind::GUILD_CATEGORY),
                g.roles.len(),
                g.emojis.len(),
                g.stickers.len(),
                store.guild_events(guild).len()
            );
            let _ = writeln!(out, "Boost level {} with {} boosts.", g.premium_tier.unwrap_or(0), g.premium_subscription_count.unwrap_or(0));
            let verify = ["none", "low (verified email)", "medium (5 minutes old account)", "high (10 minutes in the server)", "highest (verified phone)"];
            let _ = writeln!(out, "Verification level: {}.", verify.get(usize::from(g.verification_level)).unwrap_or(&"none"));
            for (what, channel) in [("Rules", g.rules_channel_id), ("Inactive people go to", g.afk_channel_id)] {
                if let Some(c) = channel {
                    let _ = writeln!(out, "{what}: {}.", text::channel(app, c));
                }
            }
            if let Some(tag) = g.tag() {
                let _ = writeln!(out, "Server tag: {}.", tag.0);
            }
            if g.has_feature("COMMUNITY") {
                out.push_str("It is a community server.\n");
            }
            let perms = store.guild_perms(guild);
            let may = if g.owner_id == me { "everything, as the owner".into() } else if perms & permissions::ADMINISTRATOR != 0 { "everything, as an administrator".into() } else { permission_names(perms) };
            let mine = me.and_then(|me| store.members.get(&(guild, me))).map(|m| named_roles(app, guild, &m.roles, true)).unwrap_or_default();
            let _ = writeln!(out, "Your user's roles: {}.\nYour user may: {may}.", if mine.is_empty() { "none" } else { &mine });
        }
    }
    out
}

/// A channel's settings, and who may do what in it.
fn channel(app: &RustCord, guild: Id, id: Id) -> String {
    let store = &app.store;
    let Some(c) = store.channels.get(&id) else { return String::new() };
    let mut out = format!("{}, {}", text::channel(app, id), text::kind(c.kind));
    if let Some(p) = c.parent_id {
        let _ = write!(out, ", in the category {}", text::channel_name(app, p));
    }
    out.push_str(".\n");
    let mut say = |what: &str, value: String| {
        let _ = writeln!(out, "{what}: {value}");
    };
    if let Some(topic) = c.topic.as_deref().filter(|t| !t.trim().is_empty()) {
        say("Topic", text::short(topic, 600));
    }
    if c.rate_limit_per_user > 0 {
        say("Slowmode", format!("{} seconds", c.rate_limit_per_user));
    }
    if c.nsfw {
        say("Age-restricted", "yes".into());
    }
    if channel_kind::is_voice(c.kind) {
        say("User limit", if c.user_limit == 0 { "none".into() } else { c.user_limit.to_string() });
        say("Bitrate", format!("{} kbps", c.bitrate.unwrap_or(64_000) / 1000));
        say("Region", c.rtc_region.clone().unwrap_or_else(|| "automatic".into()));
    }
    if !c.available_tags.is_empty() {
        say("Tags for posts", c.available_tags.iter().map(|t| format!("{} ({})", text::short(&t.name, 30), t.id)).collect::<Vec<_>>().join(", "));
    }
    say("Your user may", permission_names(store.channel_perms(c).unwrap_or_else(|| store.guild_perms(guild))));
    let parent = c.parent_id.and_then(|p| store.channels.get(&p));
    if c.permission_overwrites.is_empty() {
        say("Permissions of its own", "none: the roles' permissions count".into());
    } else {
        let same = parent.is_some_and(|p| overwrites_synced(&p.permission_overwrites, &c.permission_overwrites));
        let _ = writeln!(out, "Permissions of its own{}:", if same { " (the same as its category's)" } else { "" });
        for o in &c.permission_overwrites {
            let who = if o.is_member() { text::person_by_id(app, o.id) } else if o.id == guild { "@everyone".into() } else { format!("the role {} ({})", store.role_name(Some(guild), o.id).map(|n| text::short(&n, 60)).unwrap_or_default(), o.id) };
            let _ = writeln!(out, "- {who}: allowed {}; denied {}", permission_names(o.allow_bits()), permission_names(o.deny_bits()));
        }
    }
    out
}

pub static CREATE_SERVER: Tool = Tool {
    name: "create_server",
    title: "Create a server",
    about: "Makes a new server that your user owns. It starts with a general text and voice channel; edit_server adds the rest.",
    does: Does::Adds,
    discord: true,
    fields: &[
        need("name", Kind::Text(100), "Its name, 2 to 100 characters."),
        may("picture", Kind::Text(500), "Its icon: the full path of an image file on this computer."),
    ],
};

pub async fn create_server(call: Call) -> Answer {
    let name = call.args.text("name").trim().to_owned();
    if name.chars().count() < 2 {
        return Err("A server's name has at least 2 characters.".into());
    }
    let icon = match call.args.some("picture") {
        Some(p) => Some(files::picture(p, 1024, 8 << 20).await?),
        None => None,
    };
    let body = crate::ui::add_server::new_server(0, &name, icon);
    let ask = Ask { title: trf("Let {app} create a server?", &[("app", &call.name)]), text: name, rest: None, danger: false };
    call.may_do(ask).await?;
    call.pace(Pace::NewServer).await?;
    add(&call, AddServerRequest::Create(body)).await
}

/// Makes or joins a server, and waits until RustCord has it.
async fn add(call: &Call, request: AddServerRequest) -> Answer {
    let answer = call
        .after(
            Duration::from_secs(10 * 60),
            move |app| {
                app.backend.send(Command::AddServer(request));
                Ok(())
            },
            |event| match event {
                Event::AddServer { result, .. } => Some(Ok(result.clone())),
                // (A server that takes applications.)
                Event::InviteApplication { .. } => Some(Err(())),
                _ => None,
            },
        )
        .await?;
    let guild = match answer {
        Some(Ok(Ok(guild))) => guild,
        Some(Ok(Err(e))) => return Err(format!("Discord refused: {e}")),
        Some(Err(())) => return Ok("The server takes applications: RustCord shows your user the form.".into()),
        None => return Err("Discord hasn't answered yet. Look at list_servers before you try again.".into()),
    };
    call.until(Duration::from_secs(10), move |app| app.store.guilds.contains_key(&guild).then_some(())).await?;
    let place = call.ui(move |app| text::server(app, guild)).await?;
    Ok(Reply::from(format!("Your user is in {place} now.")).about(place))
}

pub static LOOK_UP_INVITE: Tool = Tool {
    name: "look_up_invite",
    title: "Look up an invite",
    about: "Where an invite leads, without using it: the server or group, how many people are there, who made it, and whether your user is in it already.",
    does: Does::Looks,
    discord: true,
    fields: &[need("invite", Kind::Text(200), "The invite link or its code.")],
};

pub async fn look_up_invite(call: Call) -> Answer {
    let (_, about) = look_up(&call).await?;
    Ok(about.into())
}

/// The code of the invite it is about, and what it says.
async fn look_up(call: &Call) -> Result<(String, String), String> {
    let code = invite_code(call.args.text("invite")).ok_or("That is no invite: it looks like https://discord.gg/abcdef.")?;
    call.pace(Pace::Profile).await?;
    let key = code.clone();
    let answer: Option<Looked> = call
        .after(
            Duration::from_secs(20),
            {
                let key = key.clone();
                move |app| {
                    let path = crate::invites::lookup_path(&key).ok_or("That is no invite.")?;
                    app.backend.send(Command::LookupInvite { key, path, card: false });
                    Ok(())
                }
            },
            move |event| match event {
                Event::InviteLookedUp { key: k, answer } if *k == key => Some(answer.clone()),
                _ => None,
            },
        )
        .await?;
    let found = match answer.as_ref().map(Looked::state) {
        Some(State::Resolved(found)) => found,
        Some(State::Expired) => return Err("The invite has ended, is used up, or never existed.".into()),
        Some(State::Banned) => return Err("Your user is banned from that server.".into()),
        Some(State::Error { message, .. }) => return Err(format!("Discord didn't say where it leads: {message}")),
        _ => return Err("Discord didn't answer.".into()),
    };
    let about = call
        .ui(move |app| {
            let mut out = match (&found.guild, &found.channel) {
                (Some(g), c) => {
                    let inside = if app.store.guilds.contains_key(&g.id) { "; your user is in it already" } else { "" };
                    let to = c.as_ref().and_then(|c| c.name.as_deref()).map(|n| format!(", to #{}", text::short(n, 60))).unwrap_or_default();
                    format!("An invite to the server {} ({}){to}{inside}.", text::short(&g.name, 100), g.id)
                }
                (None, Some(c)) => format!("An invite to the group {} ({}).", c.name.as_deref().map_or_else(|| c.recipients.join(", "), |n| text::short(n, 100)), c.id),
                _ => "An invite to become friends.".into(),
            };
            if let (Some(all), Some(online)) = (found.members, found.online) {
                let _ = write!(out, " {all} members, {online} online.");
            }
            if let Some(d) = found.guild.as_ref().and_then(|g| g.description.as_deref()) {
                let _ = write!(out, " It says about itself: {}", text::short(d, 300));
            }
            if let Some(u) = &found.inviter {
                let _ = write!(out, " Made by {}.", text::person(u, u.display_name()));
            }
            out
        })
        .await?;
    Ok((code, about))
}

pub static JOIN_SERVER: Tool = Tool {
    name: "join_server",
    title: "Join a server",
    about: "Joins a server by its invite. Only for servers your user asked to join: Discord locks accounts that join many.",
    does: Does::Adds,
    discord: true,
    fields: &[need("invite", Kind::Text(200), "The invite link or its code.")],
};

pub async fn join_server(call: Call) -> Answer {
    let (code, about) = look_up(&call).await?;
    if !about.contains(" the server ") || about.contains("is in it already") {
        return Err(format!("{about} There is nothing to join."));
    }
    // (Said to your user in the window too, as when they join one themselves.)
    if call.ui(RustCord::limited_first).await? {
        return Err("Discord has limited what this account can do, so it can't join servers now. RustCord's window tells your user more.".into());
    }
    let ask = Ask { title: trf("Let {app} join a server with your account?", &[("app", &call.name)]), text: about, rest: None, danger: false };
    call.may_do(ask).await?;
    call.pace(Pace::JoinServer).await?;
    let input = call.args.text("invite").trim().to_owned();
    let request = call
        .ui(move |app| {
            app.did_risky(Risky::Join);
            app.joining_server(&code);
            AddServerRequest::Join { code, input, session: app.gateway_session.clone() }
        })
        .await?;
    add(&call, request).await
}

pub static LEAVE_SERVER: Tool = Tool {
    name: "leave_server",
    title: "Leave a server",
    about: "Takes your user out of a server. They need a new invite to come back.",
    does: Does::Removes,
    discord: true,
    fields: &[need("server", Kind::Thing, "The server: ID or name.")],
};

pub async fn leave_server(call: Call) -> Answer {
    let args = call.args.clone();
    let (guild, place) = call
        .tries(move |app| {
            let guild = named::server(app, args.text("server"))?;
            if app.store.guilds.get(&guild).is_some_and(|g| g.guild.owner_id == app.store.me_id()) {
                return Err("Your user owns that server, so they can't leave it. They can hand it over or delete it in Server Settings.".into());
            }
            Ok((guild, text::server(app, guild)))
        })
        .await?;
    let ask = Ask { title: trf("Let {app} take you out of a server?", &[("app", &call.name)]), text: format!("{}: {place}", tr("Leave Server")), rest: None, danger: true };
    call.may_do(ask).await?;
    call.pace(Pace::Change).await?;
    call.ui(move |app| {
        app.social_own(guild);
        app.backend.send(Command::LeaveGuild(guild));
    })
    .await?;
    match call.until(Duration::from_secs(20), move |app| (!app.store.guilds.contains_key(&guild)).then_some(())).await? {
        Some(()) => Ok(Reply::from("Left the server.").about(place)),
        None => Err("Discord didn't confirm it. RustCord's window may say why.".into()),
    }
}

pub static CREATE_INVITE: Tool = Tool {
    name: "create_invite",
    title: "Create an invite",
    about: "Makes an invite link to a server and gives it. To send it to somebody, put it into a message.",
    does: Does::Adds,
    discord: true,
    fields: &[
        need("server", Kind::Thing, "The server: ID or name."),
        may("channel", Kind::Thing, "Where it leads: ID or name. The first channel your user can invite to unless you say so."),
        may("hours", Kind::Whole(0, 168), "How long it is good for: 168 (a week) unless you say so, 0 for ever."),
        may("uses", Kind::Whole(0, 100), "How often it can be used: 0, without end, unless you say so."),
        may("visit", Kind::Flag, "Who joins with it leaves again when they go offline, unless they got a role."),
    ],
};

pub async fn create_invite(call: Call) -> Answer {
    let args = call.args.clone();
    let (channel, place) = call
        .tries(move |app| {
            let guild = named::server(app, args.text("server"))?;
            let may = |c: &discord::model::Channel| app.store.channel_perms(c).unwrap_or_else(|| app.store.guild_perms(guild)) & permissions::CREATE_INSTANT_INVITE != 0;
            let channel = match args.some("channel") {
                Some(c) => named::channel(app, c, Some(guild))?,
                None => app.store.first_text_channel(Some(guild)).ok_or("Your user can't see any channel there.")?,
            };
            if !app.store.channels.get(&channel).is_some_and(may) {
                return Err("Your user may not make invites there.".into());
            }
            Ok((channel, text::channel(app, channel)))
        })
        .await?;
    let (hours, uses, visit) = (call.args.whole("hours").unwrap_or(168), call.args.whole("uses").unwrap_or(0), call.args.on("visit"));
    let how = match (hours, uses) {
        (0, 0) => "∞".to_owned(),
        (0, n) => format!("∞, {n} ×"),
        (h, 0) => format!("{h} h"),
        (h, n) => format!("{h} h, {n} ×"),
    };
    let ask = Ask { title: trf("Let {app} create an invite?", &[("app", &call.name)]), text: format!("{place}\n{how}"), rest: None, danger: false };
    call.may_do(ask).await?;
    call.pace(Pace::Change).await?;
    let invite = InviteRequest::Window { max_age: hours as u32 * 3600, max_uses: uses as u32, temporary: visit, opening: false };
    let made = call
        .after(
            Duration::from_secs(40),
            move |app| {
                app.backend.send(Command::CreateInvite { channel, to: None, invite, location: "Guild Header" });
                Ok(())
            },
            move |event| match event {
                Event::Invite { channel: c, to: None, result } if *c == channel => Some(result.clone()),
                _ => None,
            },
        )
        .await?;
    match made {
        Some(Ok(link)) => Ok(Reply::from(link).about(place)),
        Some(Err(e)) => Err(format!("Discord refused: {e}")),
        None => Err("Discord hasn't answered yet.".into()),
    }
}
