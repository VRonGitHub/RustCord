//! Your user's own account: status, profile, what notifies them, and the
//! order of their servers.

use crate::app::RustCord;
use crate::backend::Event;
use crate::i18n::{tr, trf};
use crate::mcp::pace::Pace;
use crate::mcp::schema::{may, need, Args, Does, Kind, Tool};
use crate::mcp::server::{Answer, Call, Reply};
use crate::mcp::{files, find as named, text, Ask};
use crate::ui::guild_menu::GuildAct;
use discord::model::{channel_kind, Id, User};
use discord::settings_proto::{CustomStatus, Folder};
use reqwest::Method;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::fmt::Write;
use std::time::Duration;

/// How long Discord may take to keep a setting.
const SAVED_WITHIN: Duration = Duration::from_secs(20);
/// Discord's limits for the pictures of a profile.
const PICTURE_BYTES: usize = 8 * 1024 * 1024;
/// "Nothing there" for something that can be taken away.
const NONE: &str = "none";

pub static SET_STATUS: Tool = Tool {
    name: "set_status",
    title: "Set the status",
    about: "Sets whether your user shows as online, idle, do not disturb or invisible, and the text with an emoji under their name. What you leave out stays.",
    does: Does::Sets,
    discord: true,
    fields: &[
        may("status", Kind::OneOf(&["online", "idle", "dnd", "invisible"]), "`dnd` is Do Not Disturb: no notifications."),
        may("text", Kind::Text(128), "The text under their name. With nothing in it, the text goes."),
        may("emoji", Kind::Text(100), "For the text: an emoji, or a server's as `:name:` or by ID."),
        may("minutes", Kind::Whole(1, 43_200), "The text goes away by itself after so many minutes."),
    ],
};

pub async fn set_status(call: Call) -> Answer {
    let args = call.args.clone();
    let (status, custom, words) = call
        .tries(move |app| {
            let status = args.some("status").map_or_else(|| app.store.my_status.clone(), str::to_owned);
            let mut custom = app.store.my_custom.clone();
            let mut words = Vec::new();
            if args.has("status") {
                words.push(crate::ui::status_label(&status).to_owned());
            }
            if args.has("text") || args.has("emoji") || args.has("minutes") {
                let mut new = custom.take().unwrap_or_default();
                if args.has("text") {
                    new.text = args.text("text").trim().to_owned();
                }
                if let Some(e) = args.some("emoji") {
                    let e = text::read_emoji(app, e, None)?;
                    (new.emoji_id, new.emoji_name) = (e.id, if e.id.is_some() { None } else { e.name });
                } else if args.has("text") {
                    (new.emoji_id, new.emoji_name) = (None, None);
                }
                new.expires_at_ms = match args.whole("minutes") {
                    Some(m) => u64::try_from((chrono::Utc::now() + chrono::Duration::minutes(m)).timestamp_millis()).ok(),
                    None if args.has("text") => None,
                    None => new.expires_at_ms,
                };
                let left = !new.text.is_empty() || new.emoji_id.is_some() || new.emoji_name.is_some();
                words.push(format!("{}: {}", tr("Custom Status"), if left { shown(app, &new) } else { "–".into() }));
                custom = left.then_some(new);
            }
            if words.is_empty() {
                return Err("Say what to change: `status`, `text` or `emoji`.".into());
            }
            Ok((status, custom, words.join("\n")))
        })
        .await?;
    let ask = Ask {
        title: trf("Let {app} change your status?", &[("app", &call.name)]),
        text: words.clone(),
        rest: Some(("status".into(), trf("Don't ask again about your status while {app} is open", &[("app", &call.name)]))),
        danger: false,
    };
    call.may_do(ask).await?;
    call.pace(Pace::Account).await?;
    let saved = call
        .after(
            SAVED_WITHIN,
            move |app| {
                app.set_status(&status, custom);
                Ok(())
            },
            |event| match event {
                Event::StatusSaved { error } => Some(error.clone()),
                _ => None,
            },
        )
        .await?;
    match saved {
        Some(Some(e)) => Err(format!("Discord refused: {e}")),
        Some(None) => Ok(Reply::from("Changed the status.").about(words)),
        None => Ok(Reply::from("RustCord shows the new status; Discord hasn't confirmed it yet.").about(words)),
    }
}

