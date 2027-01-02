//! Port of Vencord's NoProfileThemes: other people's profiles without their
//! Nitro colours.

use crate::{Category, Plugin, PluginMeta};

pub const ID: &str = "NoProfileThemes";

pub struct NoProfileThemes;

impl Plugin for NoProfileThemes {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Draws everyone's profile but your own in your theme's colours instead of their Nitro ones.",
            authors: &["RustCord", "Qssaf"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::Appearance,
        }
    }
}
