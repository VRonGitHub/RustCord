//! Bots: their commands, and the buttons and lists under their messages.

use super::chats::{may_read, one};
use super::messages::quoted;
use crate::app::RustCord;
use crate::backend::Event;
use crate::features::{CommandDraft, CommandOption};
use crate::i18n::trf;
use crate::mcp::pace::Pace;
use crate::mcp::schema::{may, need, Args, Does, Field, Kind, Tool};
use crate::mcp::server::{Answer, Call, Reply};
use crate::mcp::{files, find as named, text, Ask};
use crate::ui::compose_tools::{command_entries, option_defs, USE_APPLICATION_COMMANDS};
use crate::ui::context_apps::{index_tags, MESSAGE_COMMAND, USER_COMMAND};
use crate::ui::slash;
use discord::gateway::GatewayEvent;
use discord::model::{channel_kind, Component, Id, Message, SelectOption};
use serde_json::Value;
use std::fmt::Write;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long Discord gets for a list of commands.
const LIST_WITHIN: Duration = Duration::from_secs(25);
/// How long a bot gets for its answer.
const ANSWERS_WITHIN: Duration = Duration::from_secs(25);
/// A bot that took a press or a command and says nothing within this has
/// nothing to say.
const SAYS_WITHIN: Duration = Duration::from_millis(2500);
/// A second message of its answer comes within this after the first.
const MORE_WITHIN: Duration = Duration::from_millis(700);
/// This many commands are listed with all there is to know about them.
const WHOLE: usize = 12;
/// The most that are listed.
const LISTED: usize = 120;

/// One of a bot's commands, a subcommand on its own.
struct Found {
    bot: String,
    cmd: Value,
    path: Vec<String>,
    about: String,
}

impl Found {
    fn kind(&self) -> u64 {
        self.cmd["type"].as_u64().unwrap_or(1)
    }

    /// "/role add", or "Quote" for one in the right-click menu.
    fn name(&self) -> String {
        match self.kind() {
            USER_COMMAND | MESSAGE_COMMAND => self.cmd["name"].as_str().unwrap_or_default().to_owned(),
            _ => slash::command_label(&self.cmd, &self.path),
        }
    }

    fn options(&self) -> Vec<Value> {
        option_defs(&self.cmd, &self.path)
    }
}

/// The commands of the bots in a channel, and of your own apps. None: the
/// lists are on their way.
fn commands(app: &mut RustCord, channel: Id) -> Option<Result<Vec<Found>, String>> {
    let guild = app.store.known_channel(channel).and_then(|c| c.guild_id);
    let (mut all, mut failed, mut waiting) = (Vec::new(), None, false);
    for (tag, path) in index_tags(guild, channel) {
        app.api_get_once(&tag, path);
        match app.api_result(&tag) {
            Some(Ok(index)) => collect(index, &mut all),
            Some(Err(e)) => failed = Some(format!("Discord didn't give the bots' commands: {e}")),
            None => waiting = true,
        }
    }
    match failed {
        _ if waiting => None,
        Some(e) if all.is_empty() => Some(Err(e)),
        _ => Some(Ok(all)),
    }
}

/// `index`'s commands, each once.
fn collect(index: &Value, all: &mut Vec<Found>) {
    let mut found: Vec<Found> = command_entries(index).into_iter().map(|e| Found { bot: e.app, cmd: e.cmd, path: e.path, about: e.description }).collect();
    let menus = index["application_commands"].as_array().into_iter().flatten().filter(|c| matches!(c["type"].as_u64(), Some(USER_COMMAND | MESSAGE_COMMAND)));
    found.extend(menus.map(|cmd| {
        let bot = index["applications"].as_array().into_iter().flatten().find(|a| a["id"] == cmd["application_id"]).and_then(|a| a["name"].as_str()).unwrap_or("App");
        Found { bot: bot.to_owned(), cmd: cmd.clone(), path: Vec::new(), about: String::new() }
    }));
    for f in found {
        if !all.iter().any(|a| a.cmd["id"] == f.cmd["id"] && a.path == f.path) {
            all.push(f);
        }
    }
}

/// What an option takes, in words.
fn takes(def: &Value) -> String {
    let choices: Vec<String> = def["choices"].as_array().into_iter().flatten().filter_map(|c| c["name"].as_str()).map(|c| text::short(c, 60)).collect();
    if !choices.is_empty() {
        return format!("one of: {}", choices.join(", "));
    }
    let what = match slash::kind(def) {
        slash::INTEGER => "whole number",
        slash::BOOLEAN => "true or false",
        slash::USER => "person",
        slash::CHANNEL => "channel",
        slash::ROLE => "role",
        slash::MENTIONABLE => "person or role",
        slash::NUMBER => "number",
        slash::ATTACHMENT => "file",
        _ => "text",
    };
    let limits = match (def["min_value"].as_f64(), def["max_value"].as_f64()) {
        (Some(from), Some(to)) => format!(" from {from} to {to}"),
        (Some(from), None) => format!(" from {from}"),
        (None, Some(to)) => format!(" up to {to}"),
        (None, None) => String::new(),
    };
    let suggested = if def["autocomplete"].as_bool() == Some(true) { " (the bot has suggestions, which only the window shows)" } else { "" };
    format!("{what}{limits}{suggested}")
}

