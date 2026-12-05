//! Port of GameActivityToggle: adds a quick game activity toggle button in
//! the user panel next to Mute, Deafen, and Settings.

use crate::{Plugin, PluginMeta, SettingDef};

pub struct GameActivityToggle;

impl Plugin for GameActivityToggle {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "GameActivityToggle",
            name: "GameActivityToggle",
            description: "Adds a button in the user panel to quickly toggle sharing your game activity.",
            authors: &["RustCord"],
            vencord_equivalent: Some("GameActivityToggle"),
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
        let meta = GameActivityToggle.meta();
        assert_eq!(meta.id, "GameActivityToggle");
        assert!(!meta.default_enabled);
    }
}
