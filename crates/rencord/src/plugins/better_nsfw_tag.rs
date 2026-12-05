//! Port of BetterNsfwTag: shows an NSFW badge next to age-restricted
//! channels in the server channel list.

use crate::{Plugin, PluginMeta, SettingDef};

pub struct BetterNsfwTag;

impl Plugin for BetterNsfwTag {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "BetterNsfwTag",
            name: "BetterNsfwTag",
            description: "Adds a clear NSFW badge next to age-restricted channels in the channel list.",
            authors: &["RustCord"],
            vencord_equivalent: None,
            default_enabled: false,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_matches_spec() {
        let meta = BetterNsfwTag.meta();
        assert_eq!(meta.id, "BetterNsfwTag");
        assert!(!meta.default_enabled);
    }
}