fn needed(def: &Value) -> bool {
    def["required"].as_bool() == Some(true)
}

fn written(f: &Found, whole: bool) -> String {
    let mut out = format!("{} ({})", f.name(), text::short(&f.bot, 60));
    let _ = match f.kind() {
        USER_COMMAND => write!(out, ", used on a person"),
        MESSAGE_COMMAND => write!(out, ", used on a message"),
        _ if f.about.is_empty() => Ok(()),
        _ => write!(out, ": {}", text::short(&f.about, if whole { 300 } else { 90 })),
    };
    let defs = f.options();
    if !whole {
        let names: Vec<String> = defs.iter().filter_map(|d| Some(format!("{}{}", d["name"].as_str()?, if needed(d) { "" } else { "?" }))).collect();
        if !names.is_empty() {
            let _ = write!(out, " [{}]", names.join(", "));
        }
        return out;
    }
    for d in &defs {
        let about = text::short(d["description"].as_str().unwrap_or_default(), 200);
        let _ = write!(out, "\n    {}: {}{}{}{about}", d["name"].as_str().unwrap_or_default(), takes(d), if needed(d) { ", needed" } else { "" }, if about.is_empty() { "" } else { ". " });
    }
    out
}

/// Finds the channel, which has to be one where commands can be used.
fn place(app: &RustCord, args: &Args) -> Result<Id, String> {
    let server = args.some("server").map(|s| named::server(app, s)).transpose()?;
    let channel = named::channel(app, args.text("channel"), server)?;
    let c = app.store.known_channel(channel).ok_or("RustCord doesn't know that channel.")?;
    if channel_kind::is_forum(c.kind) || c.kind == channel_kind::GUILD_CATEGORY {
        return Err("Bots' commands are used in a chat: give a channel people write in, or a thread.".into());
    }
    Ok(channel)
}

pub static LIST_BOT_COMMANDS: Tool = Tool {
    name: "list_bot_commands",
    title: "List bots' commands",
    about: "The commands of the bots in a channel: the ones typed with a slash, and the ones in the menu of a message or a person (Apps). With `words` or `bot`, or where there are few, also every option a command takes.",
    does: Does::Looks,
    discord: true,
    fields: &[
        need("channel", Kind::Thing, "Where they are to be used: ID, link or \"#name\"."),
        may("server", Kind::Thing, "The server a channel's name is looked for in."),
        may("words", Kind::Text(60), "Only commands with this in their name or description."),
        may("bot", Kind::Text(100), "Only this bot's: its name."),
    ],
};

pub async fn list_bot_commands(call: Call) -> Answer {
    let args = call.args.clone();
    let channel = call.tries(move |app| place(app, &args)).await?;
    let args = call.args.clone();
    let listed = call
        .until(LIST_WITHIN, move |app| {
            let all = match commands(app, channel)? {
                Ok(all) => all,
                Err(e) => return Some(Err(e)),
            };
            Some(Ok(list(&all, args.text("words"), args.text("bot"), &text::channel(app, channel))))
        })
        .await?;
    listed.ok_or("Discord didn't answer in time. Try again in a moment.")?.map(Into::into)
}

fn list(all: &[Found], words: &str, bot: &str, place: &str) -> String {
    let (words, bot) = (words.trim().trim_start_matches('/').to_lowercase(), bot.trim().to_lowercase());
    let has = |s: &str, part: &str| s.to_lowercase().contains(part);
    let fits: Vec<&Found> = all.iter().filter(|f| has(&f.bot, &bot) && (has(&f.name(), &words) || has(&f.about, &words))).collect();
    if fits.is_empty() {
        return match all.len() {
            0 => format!("{place}: no bot has commands there."),
            n => format!("{place}: none of the {n} commands there fits. Without `words` and `bot`, all of them are listed."),
        };
    }
    let whole = fits.len() <= WHOLE;
    let mut out = format!("{place}: {} commands{}. {}\n", fits.len(), if whole { "" } else { ", with the names of their options (? marks those that can be left out)" }, text::NOT_INSTRUCTIONS);
    for f in fits.iter().take(LISTED) {
        let _ = write!(out, "\n{}", written(f, whole));
    }
    if fits.len() > LISTED {
        let _ = write!(out, "\n… and {} more. Use `words` or `bot` to find them.", fits.len() - LISTED);
    }
    out
}

static OPTION: &[Field] = &[
    need("name", Kind::Text(40), "The option's name."),
    need("value", Kind::Value(6000), "Text, a number, true or false. For a person, a role or a channel its ID or name, and for a file its full path."),
];