/// A status text with its emoji, as people see it.
fn shown(app: &RustCord, c: &CustomStatus) -> String {
    let emoji = match (c.emoji_id, &c.emoji_name) {
        (Some(id), _) => app.store.guilds.values().flat_map(|g| &g.guild.emojis).find(|e| e.id == Some(id)).and_then(|e| e.name.clone()).map(|n| format!(":{n}:")),
        (None, name) => name.clone(),
    };
    [emoji.unwrap_or_default(), c.text.clone()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" ")
}

pub static EDIT_PROFILE: Tool = Tool {
    name: "edit_profile",
    title: "Edit the profile",
    about: "Changes your user's own profile, for all servers or how they appear in one: name, pronouns, the text about them, pictures, colours and the server tag. What you leave out stays. Some of it needs Nitro; the answer says so. Username, e-mail and password are only for your user, in RustCord's settings.",
    does: Does::Sets,
    discord: true,
    fields: &[
        may("server", Kind::Thing, "Only how they appear in this server: ID or name."),
        may("name", Kind::Text(32), "The name people see, or the nickname in `server`. With nothing in it, it goes back to the username, or to the name everywhere else."),
        may("pronouns", Kind::Text(40), "With nothing in it, they go."),
        may("about", Kind::Text(190), "The text \"About Me\". With nothing in it, it goes."),
        may("picture", Kind::Text(1_000), "The profile picture: the path of a picture on this computer, or `none`."),
        may("banner", Kind::Text(1_000), "The picture across the top (Nitro): a path, or `none`."),
        may("colors", Kind::List(&Kind::Text(9), 2), "The profile's two colours (Nitro), like [\"#1a1b26\", \"#7aa2f7\"]; an empty list takes them away."),
        may("tag", Kind::Thing, "Wear this server's tag beside the name: ID or name, or `none`. Not together with `server`."),
    ],
};

/// A request of a profile's change.
struct Part {
    path: String,
    body: Map<String, Value>,
}

pub async fn edit_profile(call: Call) -> Answer {
    let args = call.args.clone();
    let avatar = profile_picture(args.some("picture"), 1024).await?;
    let banner = profile_picture(args.some("banner"), 2048).await?;
    let (guild, parts, tag, words, place) = call.tries(move |app| profile_parts(app, &args, avatar, banner)).await?;
    let title = match &place {
        Some(place) => trf("Let {app} change your profile in {server}?", &[("app", &call.name), ("server", place)]),
        None => trf("Let {app} change your profile?", &[("app", &call.name)]),
    };
    let ask = Ask { title, text: words, rest: None, danger: false };
    call.may_do(ask).await?;
    for part in parts {
        call.pace(Pace::Account).await?;
        let own = part.path == "/users/@me";
        let saved = call.api(Method::PATCH, part.path, Some(Value::Object(part.body))).await.map_err(|e| format!("Discord refused: {e}"))?;
        call.ui(move |app| {
            if let Some(u) = own.then(|| serde_json::from_value::<User>(saved).ok()).flatten().filter(|u| !u.username.is_empty() && app.store.me_id() == Some(u.id)) {
                app.store.me = Some(u);
            }
        })
        .await?;
    }
    if let Some(choice) = tag {
        call.pace(Pace::Account).await?;
        call.ui(move |app| app.set_server_tag(choice)).await?;
    }
    call.ui(move |app| {
        // (Fetched again when it is looked at.)
        if let Some(me) = app.store.me_id() {
            app.profiles.remove(&(me, guild));
            app.profile_asked.remove(&(me, guild));
        }
    })
    .await?;
    Ok(Reply::from("Changed the profile.").about(place.unwrap_or_default()))
}

/// A picture for a profile: `None` leaves it, `Some(None)` takes it away.
async fn profile_picture(path: Option<&str>, side: u32) -> Result<Option<Option<String>>, String> {
    match path.map(str::trim) {
        None | Some("") => Ok(None),
        Some(NONE) => Ok(Some(None)),
        Some(path) => Ok(Some(Some(files::picture(path, side, PICTURE_BYTES).await?))),
    }
}

