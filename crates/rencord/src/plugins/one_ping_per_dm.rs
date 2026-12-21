//! Port of Vencord's OnePingPerDM: suppresses repeat notification sounds from
//! the same DM until you open or reply to it.

use crate::{Category, Plugin, PluginMeta};

pub const ID: &str = "OnePingPerDM";

pub struct OnePingPerDM;

impl Plugin for OnePingPerDM {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "OnePingPerDM",
            description: "Suppresses repeat DM notification sounds until you open or reply to the DM.",
            authors: &["RustCord", "ProffDea"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::FriendsAndProfiles,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_matches_spec() {
        let meta = OnePingPerDM.meta();
        assert_eq!(meta.id, ID);
        assert_eq!(meta.vencord_equivalent, Some(ID));
        assert!(!meta.default_enabled);
        assert_eq!(meta.category, Category::FriendsAndProfiles);
    }
}
