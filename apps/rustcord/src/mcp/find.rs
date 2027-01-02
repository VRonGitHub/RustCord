//! What an AI app means by "#general", "@ferris", a link or an ID.

use super::text;
use crate::app::RustCord;
use discord::model::{channel_kind, Id};

/// How many of several that fit are named.
const NAMED: usize = 12;

/// The ID in `s`, if it is one: digits alone, or as Discord writes it in a
/// message (`<#1>`, `<@1>`, `<@&1>`). A short number may be a name instead,
/// so that is an ID only where something has it (`known`).
fn id(s: &str, known: impl FnOnce(Id) -> bool) -> Option<Id> {
    let s = s.trim();
    let bare = s.strip_prefix('<').and_then(|s| s.strip_suffix('>')).map_or(s, |s| s.trim_start_matches(['#', '@', '!', '&']));
    let all_digits = bare.len() <= 20 && bare.bytes().all(|b| b.is_ascii_digit());
    bare.parse().ok().filter(|_| all_digits).map(Id).filter(|i| bare.len() >= 15 || known(*i))
}

/// The places a link to Discord names: server, channel, message.
pub fn link(s: &str) -> Option<(Option<Id>, Option<Id>, Option<Id>)> {
    let s = s.trim().trim_start_matches('<').trim_end_matches('>');
    let rest = s.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    if !matches!(host, "discord.com" | "www.discord.com" | "ptb.discord.com" | "canary.discord.com" | "discordapp.com") {
        return None;
    }
    let mut parts = path.split(['?', '#']).next()?.trim_matches('/').split('/');
    if parts.next()? != "channels" {
        return None;
    }
    let mut next = || parts.next().and_then(|p| p.parse().ok()).map(Id);
    Some((next(), next(), next()))
}

/// `name` as it is compared: nobody types the marks and capitals.
/// (A dash in a channel's name stands for a space.)
fn plain(name: &str) -> String {
    name.trim().trim_start_matches(['#', '@']).trim().to_lowercase().replace(['-', '_'], " ")
}

/// The one of `all` that is meant: the only one called exactly `name`, or
/// the only one with it in its name.
fn only<T: Copy + PartialEq>(what: &str, name: &str, all: impl Iterator<Item = (T, Vec<String>)>, say: impl Fn(T) -> String) -> Result<T, String> {
    let wanted = plain(name);
    let (mut exact, mut part): (Vec<T>, Vec<T>) = (Vec::new(), Vec::new());
    for (item, names) in all {
        let names: Vec<String> = names.iter().map(|n| plain(n)).collect();
        if names.contains(&wanted) {
            exact.push(item);
        } else if names.iter().any(|n| n.contains(&wanted)) {
            part.push(item);
        }
    }
    let found = if exact.is_empty() { part } else { exact };
    match found.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!("RustCord knows no {what} called \"{name}\". Use find, or give its ID.")),
        several => {
            let mut lines: Vec<String> = several.iter().take(NAMED).map(|item| format!("- {}", say(*item))).collect();
            if several.len() > NAMED {
                lines.push(format!("- and {} more", several.len() - NAMED));
            }
            Err(format!("\"{name}\" could be more than one {what}. Give the ID of the one you mean:\n{}", lines.join("\n")))
        }
    }
}

/// A server, by ID, link or name.
pub fn server(app: &RustCord, s: &str) -> Result<Id, String> {
    let given = id(s, |g| app.store.guilds.contains_key(&g)).or_else(|| link(s).and_then(|(guild, ..)| guild));
    if let Some(g) = given {
        return match app.store.guilds.contains_key(&g) {
            true => Ok(g),
            false => Err(format!("The account isn't in a server with the ID {g}.")),
        };
    }
    let all = app.store.guild_order.iter().filter_map(|g| Some((*g, vec![app.store.guilds.get(g)?.guild.name.clone()])));
    only("server", s, all, |g| text::server(app, g))
}

