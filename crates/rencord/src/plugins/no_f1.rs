//! Native Rencord implementation of NoF1.

use crate::{Category, Plugin, PluginMeta};

pub const ID: &str = "NoF1";

pub struct NoF1;

impl Plugin for NoF1 {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "F1 no longer opens the help page. The other help shortcut, and F1 recorded as a shortcut of your own, still work.",
            authors: &["RustCord", "saharoktyan"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::Utility,
        }
    }
}