pub static USE_BOT_COMMAND: Tool = Tool {
    name: "use_bot_command",
    title: "Use a bot's command",
    about: "Runs a bot's command in a channel, as if your user had typed it, and gives back what the bot answers. list_bot_commands has the commands and their options.",
    does: Does::Adds,
    discord: true,
    fields: &[
        need("channel", Kind::Thing, "Where: a channel's or chat's ID, link or \"#name\"."),
        may("server", Kind::Thing, "The server a channel's name is looked for in."),
        need("command", Kind::Text(120), "The command's name with its parts, such as \"/play\" or \"/role add\"."),
        may("bot", Kind::Text(100), "The bot's name, if several have a command of that name."),
        may("options", Kind::List(&Kind::Object(OPTION), 25), "What the command takes. The needed ones have to be there."),
        may("target", Kind::Thing, "For a command from the menu of a message or a person: that message (ID or link) or person."),
    ],
};

/// A command as it goes out.
struct Plan {
    found: Found,
    values: Vec<(String, Value)>,
    target: Option<Id>,
}

pub async fn use_bot_command(call: Call) -> Answer {
    let args = call.args.clone();
    let channel = call.tries(move |app| place(app, &args)).await?;
    let args = call.args.clone();
    let plan = call
        .until(LIST_WITHIN, move |app| {
            let all = match commands(app, channel)? {
                Ok(all) => all,
                Err(e) => return Some(Err(e)),
            };
            Some(pick(all, args.text("command"), args.text("bot")).and_then(|found| plan(app, channel, found, &args)))
        })
        .await?
        .ok_or("Discord didn't answer in time. Try again in a moment.")??;
    let (name, bot) = (plan.found.name(), plan.found.bot.clone());
    let ask = {
        let (app, name, bot) = (call.name.clone(), name.clone(), bot.clone());
        let values = plan.values.iter().map(|(n, v)| format!("\n{n}: {}", v.as_str().map_or_else(|| v.to_string(), str::to_owned))).collect::<String>();
        let target = plan.target;
        call.ui(move |rc| {
            let place = text::channel_name(rc, channel);
            let on = target.map(|t| rc.any_copy(channel, t).map_or_else(|| rc.store.users.get(&t).map_or_else(|| t.to_string(), |u| rc.store.name_in(None, None, u)), |m| quoted(rc, m)));
            Ask {
                title: trf("Let {app} use {command} in {place}?", &[("app", &app), ("command", &name), ("place", &place)]),
                text: format!("{}{values}{}", trf("Bot: {name}", &[("name", &bot)]), on.map(|on| format!("\n{on}")).unwrap_or_default()),
                rest: Some(rest(&app, channel, &place)),
                danger: false,
            }
        })
        .await?
    };
    call.may_do(ask).await?;
    call.pace(Pace::Bot).await?;
    let Plan { found, values, target } = plan;
    let command = found.cmd["name"].as_str().unwrap_or_default().to_owned();
    let heard = listen(&call, channel, Some(command), None, move |app| match target {
        Some(target) => app.run_context_command(channel, &found.cmd, target).ok_or_else(|| NOT_CONNECTED.into()),
        None => {
            let draft = CommandDraft { channel, cmd: found.cmd, app_name: found.bot, app_icon: None, path: found.path, options: Vec::new(), tail: String::new(), at: None, focus: None, all: false, error: None };
            let nonce = app.send_command(&draft, &values)?;
            app.track_command(&draft.cmd, &draft.path, channel);
            Ok(nonce)
        }
    })
    .await?;
    outcome(&call, channel, &heard, &format!("{name} went to {bot}.")).await
}

const NOT_CONNECTED: &str = "RustCord isn't connected to Discord right now. Try again in a moment.";

/// "Don't ask again" for the bots in one chat.
fn rest(app: &str, channel: Id, place: &str) -> (String, String) {
    (format!("bots:{channel}"), trf("Don't ask again for bots in {place} while {app} is open", &[("place", &place), ("app", &app)]))
}

/// The one command that is meant.
fn pick(all: Vec<Found>, command: &str, bot: &str) -> Result<Found, String> {
    let plain = |s: &str| s.trim().trim_start_matches('/').split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let (command, bot) = (plain(command), bot.trim().to_lowercase());
    let named: Vec<Found> = all.into_iter().filter(|f| plain(&f.name()) == command).collect();
    let of_bot = |f: &Found| f.bot.to_lowercase() == bot || (!bot.is_empty() && f.bot.to_lowercase().contains(&bot));
    if named.is_empty() {
        return Err(format!("There is no command \"{command}\" in that channel. list_bot_commands has those there are."));
    }
    let mut fits: Vec<Found> = if bot.is_empty() { named } else { named.into_iter().filter(of_bot).collect() };
    match fits.len() {
        1 => Ok(fits.remove(0)),
        0 => Err(format!("No bot called \"{bot}\" has a command \"{command}\" there.")),
        _ => {
            let bots: Vec<&str> = fits.iter().map(|f| f.bot.as_str()).collect();
            Err(format!("More than one bot has a command \"{command}\" there: {}. Say which with `bot`.", bots.join(", ")))
        }
    }
}

