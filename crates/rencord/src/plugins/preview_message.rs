//! Port of Vencord's PreviewMessage: preview button in the message bar renders
//! your draft before sending.

use crate::{Category, Plugin, PluginMeta};

pub const ID: &str = "PreviewMessage";

pub struct PreviewMessage;

impl Plugin for PreviewMessage {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "PreviewMessage",
            description: "Adds a preview button in the message bar to render your draft before sending.",
            authors: &["RustCord", "Aria"],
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
        let meta = PreviewMessage.meta();
        assert_eq!(meta.id, ID);
        assert_eq!(meta.vencord_equivalent, Some(ID));
        assert!(!meta.default_enabled);
        assert_eq!(meta.category, Category::Chat);
    }
}