/// The requests a change of the profile takes, as Discord's web client sends
/// them: the account's or member's part first, then the profile's.
#[allow(clippy::type_complexity)]
fn profile_parts(app: &RustCord, args: &Args, avatar: Option<Option<String>>, banner: Option<Option<String>>) -> Result<(Option<Id>, Vec<Part>, Option<Option<Id>>, String, Option<String>), String> {
    let guild = args.some("server").map(|s| named::server(app, s)).transpose()?;
    let nitro = app.full_nitro();
    let (mut user, mut profile, mut words) = (Map::new(), Map::new(), Vec::new());
    let mut say = |label: &str, value: &str| words.push(format!("{}: {}", tr(label), if value.is_empty() { "–" } else { value }));
    if args.has("name") {
        let name = args.text("name").trim();
        user.insert(if guild.is_some() { "nick" } else { "global_name" }.into(), name.into());
        say(if guild.is_some() { "Server Nickname" } else { "Display Name" }, name);
    }
    if let Some(picture) = avatar {
        if guild.is_some() && picture.is_some() && !nitro {
            return Err("A picture of its own in one server needs Nitro.".into());
        }
        say("Avatar", args.text("picture"));
        user.insert("avatar".into(), json!(picture));
    }
    if let Some(picture) = banner {
        if picture.is_some() && !nitro {
            return Err("A banner needs Nitro.".into());
        }
        say("Banner", args.text("banner"));
        profile.insert("banner".into(), json!(picture));
    }
    if args.has("about") {
        let about = args.text("about").trim();
        say("About Me", about);
        profile.insert("bio".into(), about.into());
    }
    if args.has("pronouns") {
        let pronouns = args.text("pronouns").trim();
        say("Pronouns", pronouns);
        profile.insert("pronouns".into(), pronouns.into());
    }
    if args.has("colors") {
        let given = args.list("colors");
        let colors = given.iter().map(|c| color(c)).collect::<Result<Vec<u32>, _>>()?;
        let value = match (colors.as_slice(), guild) {
            ([a, b], _) => json!([a, b]),
            ([], Some(_)) => json!([null, null]),
            ([], None) => Value::Null,
            _ => return Err("Give two `colors`, or an empty list.".into()),
        };
        if !colors.is_empty() && !nitro {
            return Err("Profile colours need Nitro.".into());
        }
        say("Profile Theme", &given.join(", "));
        profile.insert("theme_colors".into(), value);
    }
    let tag = match args.some("tag") {
        None => None,
        Some(_) if guild.is_some() => return Err("The tag is the same in every server: leave `server` out.".into()),
        Some(NONE) => {
            say("Server Tag", "");
            Some(None)
        }
        Some(s) => {
            let g = named::server(app, s)?;
            let has = app.store.guilds.get(&g).is_some_and(|s| s.guild.features.iter().flatten().any(|f| f == "GUILD_TAGS"));
            if !has {
                return Err("That server has no tag.".into());
            }
            say("Server Tag", &text::server(app, g));
            Some(Some(g))
        }
    };
    if user.is_empty() && profile.is_empty() && tag.is_none() {
        return Err("Say what to change.".into());
    }
    let (user_path, profile_path) = match guild {
        Some(g) => (format!("/guilds/{g}/members/@me"), format!("/guilds/{g}/profile/@me")),
        None => ("/users/@me".to_owned(), "/users/@me/profile".to_owned()),
    };
    let parts = [(user_path, user), (profile_path, profile)].into_iter().filter(|(_, body)| !body.is_empty()).map(|(path, body)| Part { path, body }).collect();
    Ok((guild, parts, tag, words.join("\n"), guild.and_then(|g| app.store.guilds.get(&g)).map(|g| text::short(&g.guild.name, 60))))
}

/// A colour written as "#5865f2".
fn color(s: &str) -> Result<u32, String> {
    let hex = s.trim().trim_start_matches('#');
    (hex.len() == 6).then(|| u32::from_str_radix(hex, 16).ok()).flatten().ok_or_else(|| format!("\"{s}\" isn't a colour like #5865f2."))
}