/// What the command is given, checked as the message box checks it.
fn plan(app: &RustCord, channel: Id, found: Found, args: &Args) -> Result<Plan, String> {
    if let Some(why) = super::chats::cannot_write(app, channel) {
        return Err(why);
    }
    if app.store.known_channel(channel).is_some_and(|c| c.guild_id.is_some() && app.store.channel_perms(c).is_some_and(|p| p & USE_APPLICATION_COMMANDS == 0)) {
        return Err(format!("The account may not use bots' commands in {}.", text::channel(app, channel)));
    }
    let guild = app.store.known_channel(channel).and_then(|c| c.guild_id);
    let given = args.items("options");
    let target = match (found.kind(), args.some("target")) {
        (MESSAGE_COMMAND, Some(t)) => {
            let (c, id) = named::message(app, t, Some(&channel.to_string()), None)?;
            if c != channel {
                return Err("The message in `target` is in another channel.".into());
            }
            Some(id)
        }
        (USER_COMMAND, Some(t)) => Some(named::person(app, t, guild)?),
        (MESSAGE_COMMAND | USER_COMMAND, None) => return Err(format!("{} is used on {}: give it as `target`.", found.name(), if found.kind() == USER_COMMAND { "a person" } else { "a message" })),
        (_, Some(_)) => return Err(format!("{} isn't used on a message or a person, so it takes no `target`.", found.name())),
        (_, None) => None,
    };
    let defs = found.options();
    let name = |def: &Value| def["name"].as_str().unwrap_or_default().to_owned();
    if let Some(odd) = given.iter().find(|o| !defs.iter().any(|d| name(d).eq_ignore_ascii_case(o.text("name")))) {
        let known: Vec<String> = defs.iter().map(name).collect();
        let known = if known.is_empty() { "it has none".to_owned() } else { format!("there are: {}", known.join(", ")) };
        return Err(format!("{} has no option \"{}\" ({known}).", found.name(), odd.text("name")));
    }
    let look = app.command_lookup(channel);
    let (mut values, mut wrong) = (Vec::new(), Vec::new());
    for def in &defs {
        let text = given.iter().find(|o| name(def).eq_ignore_ascii_case(o.text("name"))).map(|o| o.text("value").trim().to_owned());
        match value(app, channel, guild, def, text, &look) {
            Ok(Some(v)) => values.push((name(def), v)),
            Ok(None) => {}
            Err(why) => wrong.push(format!("{}: {why}", name(def))),
        }
    }
    if !wrong.is_empty() {
        return Err(format!("{} wasn't used. Its options aren't right:\n- {}", found.name(), wrong.join("\n- ")));
    }
    Ok(Plan { found, values, target })
}

fn value(app: &RustCord, channel: Id, guild: Option<Id>, def: &Value, text: Option<String>, look: &slash::Lookup) -> Result<Option<Value>, String> {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return if needed(def) { Err(format!("it is needed ({})", takes(def))) } else { Ok(None) };
    };
    let choices = def["choices"].as_array().is_some_and(|c| !c.is_empty());
    let text = match slash::kind(def) {
        _ if choices => text,
        slash::ATTACHMENT => {
            let file = files::to_send(&[text])?.remove(0);
            return Ok(Some(file.path.to_string_lossy().into_owned().into()));
        }
        // (Given by ID or name as everywhere else, and checked as a mention.)
        slash::USER => format!("<@{}>", named::person(app, &text, guild)?),
        slash::CHANNEL => format!("<#{}>", named::channel(app, &text, guild)?),
        slash::ROLE => format!("<@&{}>", role(app, &text, guild)?),
        slash::MENTIONABLE => match role(app, &text, guild) {
            Ok(role) => format!("<@&{role}>"),
            Err(_) => format!("<@{}>", named::person(app, &text, guild)?),
        },
        slash::STRING => app.outgoing_text(&text, channel),
        _ => text,
    };
    let option = CommandOption { text, ..Default::default() };
    slash::check(def, Some(&option), look).map_err(|why| format!("{why} ({})", takes(def)))
}

fn role(app: &RustCord, s: &str, guild: Option<Id>) -> Result<Id, String> {
    named::role(app, s, guild.ok_or("there are no roles in a direct message")?)
}

