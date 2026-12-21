//! ChatExporter (Qssaf's Vencord userplugin): "Export Chat" in a channel's or
//! DM's menu writes its history to HTML, JSON, CSV or text. The client does
//! the work (`chat_export`, with the `chat_export` crate); this carries the
//! switch and the dialog's defaults.

use crate::{Category, Plugin, PluginMeta, SettingDef};

pub const ID: &str = "ChatExporter";
pub const FORMAT: &str = "format";
pub const HYPER_SPEED: &str = "hyperSpeed";
pub const INCLUDE_BOTS: &str = "includeBots";

/// (setting value, label), in the dialog's order.
pub const FORMATS: &[(&str, &str)] = &[
    ("HtmlDark", "HTML (dark)"),
    ("HtmlLight", "HTML (light)"),
    ("Json", "JSON"),
    ("Csv", "CSV"),
    ("PlainText", "Plain text"),
];

pub struct ChatExporter;

impl Plugin for ChatExporter {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Adds \"Export Chat\" to channel, thread and DM menus: the whole history (or a date range, or the newest or oldest N messages) as HTML, JSON, CSV or plain text.",
            authors: &["Qssaf"],
            vencord_equivalent: Some("ChatExporter"),
            default_enabled: false,
            category: Category::Chat,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::select(FORMAT, "Default format", "The format the export dialog starts with.", "HtmlDark", FORMATS),
            SettingDef::bool(INCLUDE_BOTS, "Include bot messages", "The dialog's starting choice for messages from bots.", true),
            SettingDef::bool(
                HYPER_SPEED,
                "Hyper-Speed by default",
                "Up to 12 requests at once, at a rate that settles just under Discord's limit (~480 messages a second on one big channel, measured in Vesktop). Paging history this fast is what Discord's anti-spam looks for, so it can flag the account. Off: at most 2 requests a second.",
                false,
            ),
        ]
    }
}
