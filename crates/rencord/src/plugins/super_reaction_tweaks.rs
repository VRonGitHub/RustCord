//! Port of Vencord's SuperReactionTweaks: controls burst reaction animation
//! limits and super-react picker default.

use crate::{Category, Plugin, PluginMeta, PluginSettings, SettingDef};

pub const ID: &str = "SuperReactionTweaks";
pub const PLAYING_LIMIT: &str = "superReactionPlayingLimit";
pub const UNLIMITED_PLAYING: &str = "unlimitedSuperReactionPlaying";
pub const SUPER_REACT_BY_DEFAULT: &str = "superReactByDefault";

pub struct SuperReactionTweaks;

impl Plugin for SuperReactionTweaks {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "SuperReactionTweaks",
            description: "Customize burst reaction animation limits and default super react mode.",
            authors: &["RustCord", "FieryFlames"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::Chat,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::number(
                PLAYING_LIMIT,
                "Burst reaction animation limit",
                "Max burst reactions animating at once (0 disables burst animations).",
                20.0,
                0.0,
                20.0,
            ),
            SettingDef::bool(
                UNLIMITED_PLAYING,
                "Unlimited burst animations",
                "Ignore the burst reaction animation limit.",
                false,
            ),
            SettingDef::bool(
                SUPER_REACT_BY_DEFAULT,
                "Super react by default",
                "Toggle super reaction mode on when opening the reaction picker.",
                false,
            ),
        ]
    }
}

/// Active burst animation cap: `None` when unlimited, `Some(0)` when disabled.
pub fn playing_limit(settings: &PluginSettings) -> Option<usize> {
    if settings.bool(UNLIMITED_PLAYING) {
        return None;
    }
    Some(settings.number(PLAYING_LIMIT).round().clamp(0.0, 20.0) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SettingValue;

    #[test]
    fn defaults_and_limit_match_spec() {
        let meta = SuperReactionTweaks.meta();
        assert_eq!(meta.id, ID);
        assert_eq!(meta.vencord_equivalent, Some(ID));
        assert!(!meta.default_enabled);

        let mut s = PluginSettings::new(SuperReactionTweaks.settings(), Default::default());
        assert_eq!(playing_limit(&s), Some(20));
        assert!(!s.bool(SUPER_REACT_BY_DEFAULT));

        s.set(PLAYING_LIMIT, SettingValue::Number(0.0));
        assert_eq!(playing_limit(&s), Some(0));

        s.set(UNLIMITED_PLAYING, SettingValue::Bool(true));
        assert_eq!(playing_limit(&s), None);
    }
}
