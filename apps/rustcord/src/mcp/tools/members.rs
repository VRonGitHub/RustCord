//! A server's members: who is there, and moderating them.

use super::people::named_roles;
use crate::app::RustCord;
use crate::backend::{Command, Event};
use crate::i18n::{tr, trf};
use crate::mcp::arrow::Place;
use crate::mcp::pace::Pace;
use crate::mcp::schema::{may, need, Args, Does, Kind, Tool};
use crate::mcp::server::{Answer, Call, Reply};
use crate::mcp::{find as named, text, Ask};
use discord::gateway::GatewayEvent;
use discord::model::{permissions, Id};
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fmt::Write;
use std::time::{Duration, Instant};

const MANAGE_NICKNAMES: u64 = 1 << 27;
const BAN_MEMBERS: u64 = 1 << 2;
/// How long Discord may take to tell who somebody is in a server.
const LOOK_UP: Duration = Duration::from_secs(4);
/// How long changes of roles may take: each waits for the one before.
const ROLES_WITHIN: Duration = Duration::from_secs(60);
/// A role's members that Discord names at once.
const ROLE_MEMBERS: usize = 100;

pub static LIST_MEMBERS: Tool = Tool {
    name: "list_members",
    title: "List a server's members",
    about: "Members of a server with their nickname, roles and what they are doing: by name, with a role, or in general. Discord gives the whole list only to moderators; for others it is whom RustCord has come across, and the answer says so.",
    does: Does::Looks,
    discord: true,
    fields: &[
        need("server", Kind::Thing, "The server: ID or name."),
        may("name", Kind::Text(100), "Only members whose name or nickname starts with this."),
        may("role", Kind::Thing, "Only members with this role: ID or name."),
        may("limit", Kind::Whole(1, 200), "At most how many: 50 unless you say so."),
    ],
};

pub async fn list_members(call: Call) -> Answer {
    let args = call.args.clone();
    let most = usize::try_from(call.args.whole("limit").unwrap_or(50)).unwrap_or(50);
    let name = call.args.some("name").map(|n| n.trim().trim_start_matches('@').to_lowercase()).filter(|n| !n.is_empty());
    let (guild, role, moderates) = call
        .tries(move |app| {
            let guild = named::server(app, args.text("server"))?;
            let role = args.some("role").map(|r| named::role(app, r, guild)).transpose()?;
            Ok((guild, role.filter(|r| *r != guild), crate::ui::guild_pages::can_see_members(app.store.guild_perms(guild))))
        })
        .await?;
    // (Who belongs on the list, where Discord says it, and how many there are.)
    let mut whose: Option<(Vec<Id>, usize)> = None;
    let mut note = "";
    if let Some(role) = role {
        let ids = call.get(format!("/guilds/{guild}/roles/{role}/member-ids")).await.map_err(|e| format!("Discord didn't say who has the role: {e}"))?;
        let ids: Vec<Id> = ids.as_array().into_iter().flatten().filter_map(Id::from_value).collect();
        if ids.len() >= ROLE_MEMBERS {
            note = " Discord names only the first hundred of a role.";
        }
        load(&call, guild, &ids).await?;
        whose = Some((ids.clone(), ids.len()));
    } else if let Some(name) = &name {
        search(&call, guild, name.clone()).await?;
    } else if moderates {
        call.pace(Pace::Search).await?;
        let (ids, all) = all_members(&call, guild, most).await?;
        whose = Some((ids, all));
    } else {
        note = " Only moderators get the whole list from Discord: these are the ones RustCord has come across. Give a `name` to look for somebody.";
    }
    call.ui(move |app| members(app, guild, role, name.as_deref(), whose, most, note).into()).await
}

