//! Port of Vencord's AlwaysTrust: skips the external link confirmation
//! prompt when opening links.

use crate::{Plugin, PluginMeta, SettingDef};

pub struct AlwaysTrust;

impl Plugin for AlwaysTrust {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "AlwaysTrust",
            name: "AlwaysTrust",
            description: "Removes the annoying 'You are leaving RustCord' confirmation prompt when opening external links.",
            authors: &["RustCord"],
            vencord_equivalent: Some("AlwaysTrust"),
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
        let meta = AlwaysTrust.meta();
        assert_eq!(meta.id, "AlwaysTrust");
        assert!(!meta.default_enabled);
    }
}