pub static SET_NOTIFICATIONS: Tool = Tool {
    name: "set_notifications",
    title: "Mute and choose what notifies",
    about: "Chooses what notifies your user in a server, a channel, a thread or a direct message: mutes it, for a while or until they turn it back on, and sets which messages notify. Nobody else notices.",
    does: Does::Sets,
    discord: true,
    fields: &[
        may("server", Kind::Thing, "The server: ID or name. With `channel`, the one to look for the channel in."),
        may("channel", Kind::Thing, "A channel, category, thread, direct message or group instead of a whole server."),
        may("mute", Kind::Flag, "Mute it, or take the mute back."),
        may("minutes", Kind::Whole(1, 525_600), "With `mute`: only for so long."),
        may("notify", Kind::OneOf(&["all", "mentions", "nothing", "default"]), "Which messages notify. `default` is for a channel: as its category or server says."),
        may("everyone", Kind::Flag, "For a server: whether @everyone and @here notify."),
        may("roles", Kind::Flag, "For a server: whether mentions of a role notify."),
        may("events", Kind::Flag, "For a server: whether new events notify."),
        may("hide_muted", Kind::Flag, "For a server: hide muted channels in the list."),
    ],
};

pub async fn set_notifications(call: Call) -> Answer {
    call.may_change().await?;
    let args = call.args.clone();
    if !["mute", "notify", "everyone", "roles", "events", "hide_muted"].iter().any(|f| args.has(f)) {
        return Err("Say what to change: `mute`, `notify` or one of the others.".into());
    }
    let place = call
        .tries(move |app| {
            let guild = args.some("server").map(|s| named::server(app, s)).transpose()?;
            let channel = match args.some("channel") {
                Some(c) => Some(named::channel(app, c, guild).or_else(|e| guild.map_or(Err(e), |g| named::category(app, c, g)))?),
                None => None,
            };
            let secs = args.whole("minutes").map_or(-1, |m| m * 60);
            let level = args.some("notify").and_then(|n| ["all", "mentions", "nothing", "default"].iter().position(|l| *l == n)).and_then(|n| u8::try_from(n).ok());
            if let Some(c) = channel {
                if ["everyone", "roles", "events", "hide_muted"].iter().any(|f| args.has(f)) {
                    return Err("`everyone`, `roles`, `events` and `hide_muted` are for a whole server.".into());
                }
                let private = app.store.channels.get(&c).is_some_and(|c| c.guild_id.is_none());
                if let Some(on) = args.flag("mute") {
                    app.mute_channel(c, on.then_some(secs));
                }
                if let Some(level) = level {
                    if private {
                        return Err("A direct message or group can only be muted.".into());
                    }
                    if level == 3 && app.store.channels.get(&c).is_some_and(|c| channel_kind::is_thread(c.kind)) {
                        return Err("A thread has no `default`.".into());
                    }
                    app.set_channel_notify(c, level);
                }
                return Ok(text::channel(app, c));
            }
            let g = guild.ok_or("Say which `server` or `channel`.")?;
            if level == Some(3) {
                return Err("`default` is for a channel.".into());
            }
            let now = app.store.guild_notify.get(&g).cloned().unwrap_or_default();
            if let Some(on) = args.flag("mute") {
                app.guild_act(g, if on { GuildAct::Mute(secs) } else { GuildAct::Unmute });
            }
            if let Some(level) = level {
                app.guild_act(g, GuildAct::Notify(level));
            }
            // (These go the other way with every click.)
            if args.flag("everyone").is_some_and(|on| on == now.suppress_everyone) {
                app.guild_act(g, GuildAct::SuppressEveryone);
            }
            if args.flag("roles").is_some_and(|on| on == now.suppress_roles) {
                app.guild_act(g, GuildAct::SuppressRoles);
            }
            if args.flag("events").is_some_and(|on| on == now.mute_events) {
                app.guild_act(g, GuildAct::MuteEvents);
            }
            if args.flag("hide_muted").is_some_and(|on| on != app.store.hide_muted.contains(&g)) {
                app.guild_act(g, GuildAct::HideMuted);
            }
            Ok(text::server(app, g))
        })
        .await?;
    Ok(Reply::from(format!("Changed for {place}. If Discord refuses it, RustCord puts it back and says so in its window.")).about(place))
}