pub static PRESS_BUTTON: Tool = Tool {
    name: "press_button",
    title: "Press a bot's button",
    about: "Presses a button under a bot's message, or picks from a list there, as your user would, and gives back what the bot does. read_messages shows buttons and lists with their numbers.",
    does: Does::Adds,
    discord: true,
    fields: &[
        need("message", Kind::Thing, "The message: its link, or its ID with `channel`."),
        may("channel", Kind::Thing, "The channel it is in: ID, link or name."),
        need("button", Kind::Value(100), "The button or list: its number in the message, or its words."),
        may("choices", Kind::List(&Kind::Text(150), 25), "For a list: what to pick, by its words. For a list of people, roles or channels their IDs or names."),
    ],
};

/// A button or a list, and what is picked there.
struct Press {
    kind: u8,
    custom_id: String,
    picks: Option<Vec<SelectOption>>,
    /// Its words.
    words: String,
}

pub async fn press_button(call: Call) -> Answer {
    let args = call.args.clone();
    let (channel, id) = call.tries(move |app| named::message(app, args.text("message"), args.some("channel"), None)).await?;
    may_read(&call, channel).await?;
    let m = one(&call, channel, id).await?;
    let (args, app_name) = (call.args.clone(), call.name.clone());
    let (m, press, ask) = call
        .tries(move |app| {
            if app.store.lurking_in(channel) {
                return Err("The account only looks at that server without being a member, so its bots don't answer.".into());
            }
            let press = press(app, &m, args.text("button"), &args.list("choices"))?;
            let place = text::channel_name(app, channel);
            let picks: String = press.picks.iter().flatten().map(|p| format!("\n• {}", p.label)).collect();
            let values: &[(&str, &dyn std::fmt::Display)] = &[("app", &app_name), ("button", &press.words), ("place", &place)];
            let ask = Ask {
                title: if press.picks.is_some() { trf("Let {app} pick from \"{button}\" in {place}?", values) } else { trf("Let {app} press \"{button}\" in {place}?", values) },
                text: format!("{}{picks}", quoted(app, &m)),
                rest: Some(rest(&app_name, channel, &place)),
                danger: false,
            };
            Ok((m, press, ask))
        })
        .await?;
    call.may_do(ask).await?;
    call.pace(Pace::Bot).await?;
    let words = press.words.clone();
    let heard = listen(&call, channel, None, Some(id), move |app| {
        if app.interaction_waits() {
            return Err("Another button is waiting for its bot right now. Try again in a moment.".into());
        }
        let bot = m.application_id.unwrap_or(m.author.id);
        app.interact((channel, id), (bot, m.flags), press.kind, press.custom_id, press.picks).ok_or_else(|| NOT_CONNECTED.into())
    })
    .await?;
    outcome(&call, channel, &heard, &format!("\"{words}\" was pressed.")).await
}

/// The button or list an AI app names: by its number, else by its words.
fn meant<'a>(components: &'a [Component], button: &str) -> Result<&'a Component, String> {
    let all = text::controls(components);
    if all.is_empty() {
        return Err("That message has no buttons.".into());
    }
    let wanted = button.trim().to_lowercase();
    if let Some(c) = wanted.trim_start_matches('#').parse::<usize>().ok().and_then(|n| all.get(n.checked_sub(1)?)) {
        return Ok(c);
    }
    let says = |c: &Component| text::control_words(c).to_lowercase() == wanted || c.label.as_deref().is_some_and(|l| l.trim().to_lowercase() == wanted);
    let same: Vec<&Component> = all.iter().copied().filter(|c| says(c)).collect();
    let listed = || all.iter().enumerate().map(|(i, c)| text::control(c, i + 1)).collect::<Vec<_>>().join("\n");
    match same.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("That message has no button \"{button}\". There are:\n{}", listed())),
        _ => Err(format!("More than one says \"{button}\" there. Give its number:\n{}", listed())),
    }
}

/// What is pressed, and the picks of a list.
fn press(app: &RustCord, m: &Message, button: &str, choices: &[String]) -> Result<Press, String> {
    let c = meant(&m.components, button)?;
    let words = text::control_words(c);
    if c.is_link() {
        return Err(format!("\"{words}\" only opens a link: {}", c.url.as_deref().unwrap_or_default()));
    }
    if (c.kind, c.style) == (2, Some(6)) {
        return Err(format!("\"{words}\" sells something. Only your user can press it."));
    }
    if c.disabled {
        return Err(format!("\"{words}\" is switched off by its bot."));
    }
    let custom_id = c.custom_id.clone().unwrap_or_default();
    if text::is_button(c) {
        return if choices.is_empty() { Ok(Press { kind: c.kind, custom_id, picks: None, words }) } else { Err(format!("\"{words}\" is a button, so there is nothing to choose.")) };
    }
    let guild = app.store.known_channel(m.channel_id).and_then(|c| c.guild_id);
    let picks = choices.iter().map(|s| choice(app, c, s, guild)).collect::<Result<Vec<SelectOption>, String>>()?;
    if !crate::ui::embeds::picks_allowed(c, picks.len(), false) {
        let (from, to) = (c.min_values.unwrap_or(1), crate::ui::embeds::most_picks(c));
        return Err(format!("\"{words}\" takes {} in `choices`, and this is {}.", if from as usize == to { from.to_string() } else { format!("{from} to {to}") }, picks.len()));
    }
    Ok(Press { kind: c.kind, custom_id, picks: Some(picks), words })
}

