//! Port of Vencord's BetterUploadButton: left-click `+` opens the file picker
//! directly; right-click opens the attach menu.

use crate::{Category, Plugin, PluginMeta};

pub const ID: &str = "BetterUploadButton";

pub struct BetterUploadButton;

impl Plugin for BetterUploadButton {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "BetterUploadButton",
            description: "Left-click the + button to open the file picker directly; right-click for the menu.",
            authors: &["RustCord", "fres621"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::Chat,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_matches_spec() {
        let meta = BetterUploadButton.meta();
        assert_eq!(meta.id, ID);
        assert_eq!(meta.vencord_equivalent, Some(ID));
        assert!(!meta.default_enabled);
        assert_eq!(meta.category, Category::Chat);
    }
}
