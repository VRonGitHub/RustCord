//! Native Rencord implementation of DontRoundMyTimestamps.

use crate::{Category, Plugin, PluginMeta};

pub const ID: &str = "DontRoundMyTimestamps";

pub struct DontRoundMyTimestamps;

impl Plugin for DontRoundMyTimestamps {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Always rounds relative timestamps down, so 7.6 years ago becomes 7 years ago instead of 8.",
            authors: &["RustCord", "Lexi"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::Appearance,
        }
    }
}
