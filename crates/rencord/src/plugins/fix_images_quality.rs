//! Port of Vencord's FixImagesQuality: loads full-resolution images in chat
//! instead of downscaled proxy copies.

use crate::{Category, Plugin, PluginMeta, SettingDef};

pub const ID: &str = "FixImagesQuality";
pub const ORIGINAL_IMAGES_IN_CHAT: &str = "originalImagesInChat";

pub struct FixImagesQuality;

impl Plugin for FixImagesQuality {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "FixImagesQuality",
            description: "Improves image resolution in chat and embeds.",
            authors: &["RustCord", "Nuckyz"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::Media,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::bool(
            ORIGINAL_IMAGES_IN_CHAT,
            "Original images in chat",
            "Load full-resolution images in chat instead of downscaled proxy copies.",
            false,
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PluginSettings;

    #[test]
    fn defaults_match_spec() {
        let meta = FixImagesQuality.meta();
        assert_eq!(meta.id, ID);
        assert_eq!(meta.vencord_equivalent, Some(ID));
        assert!(!meta.default_enabled);
        let settings = PluginSettings::new(FixImagesQuality.settings(), Default::default());
        assert!(!settings.bool(ORIGINAL_IMAGES_IN_CHAT));
    }
}
