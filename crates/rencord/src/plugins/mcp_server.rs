//! McpServer: Claude, Codex and other AI apps on this computer can use
//! RustCord for you, through the Model Context Protocol (MCP). The work is the
//! client's (apps/rustcord/src/mcp); this holds what you allow.

use crate::{Category, Plugin, PluginMeta, PluginSettings, SettingDef, SettingValue};

pub const ID: &str = "McpServer";
/// The setting: what an AI app may do without asking.
pub const MODE: &str = "mode";
/// The setting: what an AI app does is shown before it is done.
pub const SHOWS: &str = "shows";
/// The AI apps you let in, one per line (kept with the settings, not shown
/// as one: the plugin's window lists them).
pub const APPS: &str = "apps";

/// What an AI app may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Look, and change nothing.
    Look,
    /// Look at servers; anything private or anything it does asks you first.
    Ask,
    /// Everything, without a question.
    All,
}

impl Mode {
    pub fn of(settings: &PluginSettings) -> Self {
        match settings.text(MODE).as_str() {
            "look" => Mode::Look,
            "all" => Mode::All,
            _ => Mode::Ask,
        }
    }
}

/// The AI apps you let in.
pub fn apps(settings: &PluginSettings) -> Vec<String> {
    match settings.values().get(APPS) {
        Some(SettingValue::Text(list)) => list.lines().map(str::trim).filter(|app| !app.is_empty()).map(String::from).collect(),
        _ => Vec::new(),
    }
}

/// `apps` as it is kept.
pub fn kept(apps: &[String]) -> SettingValue {
    SettingValue::Text(apps.join("\n"))
}

pub struct McpServer;

impl Plugin for McpServer {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Lets Claude, Codex and other AI apps on this computer use RustCord for you (MCP): read chats, write messages, build servers, change settings and use the window. You decide what they may do without asking. Discord doesn't allow automating an account, so using this is at your own risk.",
            authors: &["RustCord"],
            vencord_equivalent: None,
            default_enabled: false,
            category: Category::Utility,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::select(
                MODE,
                "What AI apps may do",
                "With \"Ask me first\" they can look at your servers, and you are asked before they read a direct message, write something or change anything. \"Everything\" also means deleting, joining calls, and turning on your microphone, camera or screen share.",
                "ask",
                &[("look", "Only look"), ("ask", "Ask me first"), ("all", "Everything, without asking")],
            ),
            SettingDef::bool(
                SHOWS,
                "Show what they do",
                "A pointer with the AI app's name goes to what it opens or changes in the window, and its messages are typed out before they are sent. That takes a second or two each time.",
                true,
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_off_and_asks_until_you_say_otherwise() {
        let mut found = crate::plugins::builtin().into_iter().filter(|p| p.meta().id == ID);
        let plugin = found.next().expect("registered");
        assert!(!plugin.meta().default_enabled && found.next().is_none());
        let mut settings = PluginSettings::new(plugin.settings(), Default::default());
        assert_eq!((Mode::of(&settings), apps(&settings)), (Mode::Ask, Vec::new()));
        settings.set(MODE, SettingValue::Text("all".into()));
        settings.set(APPS, kept(&["Claude Code".into(), "Codex".into()]));
        assert_eq!((Mode::of(&settings), apps(&settings)), (Mode::All, vec!["Claude Code".to_owned(), "Codex".to_owned()]));
        // Something else in the file never means more than asking.
        settings.set(MODE, SettingValue::Text("whatever".into()));
        assert_eq!(Mode::of(&settings), Mode::Ask);
    }
}
