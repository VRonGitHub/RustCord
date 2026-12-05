//! Port of Vencord's GameActivityToggle: a controller button beside Mute and
//! Deafen that turns "Activity Status" (sharing your current game) on or off.
//!
//! The button is UI state, so the client draws it and flips Discord's
//! `show_current_game` setting; the plugin carries the toggle and its label.

use crate::{Plugin, PluginMeta};

pub struct GameActivityToggle;

pub const ID: &str = "GameActivityToggle";

impl Plugin for GameActivityToggle {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "GameActivityToggle",
            description:
                "Adds a button next to the mic and deafen buttons to toggle game activity.",
            authors: &["RustCord"],
            vencord_equivalent: Some("GameActivityToggle"),
            default_enabled: false,
        }
    }
}

/// The button's tooltip for the current state.
pub fn tooltip(sharing: bool) -> &'static str {
    if sharing {
        "Disable Game Activity"
    } else {
        "Enable Game Activity"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_matches_spec() {
        let meta = GameActivityToggle.meta();
        assert_eq!(meta.id, ID);
        assert_eq!(meta.name, "GameActivityToggle");
        assert_eq!(meta.vencord_equivalent, Some("GameActivityToggle"));
        assert!(!meta.default_enabled);
    }

    #[test]
    fn tooltip_follows_state() {
        assert_eq!(tooltip(true), "Disable Game Activity");
        assert_eq!(tooltip(false), "Enable Game Activity");
    }
}