/// A channel, thread, direct message or group, by ID, link or name. Names
/// are looked for in `server` alone, if one is given.
pub fn channel(app: &RustCord, s: &str, server: Option<Id>) -> Result<Id, String> {
    let given = id(s, |c| app.store.known_channel(c).is_some()).or_else(|| link(s).and_then(|(_, channel, _)| channel));
    if let Some(c) = given {
        if let Some(ch) = app.store.known_channel(c) {
            return match ch.guild_id.is_none() || app.store.can_view(ch) {
                true => Ok(c),
                false => Err(format!("The account may not see the channel {c}.")),
            };
        }
        // (Someone's ID: the chat with them.)
        if app.store.users.contains_key(&c) {
            if let Some(dm) = dm_with(app, c) {
                return Ok(dm);
            }
        }
        return Err(format!("RustCord knows no channel with the ID {c}. An archived thread has to be opened first (list_threads finds them)."));
    }
    let of_person = s.trim_start().starts_with('@');
    let all = app.store.channels.values().filter(|c| match server {
        Some(g) => c.guild_id == Some(g),
        None => !of_person || c.guild_id.is_none(),
    });
    let all = all.filter(|c| c.kind != channel_kind::GUILD_CATEGORY && (c.guild_id.is_none() || app.store.can_view(c)) && !c.archived());
    let all = all.map(|c| {
        let mut names = vec![app.store.label(c)];
        if c.kind == channel_kind::DM {
            names.extend(c.recipients.iter().flat_map(|u| [u.username.clone(), u.global_name.clone().unwrap_or_default()]));
        }
        (channel_kind::is_thread(c.kind), (c.id, names))
    });
    // (A channel's name means the channel, also where a thread or post is
    // called like it.)
    let (threads, mut all): (Vec<_>, Vec<_>) = all.partition(|(thread, _)| *thread);
    let wanted = plain(s);
    if !all.iter().any(|(_, (_, names))| names.iter().any(|n| plain(n) == wanted)) {
        all.extend(threads);
    }
    only("channel", s, all.into_iter().map(|(_, one)| one), |c| text::channel(app, c))
}

/// A category of a server, by ID or name.
pub fn category(app: &RustCord, s: &str, server: Id) -> Result<Id, String> {
    let of = |c: &&discord::model::Channel| c.guild_id == Some(server) && c.kind == channel_kind::GUILD_CATEGORY;
    if let Some(c) = id(s, |c| app.store.channels.contains_key(&c)) {
        return app.store.channels.get(&c).filter(of).map(|c| c.id).ok_or_else(|| format!("The server has no category with the ID {c}."));
    }
    only("category", s, app.store.channels.values().filter(of).map(|c| (c.id, vec![app.store.label(c)])), |c| text::channel(app, c))
}

/// The direct message with someone, if there is one.
pub fn dm_with(app: &RustCord, user: Id) -> Option<Id> {
    let open = app.store.channels.values().find(|c| c.kind == channel_kind::DM && c.recipients.first().is_some_and(|u| u.id == user)).map(|c| c.id);
    open.or_else(|| app.store.closed_dm_of(user))
}

/// Someone, by ID, mention or name. Names are looked for among a server's
/// members first, if one is given, then among everyone RustCord knows.
pub fn person(app: &RustCord, s: &str, server: Option<Id>) -> Result<Id, String> {
    if matches!(s.trim().to_lowercase().as_str(), "me" | "@me") {
        return app.store.me_id().ok_or_else(|| "RustCord isn't logged in.".into());
    }
    if let Some(u) = id(s, |u| app.store.users.contains_key(&u)) {
        return Ok(u);
    }
    let names = |u: &discord::model::User| {
        let mut names = vec![u.username.clone()];
        names.extend(u.global_name.clone());
        names.extend(app.store.friend_nickname(u.id).map(String::from));
        names.extend(server.and_then(|g| app.store.nick_in(Some(g), None, u.id)));
        names
    };
    if let Some(g) = server {
        let members = app.store.users.values().filter(|u| app.store.knows_member(g, u.id));
        let found = only("person", s, members.map(|u| (u.id, names(u))), |u| text::person_by_id(app, u));
        // (Nobody there by that name that RustCord has seen: everyone else.)
        if !matches!(&found, Err(e) if e.starts_with("RustCord knows no")) {
            return found;
        }
    }
    only("person", s, app.store.users.values().map(|u| (u.id, names(u))), |u| text::person_by_id(app, u))
}