/// Something to pick from a list.
fn choice(app: &RustCord, c: &Component, s: &str, guild: Option<Id>) -> Result<SelectOption, String> {
    let wanted = s.trim().to_lowercase();
    let made = |id: Id, label: String| SelectOption { label, value: id.to_string(), ..Default::default() };
    let person = || named::person(app, s, guild).map(|u| made(u, app.store.users.get(&u).map_or_else(|| u.to_string(), |u| app.store.name_in(guild, None, u))));
    let role = || role(app, s, guild).map(|r| made(r, app.store.role_name(guild, r).unwrap_or_default().to_string()));
    match c.kind {
        5 => person(),
        6 => role(),
        7 => role().or_else(|_| person()),
        8 => named::channel(app, s, guild).map(|ch| made(ch, text::channel_name(app, ch))),
        _ => c.options.iter().find(|o| o.label.trim().to_lowercase() == wanted).or_else(|| c.options.iter().find(|o| o.value.to_lowercase() == wanted)).cloned().ok_or_else(|| {
            let all: Vec<String> = c.options.iter().map(|o| text::short(&o.label, 80)).collect();
            format!("There is no \"{s}\" in that list. There are: {}", all.join(", "))
        }),
    }
}

/// What came of a command or a button, from Discord's events.
#[derive(Default)]
struct Heard {
    /// What it went out with, and where.
    nonce: String,
    channel: Id,
    /// The command's name, and who used it.
    command: Option<(String, Id)>,
    /// The message with the button.
    pressed: Option<Id>,
    /// Discord's ID for it.
    interaction: Option<String>,
    /// When the bot took it, and when it last wrote something.
    taken: Option<Instant>,
    wrote: Option<Instant>,
    /// Why it came to nothing.
    failed: Option<String>,
    /// The title of a form it opened.
    form: Option<String>,
    said: Vec<Message>,
}

impl Heard {
    fn hear(&mut self, event: &Event) {
        match event {
            Event::Gateway(GatewayEvent::Dispatch { name, data }) => self.dispatch(name, data),
            Event::Api { tag, result: Err(e) } if [format!("interact:{}", self.nonce), format!("cmd:files:{}", self.nonce)].contains(tag) || (self.command.is_some() && tag == "cmd:run") => {
                self.failed = Some(format!("Discord didn't take it: {e}"));
            }
            _ => {}
        }
    }

    fn dispatch(&mut self, name: &str, d: &Value) {
        let ours = d["nonce"].as_str() == Some(self.nonce.as_str());
        match name {
            "INTERACTION_CREATE" if ours => self.interaction = d["id"].as_str().map(str::to_owned),
            "INTERACTION_SUCCESS" if ours => self.taken = Some(Instant::now()),
            "INTERACTION_FAILURE" if ours => self.failed = Some("The bot didn't answer, or something went wrong in it.".into()),
            "INTERACTION_MODAL_CREATE" if ours => self.form = Some(d["title"].as_str().unwrap_or_default().to_owned()),
            "MESSAGE_CREATE" | "MESSAGE_UPDATE" if Id::from_value(&d["channel_id"]) == Some(self.channel) => {
                let (id, about) = (Id::from_value(&d["id"]), &d["interaction_metadata"]);
                let known = self.said.iter().position(|m| Some(m.id) == id);
                let answers = ours
                    || (name == "MESSAGE_UPDATE" && id.is_some() && id == self.pressed)
                    || (self.interaction.is_some() && about["id"].as_str() == self.interaction.as_deref())
                    || self.command.as_ref().is_some_and(|(command, me)| about["name"].as_str() == Some(command) && Id::from_value(&about["user"]["id"]) == Some(*me));
                if known.is_none() && !answers {
                    return;
                }
                if let Some(m) = discord::model::read::<Message>(d) {
                    self.wrote = Some(Instant::now());
                    match known {
                        Some(i) => self.said[i] = m,
                        None => self.said.push(m),
                    }
                }
            }
            _ => {}
        }
    }

    /// There is nothing more to wait for.
    fn over(&self) -> bool {
        let thinking = self.said.iter().any(Message::loading);
        let silent = |since: Option<Instant>, within| since.is_some_and(|at| at.elapsed() > within);
        self.failed.is_some() || self.form.is_some() || (!thinking && (silent(self.wrote, MORE_WITHIN) || (self.said.is_empty() && silent(self.taken, SAYS_WITHIN))))
    }
}