/// The list, by name.
fn members(app: &RustCord, guild: Id, role: Option<Id>, name: Option<&str>, whose: Option<(Vec<Id>, usize)>, most: usize, note: &str) -> String {
    let store = &app.store;
    let (ids, all) = match whose {
        Some((ids, all)) => (ids, Some(all)),
        None => (store.members.keys().filter(|(g, _)| *g == guild).map(|(_, u)| *u).collect(), None),
    };
    let mut rows: Vec<(String, String)> = Vec::new();
    for id in ids {
        let (Some(user), Some(member)) = (store.users.get(&id), store.members.get(&(guild, id)).filter(|_| store.knows_member(guild, id))) else { continue };
        let shown = store.name_in(Some(guild), None, user);
        let names = [Some(shown.as_str()), Some(&user.username), user.global_name.as_deref(), member.nick.as_deref()];
        if name.is_some_and(|n| !names.into_iter().flatten().any(|x| x.to_lowercase().starts_with(n))) {
            continue;
        }
        let mut line = text::person(user, &shown);
        let _ = write!(line, "; roles: {}", named_roles(app, guild, &member.roles, false));
        if store.status_of(id) != "offline" {
            let _ = write!(line, "; {}", text::presence(app, id));
        }
        if let Some(c) = app.mod_voice_channel(guild, id) {
            let _ = write!(line, "; in the voice channel {}", text::channel_name(app, c));
        }
        if let Some(until) = app.mod_timeout_until(guild, id).and_then(|t| chrono::DateTime::from_timestamp(t, 0)) {
            let _ = write!(line, "; timed out until {}", text::at(until));
        }
        rows.push((shown.to_lowercase(), line));
    }
    rows.sort();
    let found = rows.len();
    let with = role.and_then(|r| store.role_name(Some(guild), r)).map(|r| format!(" with the role {}", text::short(&r, 60))).unwrap_or_default();
    let count = store.guilds.get(&guild).and_then(|g| g.guild.member_count).filter(|_| role.is_none() && name.is_none());
    let of = match all.filter(|_| name.is_none()).or(count.map(|n| n as usize)) {
        Some(all) if all > found.min(most) => format!("{} of {all}", found.min(most)),
        _ if found > most => format!("{most} of {found}"),
        _ => found.to_string(),
    };
    let mut out = format!("Members of {}{with}: {of}.{note} Somebody without a status is offline, or Discord hasn't said.\n", text::server(app, guild));
    for (_, line) in rows.into_iter().take(most) {
        let _ = writeln!(out, "- {line}");
    }
    out
}

/// Has Discord say who those of `users` are in a server that RustCord doesn't
/// know there yet.
async fn load(call: &Call, guild: Id, users: &[Id]) -> Result<(), String> {
    let users = users.to_vec();
    let missing = call
        .ui(move |app| {
            let missing: Vec<Id> = users.into_iter().filter(|u| !app.store.knows_member(guild, *u)).collect();
            for some in missing.chunks(100) {
                app.backend.send(Command::RequestMembers { guild, users: some.to_vec(), presences: false });
            }
            missing
        })
        .await?;
    if !missing.is_empty() {
        // (Who isn't in the server never comes.)
        call.until(LOOK_UP, move |app| missing.iter().all(|u| app.store.knows_member(guild, *u)).then_some(())).await?;
    }
    Ok(())
}

/// Has Discord look for members by the start of their name; the store has them
/// then. (The same search isn't sent twice in a minute: then it has them already.)
async fn search(call: &Call, guild: Id, query: String) -> Result<(), String> {
    // (One at a time: an answer doesn't say which search it is for, and a new one takes its place.)
    static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = TURN.lock().await;
    let found = call.after(
        LOOK_UP,
        move |app| {
            app.backend.send(Command::SearchMembers { guild, query, limit: 100 });
            Ok(())
        },
        move |event| match event {
            Event::Gateway(GatewayEvent::Dispatch { name, data }) if name == "GUILD_MEMBERS_CHUNK" && Id::from_value(&data["guild_id"]) == Some(guild) => Some(()),
            _ => None,
        },
    )
    .await?;
    if found.is_none() {
        log::info!("mcp: no answer to a search for members");
    }
    Ok(())
}

