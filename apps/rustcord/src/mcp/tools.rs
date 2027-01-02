//! Every tool an AI app has, and what runs it. Each works through the code
//! RustCord's own window uses, so what it sends Discord is what a click
//! there would send.

mod account;
mod bots;
mod calls;
mod chats;
mod inbox;
mod members;
mod messages;
mod people;
mod places;
mod server_edit;
mod servers;
mod settings;
mod threads;
mod window;

use super::schema::{need, Does, Kind, Tool};
use super::server::{Call, Running};
use serde_json::Value;

type Run = fn(Call) -> Running;

/// Waits for a call that wasn't done in time (see `server::Conn::finish`).
pub const CHECK: &str = "check_request";

static CHECK_REQUEST: Tool = Tool {
    name: CHECK,
    title: "Wait for an earlier request",
    about: "Waits for something that an earlier answer said isn't done yet, such as RustCord's user answering a question, and gives its result.",
    does: Does::Looks,
    discord: false,
    fields: &[need("id", Kind::Text(20), "The ID from that answer.")],
};

/// The tools in the order AI apps list them: what looks comes first.
pub static ALL: &[(&Tool, Run)] = &[
    (&places::GET_OVERVIEW, |call| Box::pin(places::get_overview(call))),
    (&places::LIST_SERVERS, |call| Box::pin(places::list_servers(call))),
    (&places::LIST_CHANNELS, |call| Box::pin(places::list_channels(call))),
    (&places::LIST_DMS, |call| Box::pin(places::list_dms(call))),
    (&places::FIND, |call| Box::pin(places::find(call))),
    (&chats::READ_MESSAGES, |call| Box::pin(chats::read_messages(call))),
    (&messages::SEARCH_MESSAGES, |call| Box::pin(messages::search_messages(call))),
    (&messages::GET_MESSAGE, |call| Box::pin(messages::get_message(call))),
    (&messages::GET_FILE, |call| Box::pin(messages::get_file(call))),
    (&threads::LIST_THREADS, |call| Box::pin(threads::list_threads(call))),
    (&inbox::GET_INBOX, |call| Box::pin(inbox::get_inbox(call))),
    (&members::LIST_MEMBERS, |call| Box::pin(members::list_members(call))),
    (&people::LIST_FRIENDS, |call| Box::pin(people::list_friends(call))),
    (&people::GET_PERSON, |call| Box::pin(people::get_person(call))),
    (&servers::GET_SERVER, |call| Box::pin(servers::get_server(call))),
    (&servers::LOOK_UP_INVITE, |call| Box::pin(servers::look_up_invite(call))),
    (&calls::GET_CALL, |call| Box::pin(calls::get_call(call))),
    (&bots::LIST_BOT_COMMANDS, |call| Box::pin(bots::list_bot_commands(call))),
    (&settings::GET_SETTINGS, |call| Box::pin(settings::get_settings(call))),
    (&window::SEE_WINDOW, |call| Box::pin(window::see_window(call))),
    (&chats::SEND_MESSAGE, |call| Box::pin(chats::send_message(call))),
    (&messages::EDIT_MESSAGE, |call| Box::pin(messages::edit_message(call))),
    (&messages::DELETE_MESSAGES, |call| Box::pin(messages::delete_messages(call))),
    (&messages::REACT, |call| Box::pin(messages::react(call))),
    (&messages::MANAGE_MESSAGE, |call| Box::pin(messages::manage_message(call))),
    (&bots::USE_BOT_COMMAND, |call| Box::pin(bots::use_bot_command(call))),
    (&bots::PRESS_BUTTON, |call| Box::pin(bots::press_button(call))),
    (&threads::CREATE_THREAD, |call| Box::pin(threads::create_thread(call))),
    (&threads::MANAGE_THREAD, |call| Box::pin(threads::manage_thread(call))),
    (&people::MANAGE_FRIEND, |call| Box::pin(people::manage_friend(call))),
    (&people::MANAGE_GROUP, |call| Box::pin(people::manage_group(call))),
    (&members::MANAGE_MEMBERS, |call| Box::pin(members::manage_members(call))),
    (&server_edit::EDIT_SERVER, |call| Box::pin(server_edit::edit_server(call))),
    (&servers::CREATE_INVITE, |call| Box::pin(servers::create_invite(call))),
    (&servers::CREATE_SERVER, |call| Box::pin(servers::create_server(call))),
    (&servers::JOIN_SERVER, |call| Box::pin(servers::join_server(call))),
    (&servers::LEAVE_SERVER, |call| Box::pin(servers::leave_server(call))),
    (&calls::MANAGE_CALL, |call| Box::pin(calls::manage_call(call))),
    (&account::SET_STATUS, |call| Box::pin(account::set_status(call))),
    (&account::EDIT_PROFILE, |call| Box::pin(account::edit_profile(call))),
    (&account::SET_NOTIFICATIONS, |call| Box::pin(account::set_notifications(call))),
    (&account::ARRANGE_SERVERS, |call| Box::pin(account::arrange_servers(call))),
    (&settings::CHANGE_SETTINGS, |call| Box::pin(settings::change_settings(call))),
    (&inbox::CHANGE_SCHEDULED, |call| Box::pin(inbox::change_scheduled(call))),
    (&inbox::MARK_READ, |call| Box::pin(inbox::mark_read(call))),
    (&window::OPEN_IN_RUSTCORD, |call| Box::pin(window::open_in_rustcord(call))),
    (&window::USE_WINDOW, |call| Box::pin(window::use_window(call))),
    // (The connection answers this one itself.)
    (&CHECK_REQUEST, |_| Box::pin(async { Err("Nothing is waiting.".into()) })),
];

