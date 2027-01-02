//! HideChatsOnStream: while you share your screen, chats are covered until you
//! click Show. The cover is the client's (apps/rustcord/src/ui/chat_cover.rs).

use crate::{Category, Plugin, PluginMeta, SettingDef};

pub const ID: &str = "HideChatsOnStream";
/// The setting: which chats.
pub const CHATS: &str = "chats";
/// The setting: while Streamer Mode is on, too.
pub const STREAMER_MODE: &str = "streamerMode";

pub struct HideChatsOnStream;

impl Plugin for HideChatsOnStream {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Covers your chats while you share your screen, so that nobody reads along. A Show button uncovers the one you're in until you open another.",
            authors: &["RustCord"],
            vencord_equivalent: None,
            default_enabled: false,
            category: Category::PrivacyAndSafety,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::select(
                CHATS,
                "Which chats",
                "Notifications from a covered chat don't say what was written.",
                "all",
                &[("all", "Every chat"), ("dms", "Direct messages only")],
            ),
            SettingDef::bool(
                STREAMER_MODE,
                "Also in Streamer Mode",
                "For streams with another program, such as OBS: Streamer Mode can turn itself on for those.",
                true,
            ),
        ]
    }
}