/// The newest members, as the Members page lists them, and how many there are.
async fn all_members(call: &Call, guild: Id, most: usize) -> Result<(Vec<Id>, usize), String> {
    let body = json!({ "limit": most, "sort": 1, "or_query": {}, "and_query": {} });
    for _ in 0..3 {
        let asked = Instant::now();
        let found = call.api(Method::POST, format!("/guilds/{guild}/members-search"), Some(body.clone())).await.map_err(|e| format!("Discord didn't give the list: {e}"))?;
        // (A server nobody has looked through for a while is indexed first.)
        if found["members"].is_null() {
            let wait = found["retry_after"].as_f64().unwrap_or(3.0).clamp(1.0, 15.0);
            call.news(0, 1, "Discord is still going through the server's members.").await;
            tokio::time::sleep(Duration::from_secs_f64(wait)).await;
            continue;
        }
        let all = found["total_result_count"].as_u64().unwrap_or_default() as usize;
        let ids = call
            .ui(move |app| {
                let members = found["members"].as_array().into_iter().flatten().map(|hit| &hit["member"]);
                members
                    .filter_map(|m| {
                        app.store.remember_answered_member(guild, m, asked);
                        Id::from_value(&m["user"]["id"])
                    })
                    .collect::<Vec<Id>>()
            })
            .await?;
        return Ok((ids, all));
    }
    Err("Discord is still going through the server's members. Try again in a minute, or give a `name`.".into())
}

/// Members by ID or name. Those RustCord hasn't come across are looked for.
pub async fn members_named(call: &Call, guild: Id, given: Vec<String>) -> Result<Vec<Id>, String> {
    let names = given.clone();
    let unknown: Vec<String> = call
        .ui(move |app| names.into_iter().filter(|n| matches!(named::person(app, n, Some(guild)), Err(e) if e.starts_with("RustCord knows no"))).collect())
        .await?;
    for name in unknown {
        search(call, guild, name.trim().trim_start_matches('@').to_lowercase()).await?;
    }
    let mut people = call.tries(move |app| given.iter().map(|n| named::person(app, n, Some(guild))).collect::<Result<Vec<Id>, _>>()).await?;
    let mut seen = HashSet::new();
    people.retain(|u| seen.insert(*u));
    load(call, guild, &people).await?;
    Ok(people)
}

pub static MANAGE_MEMBERS: Tool = Tool {
    name: "manage_members",
    title: "Moderate and change members",
    about: "Does one thing with one or more members of a server: gives or takes roles, sets a nickname, times out, kicks or bans, or takes that back, and moves, disconnects, mutes or deafens them in voice channels. Checks first whether your user may do it, and says for whom it worked.",
    does: Does::Removes,
    discord: true,
    fields: &[
        need("server", Kind::Thing, "The server: ID or name."),
        need("people", Kind::List(&Kind::Thing, 30), "Who: IDs or names, \"me\" for your user."),
        need(
            "action",
            Kind::OneOf(&["give_roles", "take_roles", "nickname", "timeout", "end_timeout", "kick", "ban", "unban", "move", "disconnect", "mute", "unmute", "deafen", "undeafen"]),
            "`move` and the ones after it are for people in a voice channel, and count for the whole server. Your user's own call is for manage_call.",
        ),
        may("roles", Kind::List(&Kind::Thing, 20), "For `give_roles` and `take_roles`: IDs or names."),
        may("name", Kind::Text(32), "For `nickname`. Left out, the nickname goes."),
        may("minutes", Kind::Whole(1, 40_320), "For `timeout`: how long. 40320 is 28 days, the most there is."),
        may("channel", Kind::Thing, "For `move`: the voice channel to move them to."),
        may("delete_hours", Kind::Whole(0, 168), "For `ban`: their messages of so many last hours go too. None unless you say so."),
        may("reason", Kind::Text(512), "For the server's audit log."),
    ],
};