pub fn find(name: &str) -> Option<&'static Tool> {
    ALL.iter().find(|(tool, _)| tool.name == name).map(|(tool, _)| *tool)
}

/// All of them, as `tools/list` gives them.
pub fn listed() -> Value {
    Value::Array(ALL.iter().map(|(tool, _)| tool.listed()).collect())
}

pub fn run(call: Call) -> Running {
    match ALL.iter().find(|(tool, _)| std::ptr::eq(*tool, call.tool)) {
        Some((_, run)) => run(call),
        None => Box::pin(async { Err("There is no such tool.".into()) }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::schema::Field;

    /// Every field of a tool, the ones inside lists and objects too.
    fn fields(of: &'static [Field], at: &str, out: &mut Vec<(String, &'static Field)>) {
        for f in of {
            let name = format!("{at}.{}", f.name);
            out.push((name.clone(), f));
            let mut kind = &f.kind;
            while let Kind::List(of, _) = kind {
                kind = of;
            }
            if let Kind::Object(inner) = kind {
                fields(inner, &name, out);
            }
        }
    }

    #[test]
    fn the_tools_are_named_and_told_as_ai_apps_take_them() {
        let mut names = std::collections::HashSet::new();
        for (tool, _) in ALL {
            assert!(names.insert(tool.name), "{} is there twice", tool.name);
            assert!(tool.name.len() <= 40 && tool.name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{}", tool.name);
            // (Claude Code cuts a description at 2,048 characters.)
            assert!(!tool.title.is_empty() && tool.about.len() < 1500 && tool.about.ends_with('.'), "{}", tool.name);
            let mut all = Vec::new();
            fields(tool.fields, tool.name, &mut all);
            for (at, f) in all {
                assert!(f.name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{at}");
                assert!(!f.about.is_empty() || matches!(f.kind, Kind::Flag), "{at} says nothing about itself");
            }
        }
        for name in [CHECK, "get_overview", "find", "read_messages", "see_window", "use_window"] {
            assert!(super::super::protocol::INSTRUCTIONS.contains(name), "{name}");
        }
    }

    /// What the instructions and descriptions send an AI app to is there: a
    /// tool, or a field or a choice of one.
    #[test]
    fn nothing_is_named_that_is_not_there() {
        let mut known: std::collections::HashSet<&str> = ALL.iter().map(|(tool, _)| tool.name).collect();
        let mut said = vec![("the instructions".to_owned(), super::super::protocol::INSTRUCTIONS)];
        for (tool, _) in ALL {
            said.push((tool.name.to_owned(), tool.about));
            let mut all = Vec::new();
            fields(tool.fields, tool.name, &mut all);
            for (at, f) in all {
                said.push((at, f.about));
                known.insert(f.name);
                let mut kind = &f.kind;
                while let Kind::List(of, _) = kind {
                    kind = of;
                }
                if let Kind::OneOf(choices) = kind {
                    known.extend(*choices);
                }
            }
        }
        for (at, text) in said {
            for word in text.split(|c: char| !c.is_ascii_lowercase() && c != '_').filter(|w| w.trim_matches('_').contains('_')) {
                assert!(known.contains(word), "{at} names {word}");
            }
        }
    }

    /// An AI app carries the whole list in every conversation.
    #[test]
    fn the_list_stays_small() {
        let size = listed().to_string().len();
        assert!(size < 60_000, "{size} bytes");
    }
}
