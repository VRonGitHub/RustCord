//! Native Rencord implementation of AlwaysAnimate.
//!
//! The client asks [`role_gradients`] and whether the plugin is on once a
//! frame; what may play at all (the window's focus, Reduced Motion, game
//! hibernation) stays the client's decision.

use crate::{Category, Plugin, PluginMeta, PluginSettings, SettingDef};

pub const ID: &str = "AlwaysAnimate";

const ROLE_GRADIENTS: &str = "roleGradients";

pub struct AlwaysAnimate;

impl Plugin for AlwaysAnimate {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Animated avatars, avatar decorations, server icons, server banners and role gradients play all the time, not only while you point at them.",
            authors: &["RustCord", "saharoktyan"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::Appearance,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::bool(
            ROLE_GRADIENTS,
            "Role gradients",
            "Keep gradient role colours moving too. This redraws the whole window about 30 times a second while one is in view.",
            true,
        )]
    }
}

/// Whether gradient role colours move all the time too.
pub fn role_gradients(settings: &PluginSettings) -> bool {
    settings.bool(ROLE_GRADIENTS)
}