/// What is done for one member.
enum Step {
    Ask { user: Id, name: String, method: Method, path: String, body: Option<Value> },
    Role { role: Id, users: Vec<Id>, add: bool },
}

struct Plan {
    /// What the user is asked: what is done, and with whom.
    words: String,
    place: String,
    steps: Vec<Step>,
}

pub async fn manage_members(call: Call) -> Answer {
    let args = call.args.clone();
    let guild = call.tries(move |app| named::server(app, args.text("server"))).await?;
    let given = call.args.list("people");
    if given.is_empty() {
        return Err("Give the `people` it is about.".into());
    }
    let people = members_named(&call, guild, given).await?;
    let args = call.args.clone();
    let plan = {
        let people = people.clone();
        call.tries(move |app| plan(app, &args, guild, people)).await?
    };
    let action = call.args.text("action").to_owned();
    let ask = Ask {
        title: trf("Let {app} change members of {server}?", &[("app", &call.name), ("server", &plan.place)]),
        text: plan.words,
        rest: None,
        danger: matches!(action.as_str(), "kick" | "ban"),
    };
    call.may_do(ask).await?;
    let reason = call.args.some("reason").unwrap_or_default().to_owned();
    let (total, mut worked, mut not) = (plan.steps.len(), Vec::new(), Vec::new());
    let mut roles = Vec::new();
    for (n, step) in plan.steps.into_iter().enumerate() {
        call.pace_all(Pace::Change).await?;
        let one = match &step {
            Step::Ask { user, .. } => Some(*user),
            Step::Role { users, .. } => users.first().copied(),
        };
        if let Some(user) = one {
            call.shows(Place::Person(user), None).await?;
        }
        match step {
            Step::Ask { user, name, method, path, body } => {
                call.news(n, total, &format!("{n} of {total} done.")).await;
                match call.api_reason(method, path, body, &reason).await {
                    Ok(_) => worked.push(name),
                    Err(e) => not.push(format!("{name} ({user}): {e}")),
                }
            }
            Step::Role { role, users, add } => {
                roles.push((role, add));
                call.ui(move |app| match users.as_slice() {
                    [user] => app.mod_set_role(guild, *user, role, add),
                    _ if add => app.mod_give_role(guild, role, users),
                    _ => users.iter().for_each(|u| app.mod_set_role(guild, *u, role, false)),
                })
                .await?;
            }
        }
    }
    if !roles.is_empty() {
        // (Shown at once, and put back where Discord says no.)
        let waited = people.clone();
        call.until(ROLES_WITHIN, move |app| waited.iter().all(|u| app.store.next_role_change(guild, *u).is_none()).then_some(())).await?;
        (worked, not) = call
            .ui(move |app| {
                let has = |u: &Id, role: &Id| app.store.members.get(&(guild, *u)).is_some_and(|m| m.roles.contains(role));
                let waits = |u: &Id| app.store.next_role_change(guild, *u).is_some();
                let name = |u: &Id| text::person_by_id(app, *u);
                let (done, not): (Vec<Id>, Vec<Id>) = people.into_iter().partition(|u| !waits(u) && roles.iter().all(|(role, add)| has(u, role) == *add));
                let why = |u: &Id| if waits(u) { "Discord hasn't answered yet. Look at their roles in a moment" } else { "Discord refused" };
                (done.iter().map(name).collect(), not.iter().map(|u| format!("{}: {}", name(u), why(u))).collect())
            })
            .await?;
    }
    let about = format!("{}: {}", plan.place, worked.join(", "));
    match (worked.is_empty(), not.is_empty()) {
        (_, true) => Ok(Reply::from(format!("Done for {}.", worked.join(", "))).about(about)),
        (true, _) => Err(format!("It didn't work.\n- {}", not.join("\n- "))),
        _ => Ok(Reply::from(format!("Done for {}.\nNot for:\n- {}", worked.join(", "), not.join("\n- "))).about(about)),
    }
}