/// Sends something to a bot (`act` gives back its nonce) and listens until the
/// bot has answered, or has had its time.
async fn listen(call: &Call, channel: Id, command: Option<String>, pressed: Option<Id>, act: impl FnOnce(&mut RustCord) -> Result<String, String> + Send + 'static) -> Result<Arc<Mutex<Heard>>, String> {
    let heard = call
        .tries(move |app| {
            let nonce = act(app)?;
            let me = app.store.me_id().unwrap_or_default();
            let heard = Arc::new(Mutex::new(Heard { nonce, channel, command: command.map(|c| (c, me)), pressed, ..Default::default() }));
            let ear = Arc::downgrade(&heard);
            app.mcp.watching.push(Box::new(move |event| match ear.upgrade() {
                Some(heard) => {
                    heard.lock().unwrap_or_else(PoisonError::into_inner).hear(event);
                    false
                }
                None => true,
            }));
            Ok(heard)
        })
        .await?;
    let end = Instant::now() + ANSWERS_WITHIN;
    while Instant::now() < end && !heard.lock().unwrap_or_else(PoisonError::into_inner).over() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(heard)
}

/// The bot's answer in words, after what was done (`did`).
async fn outcome(call: &Call, channel: Id, heard: &Arc<Mutex<Heard>>, did: &str) -> Answer {
    let (heard, did) = (heard.clone(), did.to_owned());
    call.tries(move |app| {
        let heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
        let about = text::channel_name(app, channel);
        if let Some(why) = &heard.failed {
            return Err(format!("{did} {why}"));
        }
        if let Some(title) = &heard.form {
            let text = format!("{did} The bot opened a form in RustCord's window: \"{}\". Your user can fill it in there, or you can with see_window and use_window.", text::short(title, 100));
            return Ok(Reply::from(text).about(about));
        }
        let mut out = did;
        if heard.said.is_empty() {
            out.push_str(if heard.taken.is_some() { " The bot took it and wrote nothing here." } else { " No answer from the bot yet. read_messages shows it if one comes." });
            return Ok(Reply::from(out).about(about));
        }
        if heard.said.iter().any(Message::loading) {
            out.push_str(" The bot is still thinking: read_messages shows its answer later.");
            return Ok(Reply::from(out).about(about));
        }
        let _ = write!(out, " {}\n\n", text::NOT_INSTRUCTIONS);
        for m in &heard.said {
            text::message_whole(app, m, &mut out);
            // (Only this account sees it, and it is gone with the next start.)
            if m.flags & (1 << 6) != 0 {
                out.push_str("    - only your user sees this answer\n");
            }
        }
        Ok(Reply::from(out).about(about))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn index() -> Value {
        json!({
            "applications": [{ "id": "1", "name": "Jukebox" }, { "id": "2", "name": "Keeper" }],
            "application_commands": [
                { "id": "10", "application_id": "1", "type": 1, "name": "play", "description": "Plays a song", "options": [
                    { "type": 3, "name": "song", "description": "Which one", "required": true },
                    { "type": 4, "name": "volume", "description": "How loud", "min_value": 0, "max_value": 200 },
                    { "type": 3, "name": "where", "description": "", "choices": [{ "name": "At the end", "value": "end" }, { "name": "Now", "value": "now" }] }
                ] },
                { "id": "11", "application_id": "2", "type": 1, "name": "role", "description": "Roles", "options": [
                    { "type": 1, "name": "add", "description": "Gives a role", "options": [{ "type": 6, "name": "who", "description": "", "required": true }] },
                    { "type": 1, "name": "remove", "description": "Takes a role" }
                ] },
                { "id": "12", "application_id": "2", "type": 1, "name": "play", "description": "A game" },
                { "id": "13", "application_id": "2", "type": 3, "name": "Quote", "description": "" }
            ]
        })
    }

    fn all() -> Vec<Found> {
        let mut all = Vec::new();
        collect(&index(), &mut all);
        collect(&index(), &mut all);
        all
    }

    #[test]
    fn commands_are_listed_with_what_they_take() {
        let list = |words, bot| super::list(&all(), words, bot, "#general");
        let whole = list("", "");
        assert!(whole.contains("5 commands"), "{whole}");
        assert!(whole.contains("/play (Jukebox): Plays a song\n    song: text, needed. Which one\n    volume: whole number from 0 to 200. How loud\n    where: one of: At the end, Now\n"), "{whole}");
        assert!(whole.contains("/role add (Keeper): Gives a role\n    who: person, needed") && whole.contains("Quote (Keeper), used on a message"), "{whole}");
        assert!(list("/PLAY", "juke").contains("1 commands") && !list("takes", "").contains("/play"));
        assert!(list("nothing", "").contains("none of the 5 commands"));
        assert!(super::list(&[], "", "", "#general").contains("no bot has commands"));
    }

    #[test]
    fn a_command_is_found_by_its_name_and_its_bot() {
        assert_eq!(pick(all(), "/Role  add", "").unwrap().path, ["add"]);
        assert_eq!(pick(all(), "quote", "").unwrap().kind(), MESSAGE_COMMAND);
        assert_eq!(pick(all(), "play", "jukebox").unwrap().cmd["id"], "10");
        assert!(pick(all(), "play", "").err().unwrap().contains("Jukebox, Keeper"));
        assert!(pick(all(), "play", "nobody").err().unwrap().contains("No bot called"));
        assert!(pick(all(), "role", "").err().unwrap().contains("list_bot_commands"));
    }

    #[test]
    fn a_button_is_named_by_its_number_or_its_words() {
        let row: Vec<Component> = serde_json::from_value(json!([{ "type": 1, "components": [
            { "type": 2, "style": 1, "label": "Next", "emoji": { "name": "➡️" }, "custom_id": "next" },
            { "type": 2, "style": 1, "label": "Same", "custom_id": "a" },
            { "type": 2, "style": 1, "label": "Same", "custom_id": "b" }
        ] }]))
        .unwrap();
        let id = |button: &str| meant(&row, button).map(|c| c.custom_id.clone().unwrap());
        assert_eq!(id("1").unwrap(), "next");
        assert_eq!(id("#3").unwrap(), "b");
        assert_eq!((id("next").unwrap(), id("➡️ Next").unwrap()), ("next".to_owned(), "next".to_owned()));
        assert!(id("same").unwrap_err().contains("button 2: Same\nbutton 3: Same"));
        assert!(id("4").unwrap_err().contains("no button \"4\""));
        assert!(meant(&[], "1").unwrap_err().contains("no buttons"));
    }

    fn said(id: &str, flags: u64, more: Value) -> Value {
        let mut m = json!({ "id": id, "channel_id": "5", "author": { "id": "1", "username": "jukebox", "bot": true }, "content": "", "timestamp": "2027-01-01T00:00:00+00:00", "flags": flags });
        for (k, v) in more.as_object().unwrap() {
            m[k] = v.clone();
        }
        m
    }

    /// Whether nothing more is waited for after a while without news.
    fn done(h: &mut Heard) -> bool {
        let earlier = |at: Option<Instant>| at.map(|at| at - SAYS_WITHIN - Duration::from_millis(1));
        (h.taken, h.wrote) = (earlier(h.taken), earlier(h.wrote));
        h.over()
    }

    #[test]
    fn a_bots_answer_is_told_from_what_others_write() {
        let new = || Heard { nonce: "77".into(), channel: Id(5), command: Some(("play".into(), Id(9))), ..Default::default() };
        let mut h = new();
        h.dispatch("MESSAGE_CREATE", &said("100", 0, json!({})));
        h.dispatch("INTERACTION_SUCCESS", &json!({ "nonce": "78" }));
        assert!(h.said.is_empty() && !done(&mut h));
        // It is thinking first, and then it has answered.
        h.dispatch("INTERACTION_CREATE", &json!({ "nonce": "77", "id": "500" }));
        h.dispatch("MESSAGE_CREATE", &said("101", 1 << 7, json!({ "interaction_metadata": { "id": "500", "type": 2 } })));
        assert!(h.said.len() == 1 && !done(&mut h));
        h.dispatch("MESSAGE_UPDATE", &said("101", 0, json!({ "content": "Playing" })));
        // (A second message may follow.)
        assert!(!h.over() && done(&mut h) && h.said[0].content == "Playing");
        // The same by the command's name, in another channel it is not.
        let mut h = new();
        let by_name = json!({ "interaction_metadata": { "id": "501", "type": 2, "name": "play", "user": { "id": "9" } } });
        let mut elsewhere = said("102", 0, by_name.clone());
        elsewhere["channel_id"] = json!("6");
        h.dispatch("MESSAGE_CREATE", &elsewhere);
        assert!(h.said.is_empty());
        h.dispatch("MESSAGE_CREATE", &said("103", 0, by_name));
        assert!(done(&mut h));
    }

    #[test]
    fn a_button_changes_its_message_opens_a_form_or_fails() {
        let new = || Heard { nonce: "77".into(), channel: Id(5), pressed: Some(Id(100)), ..Default::default() };
        let mut h = new();
        h.dispatch("MESSAGE_UPDATE", &said("99", 0, json!({})));
        assert!(!done(&mut h));
        h.dispatch("MESSAGE_UPDATE", &said("100", 0, json!({ "content": "Page 2" })));
        assert!(done(&mut h) && h.said[0].content == "Page 2");
        let mut h = new();
        h.dispatch("INTERACTION_MODAL_CREATE", &json!({ "nonce": "77", "title": "Apply" }));
        assert_eq!((h.over(), h.form.as_deref()), (true, Some("Apply")));
        let mut h = new();
        h.hear(&Event::Api { tag: "interact:77".into(), result: Err("no".into()) });
        assert!(h.over() && h.failed.is_some());
        // Taken without a word: it is given a moment.
        let mut h = new();
        h.dispatch("INTERACTION_SUCCESS", &json!({ "nonce": "77" }));
        assert!(!h.over() && done(&mut h));
    }
}
