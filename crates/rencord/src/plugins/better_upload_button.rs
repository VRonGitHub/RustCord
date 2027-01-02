//! Port of Vencord's BetterUploadButton: a click on the message box's + opens the
//! file picker, a right-click its menu.

use crate::{Category, Plugin, PluginMeta};

pub const ID: &str = "BetterUploadButton";

pub struct BetterUploadButton;

impl Plugin for BetterUploadButton {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Click the + button to choose a file straight away; right-click it for the menu.",
            authors: &["RustCord", "Qssaf"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::Chat,
        }
    }
}