/// What to ask Discord for, and what to ask the user first. Says no here
/// where Discord would.
fn plan(app: &mut RustCord, args: &Args, guild: Id, people: Vec<Id>) -> Result<Plan, String> {
    let action = args.text("action");
    let me = app.store.me_id();
    let store = &app.store;
    let has = |bit: u64| store.has_perm(guild, bit);
    let names: Vec<String> = people.iter().map(|u| text::person_by_id(app, *u)).collect();
    let member = |u: &Id| if Some(*u) == me { format!("/guilds/{guild}/members/@me") } else { format!("/guilds/{guild}/members/{u}") };
    if !matches!(action, "ban" | "unban") {
        if let Some(i) = people.iter().position(|u| !store.knows_member(guild, *u) && Some(*u) != me) {
            return Err(format!("{} isn't a member of the server.", names[i]));
        }
    }
    let mut steps = Vec::new();
    let mut each = |make: &dyn Fn(&Id) -> (Method, String, Option<Value>)| {
        for (user, name) in people.iter().zip(&names) {
            let (method, path, body) = make(user);
            steps.push(Step::Ask { user: *user, name: name.clone(), method, path, body });
        }
    };
    // Who your user may not do this to.
    let first_not = |may: &dyn Fn(&Id) -> bool| people.iter().position(|u| !may(u)).map(|i| names[i].clone());
    let what;
    match action {
        "give_roles" | "take_roles" => {
            let add = action == "give_roles";
            if !has(permissions::MANAGE_ROLES) {
                return Err("Your user may not manage roles in that server.".into());
            }
            let roles = args.list("roles").iter().map(|r| named::role(app, r, guild)).collect::<Result<Vec<Id>, _>>()?;
            if roles.is_empty() {
                return Err("Say which `roles`.".into());
            }
            let of_server = store.guilds.get(&guild).map(|g| g.guild.roles.as_slice()).unwrap_or_default();
            for role in of_server.iter().filter(|r| roles.contains(&r.id)) {
                if !app.mod_can_give(guild, role) {
                    return Err(format!("Your user can't give or take the role {}: an app manages it, or it isn't below your user's highest role.", text::short(&role.name, 60)));
                }
            }
            what = format!("{}: {}", tr(if add { "Add Role" } else { "Remove Role" }), named_roles(app, guild, &roles, false));
            for role in roles {
                // (Who has it already, or doesn't, needs nothing.)
                let users: Vec<Id> = people.iter().copied().filter(|u| store.members.get(&(guild, *u)).is_some_and(|m| m.roles.contains(&role) != add)).collect();
                if add && !users.is_empty() {
                    steps.push(Step::Role { role, users, add });
                } else {
                    steps.extend(users.into_iter().map(|u| Step::Role { role, users: vec![u], add }));
                }
            }
            if steps.is_empty() {
                return Err(if add { "They have those roles already." } else { "They don't have those roles." }.into());
            }
        }
        "nickname" => {
            let may = |u: &Id| if Some(*u) == me { has(permissions::CHANGE_NICKNAME) || has(MANAGE_NICKNAMES) } else { has(MANAGE_NICKNAMES) && app.mod_outranks(guild, *u) };
            if let Some(who) = first_not(&may) {
                return Err(format!("Your user may not change the nickname of {who}."));
            }
            let nick = args.some("name").map(str::trim).unwrap_or_default();
            what = format!("{}: {}", tr("Change Nickname"), if nick.is_empty() { "–" } else { nick });
            each(&|u| (Method::PATCH, member(u), Some(json!({ "nick": if nick.is_empty() { Value::Null } else { nick.into() } }))));
        }
        "timeout" | "end_timeout" | "kick" | "ban" => {
            let may = |u: &Id| {
                let (kick, ban, timeout, _) = store.users.get(u).map_or((false, has(BAN_MEMBERS), false, false), |user| app.mod_abilities(guild, user));
                match action {
                    "kick" => kick,
                    "ban" => ban,
                    _ => timeout,
                }
            };
            if let Some(who) = first_not(&may) {
                return Err(format!("Your user may not do that to {who}: the permission is missing, or their highest role isn't below your user's."));
            }
            match action {
                "timeout" => {
                    let minutes = args.whole("minutes").ok_or("Say for how many `minutes`.")?;
                    what = format!("{}: {minutes} min", tr("Timeout"));
                    let until = (chrono::Utc::now() + chrono::Duration::minutes(minutes)).to_rfc3339();
                    each(&|u| (Method::PATCH, member(u), Some(json!({ "communication_disabled_until": until }))));
                }
                "end_timeout" => {
                    what = tr("Remove Timeout").into();
                    each(&|u| (Method::PATCH, member(u), Some(json!({ "communication_disabled_until": null }))));
                }
                "kick" => {
                    what = tr("Kick").into();
                    each(&|u| (Method::DELETE, member(u), None));
                }
                _ => {
                    let hours = args.whole("delete_hours").unwrap_or(0);
                    what = if hours > 0 { format!("{} ({}: {hours} h)", tr("Ban"), tr("Delete Message History")) } else { tr("Ban").into() };
                    each(&|u| (Method::PUT, format!("/guilds/{guild}/bans/{u}"), Some(json!({ "delete_message_seconds": hours * 3600 }))));
                }
            }
        }
        "unban" => {
            if !has(BAN_MEMBERS) {
                return Err("Your user may not take back bans in that server.".into());
            }
            what = tr("Revoke Ban").into();
            each(&|u| (Method::DELETE, format!("/guilds/{guild}/bans/{u}"), None));
        }
        _ => {
            if people.iter().any(|u| Some(*u) == me) && matches!(action, "move" | "disconnect") {
                return Err("For your user's own call there is manage_call.".into());
            }
            let need = match action {
                "move" | "disconnect" => permissions::MOVE_MEMBERS,
                "mute" | "unmute" => permissions::MUTE_MEMBERS,
                _ => permissions::DEAFEN_MEMBERS,
            };
            for (user, name) in people.iter().zip(&names) {
                let Some(channel) = app.mod_voice_channel(guild, *user) else { return Err(format!("{name} isn't in a voice channel of the server.")) };
                if !store.allowed_in(channel, need) {
                    return Err(format!("Your user may not do that in {}.", text::channel_name(app, channel)));
                }
            }
            let (label, body) = match action {
                "move" => {
                    let to = named::channel(app, args.some("channel").ok_or("Say which voice `channel` to move them to.")?, Some(guild))?;
                    if !store.channels.get(&to).is_some_and(|c| matches!(c.kind, 2 | 13)) {
                        return Err("That isn't a voice channel.".into());
                    }
                    (format!("{}: {}", tr("Move To"), text::channel_name(app, to)), json!({ "channel_id": to }))
                }
                "disconnect" => (tr("Disconnect").into(), json!({ "channel_id": null })),
                "mute" => (tr("Server Mute").into(), json!({ "mute": true })),
                "unmute" => (format!("{}: –", tr("Server Mute")), json!({ "mute": false })),
                "deafen" => (tr("Server Deafen").into(), json!({ "deaf": true })),
                _ => (format!("{}: –", tr("Server Deafen")), json!({ "deaf": false })),
            };
            what = label;
            each(&|u| (Method::PATCH, format!("/guilds/{guild}/members/{u}"), Some(body.clone())));
        }
    }
    let mut words = format!("{what}\n{}", names.join(", "));
    if let Some(reason) = args.some("reason") {
        let _ = write!(words, "\n\n{}: {reason}", tr("Reason"));
    }
    let place = store.guilds.get(&guild).map(|g| text::short(&g.guild.name, 60)).unwrap_or_default();
    Ok(Plan { words, place, steps })
}
