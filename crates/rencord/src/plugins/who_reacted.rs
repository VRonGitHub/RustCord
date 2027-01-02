//! Native Rencord port of Vencord's WhoReacted.

use crate::{Category, Plugin, PluginMeta, PluginSettings, SettingDef, SettingKind};

pub const ID: &str = "WhoReacted";

pub struct WhoReacted;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub clickable_avatars: bool,
    pub reaction_limit: usize,
    pub reactor_limit: u32,
    pub disable_read_only: bool,
}

pub fn config(settings: &PluginSettings) -> Config {
    Config {
        clickable_avatars: settings.bool("clickableAvatars"),
        reaction_limit: settings.number("reactionLimit").round().clamp(1.0, 10.0) as usize,
        reactor_limit: settings.number("reactorLimit").round().max(0.0) as u32,
        disable_read_only: settings.bool("disableReadOnlyChannels"),
    }
}

impl Plugin for WhoReacted {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Renders the avatars of users who reacted to a message.",
            authors: &["RustCord", "SaadBelal", "Ven", "KannaDev", "newwares", "paige", "BioTomateDE"],
            vencord_equivalent: Some("WhoReacted"),
            default_enabled: false,
            category: Category::Chat,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef {
                key: "clickableAvatars",
                label: "Clickable avatars",
                description: "While enabled, clicking a reacting user's avatar opens their profile instead of toggling the reaction.",
                kind: SettingKind::Bool { default: true },
            },
            SettingDef {
                key: "reactionLimit",
                label: "Reaction limit",
                description: "Only show for messages with at most this many reactions.",
                kind: SettingKind::Number { default: 8.0, min: 1.0, max: 10.0 },
            },
            SettingDef {
                key: "reactorLimit",
                label: "Reactor limit",
                description: "Only show for reactions with at most this many users who reacted (0 to always show).",
                kind: SettingKind::Number { default: 0.0, min: 0.0, max: 100.0 },
            },
            SettingDef {
                key: "disableReadOnlyChannels",
                label: "Disable in read-only channels",
                description: "Disable showing for messages in channels you cannot send messages in, such as announcement channels.",
                kind: SettingKind::Bool { default: false },
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SettingValue;
    use std::collections::BTreeMap;

    #[test]
    fn defaults_and_overrides() {
        let plugin = WhoReacted;
        let defaults = PluginSettings::new(plugin.settings(), BTreeMap::new());
        assert_eq!(
            config(&defaults),
            Config { clickable_avatars: true, reaction_limit: 8, reactor_limit: 0, disable_read_only: false }
        );

        let mut custom = BTreeMap::new();
        custom.insert("clickableAvatars".into(), SettingValue::Bool(false));
        custom.insert("reactionLimit".into(), SettingValue::Number(5.0));
        custom.insert("reactorLimit".into(), SettingValue::Number(12.0));
        custom.insert("disableReadOnlyChannels".into(), SettingValue::Bool(true));
        let settings = PluginSettings::new(plugin.settings(), custom);
        assert_eq!(
            config(&settings),
            Config { clickable_avatars: false, reaction_limit: 5, reactor_limit: 12, disable_read_only: true }
        );
    }
}