/// A role of a server, by ID or name.
pub fn role(app: &RustCord, s: &str, server: Id) -> Result<Id, String> {
    let roles = app.store.guilds.get(&server).map_or(&[][..], |g| g.guild.roles.as_slice());
    if let Some(r) = id(s, |r| roles.iter().any(|role| role.id == r)) {
        return roles.iter().find(|role| role.id == r).map(|r| r.id).ok_or_else(|| format!("The server has no role with the ID {r}."));
    }
    only("role", s, roles.iter().map(|r| (r.id, vec![r.name.clone()])), |r| {
        let name = app.store.role_name(Some(server), r).unwrap_or_default();
        format!("{name} ({r})")
    })
}

/// A message, by link or ID, and its channel (given, or the link's).
pub fn message(app: &RustCord, s: &str, channel_given: Option<&str>, server: Option<Id>) -> Result<(Id, Id), String> {
    if let Some((_, Some(c), Some(m))) = link(s) {
        return Ok((channel(app, &c.to_string(), None)?, m));
    }
    let Some(m) = id(s, |_| false) else {
        return Err(format!("\"{s}\" isn't a message. Give its ID (read_messages shows it in brackets) or its link."));
    };
    match channel_given {
        Some(c) => Ok((channel(app, c, server)?, m)),
        None => match app.store.messages.iter().find(|(_, list)| list.list.iter().any(|x| x.id == m)) {
            Some((c, _)) => Ok((*c, m)),
            None => Err("Say which `channel` the message is in.".into()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_come_bare_or_as_mentions() {
        for s in ["1578413456925663434", " <#1578413456925663434> ", "<@1578413456925663434>", "<@!1578413456925663434>", "<@&1578413456925663434>"] {
            assert_eq!(id(s, |_| false), Some(Id(1_578_413_456_925_663_434)), "{s}");
        }
        for s in ["12", "general", "#1578413456925663434x", "99999999999999999999999", "+1578413456925663434", ""] {
            assert_eq!(id(s, |i| i == Id(13)), None, "{s}");
        }
        assert_eq!(id("13", |i| i == Id(13)), Some(Id(13)));
    }

    #[test]
    fn a_link_names_its_places_and_other_sites_name_none() {
        assert_eq!(link("https://discord.com/channels/1/2/3"), Some((Some(Id(1)), Some(Id(2)), Some(Id(3)))));
        assert_eq!(link("<https://ptb.discord.com/channels/@me/2>"), Some((None, Some(Id(2)), None)));
        assert_eq!(link("https://discord.com.evil.example/channels/1/2/3"), None);
        assert_eq!(link("https://discord.com/invite/abc"), None);
    }

    #[test]
    fn a_name_means_one_thing_or_is_asked_about() {
        let all = || [(1, vec!["general".to_owned()]), (2, vec!["general-chat".to_owned()]), (3, vec!["memes".to_owned()]), (4, vec!["Memes".to_owned()])].into_iter();
        let say = |n: i32| n.to_string();
        assert_eq!(only("channel", "#General", all(), say), Ok(1), "the whole name counts before a part of one");
        assert_eq!(only("channel", "chat", all(), say), Ok(2));
        let two = only("channel", "memes", all(), say).unwrap_err();
        assert!(two.contains("- 3\n- 4") && two.contains("more than one channel"), "{two}");
        assert!(only("channel", "nothing", all(), say).unwrap_err().contains("knows no channel"));
    }
}
