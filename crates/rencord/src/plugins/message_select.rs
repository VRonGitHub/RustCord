//! MessageSelect: hold Ctrl + Shift to get a circle beside every message,
//! click messages to check them off, then Ctrl + C copies them all and a
//! right click on one of them offers to delete them all.
//!
//! Picking is UI state, so the client does the work (it looks this plugin up
//! by [`ID`]); the plugin carries the toggle, the settings and the format.

use crate::{Category, Plugin, PluginMeta, PluginSettings, SettingDef};

pub struct MessageSelect;

pub const ID: &str = "MessageSelect";

/// The setting for how many seconds pass between two deletions.
pub const PAUSE: &str = "pause";

/// The shortest pause: no more deletions in a minute than a person makes, and
/// fewer than RustCord's spam warnings count as too many.
pub const SHORTEST: u64 = 8;

impl Plugin for MessageSelect {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "MessageSelect",
            description: "Hold Ctrl + Shift and click messages to check them off, then press Ctrl + C to copy them all, or right-click one of them to delete them all. Esc clears the selection.",
            authors: &["RustCord"],
            vencord_equivalent: None,
            default_enabled: false,
            category: Category::Utility,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::bool("authors", "Include author names", "Copy each message as \"Name: text\" instead of just its text.", false),
            SettingDef::number(PAUSE, "Seconds between deletions", "How long RustCord waits after each message it deletes. Discord takes many quick deletions for a bot's work.", SHORTEST as f64, SHORTEST as f64, 60.0),
        ]
    }
}

/// The clipboard text for the picked messages: (author, text) pairs, oldest first.
pub fn format<'a>(settings: &PluginSettings, messages: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let authors = settings.bool("authors");
    messages
        .map(|(author, text)| if authors { format!("{author}: {text}") } else { text.to_string() })
        .collect::<Vec<_>>()
        .join("\n")
}