pub static ARRANGE_SERVERS: Tool = Tool {
    name: "arrange_servers",
    title: "Arrange the server list",
    about: "Puts your user's servers in a new order and into folders with names and colours. What you give comes first, in that order; the servers you don't name stay below as they are. A folder that is there already keeps its name, its colour and its other servers, behind those you give; a server you name by itself leaves its folder. list_servers shows the list as it is.",
    does: Does::Sets,
    discord: true,
    fields: &[need(
        "list",
        Kind::List(
            &Kind::Object(&[
                need("servers", Kind::List(&Kind::Thing, 100), "IDs or names: those in the folder, or one by itself."),
                may("folder", Kind::Text(100), "The folder's name. Left out, the servers stand by themselves."),
                may("color", Kind::Text(9), "The folder's colour, like #5865f2."),
            ]),
            200,
        ),
        "From the top of the list down.",
    )],
};

pub async fn arrange_servers(call: Call) -> Answer {
    let items = call.args.items("list");
    let (wanted, words) = call
        .tries(move |app| {
            let mut seen = HashSet::new();
            let mut wanted: Vec<Folder> = Vec::new();
            for item in &items {
                let servers = item.list("servers").iter().map(|s| named::server(app, s)).collect::<Result<Vec<Id>, _>>()?;
                if let Some(twice) = servers.iter().find(|g| !seen.insert(**g)) {
                    return Err(format!("{} is there twice.", text::server(app, *twice)));
                }
                let color = item.some("color").map(color).transpose()?;
                match item.some("folder").map(str::trim).filter(|n| !n.is_empty()) {
                    Some(name) => {
                        if servers.is_empty() {
                            return Err(format!("The folder {name} has no servers."));
                        }
                        let known = app.store.folders.iter().find(|f| f.id.is_some() && f.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)));
                        let id = known.and_then(|f| f.id).unwrap_or_else(crate::ui::sidebar::new_folder_id);
                        if wanted.iter().any(|f| f.id == Some(id)) {
                            return Err(format!("The folder {name} is there twice."));
                        }
                        wanted.push(Folder {
                            id: Some(id),
                            name: Some(name.to_owned()),
                            color: color.or(known.and_then(|f| f.color)),
                            guild_ids: servers,
                        });
                    }
                    None => wanted.extend(servers.into_iter().map(|g| Folder { id: None, name: None, color: None, guild_ids: vec![g] })),
                }
            }
            if wanted.is_empty() {
                return Err("Give the new `list`.".into());
            }
            let mut words = String::new();
            for folder in &mut wanted {
                if let Some(known) = app.store.folders.iter().find(|f| f.id.is_some() && f.id == folder.id) {
                    folder.guild_ids.extend(known.guild_ids.iter().filter(|g| !seen.contains(*g)));
                }
                let names: Vec<String> = folder.guild_ids.iter().filter_map(|g| app.store.guilds.get(g)).map(|g| text::short(&g.guild.name, 60)).collect();
                let _ = match &folder.name {
                    Some(name) => writeln!(words, "{name}: {}", names.join(", ")),
                    None => writeln!(words, "{}", names.join(", ")),
                };
            }
            Ok((wanted, words))
        })
        .await?;
    let ask = Ask { title: trf("Let {app} arrange your server list?", &[("app", &call.name)]), text: words.trim_end().to_owned(), rest: None, danger: false };
    call.may_do(ask).await?;
    call.pace(Pace::Account).await?;
    let patch = call
        .tries(move |app| {
            let patch = app.account_proto.arrange(&wanted).map_err(|_| "RustCord couldn't read the server list.")?;
            app.store.folders = app.account_proto.folders();
            Ok(patch)
        })
        .await?;
    let Some(patch) = patch else { return Ok("The list is in that order already.".into()) };
    match call.api(Method::PATCH, "/users/@me/settings-proto/1", Some(json!({ "settings": patch }))).await {
        Ok(_) => Ok("Arranged the servers.".into()),
        Err(e) => {
            // (What the account really has comes again.)
            call.ui(|app| app.api("us:proto-get", Method::GET, "/users/@me/settings-proto/1", None)).await?;
            Err(format!("Discord refused: {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_read_as_people_write_them() {
        assert_eq!(color(" #5865F2 "), Ok(0x5865f2));
        assert_eq!(color("000000"), Ok(0));
        for bad in ["", "#fff", "blue", "#5865f2ff"] {
            assert!(color(bad).is_err(), "{bad}");
        }
    }
}
