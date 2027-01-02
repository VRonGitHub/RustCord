//! Port of Vencord's FullSearchContext: a search result's menu is a message's whole
//! menu.

use crate::{Category, Plugin, PluginMeta};

pub const ID: &str = "FullSearchContext";

pub struct FullSearchContext;

impl Plugin for FullSearchContext {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Right-clicking a search result or a pinned message opens the same menu as in chat: react, reply, forward, your plugins' actions and the rest.",
            authors: &["RustCord", "Qssaf"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::Chat,
        }
    }
}
