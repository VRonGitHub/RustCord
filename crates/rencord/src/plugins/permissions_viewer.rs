//! Port of Vencord's PermissionsViewer: who may do what, from the menus of
//! servers, channels and members.

use crate::{Category, Plugin, PluginMeta};

pub const ID: &str = "PermissionsViewer";

pub struct PermissionsViewer;

impl Plugin for PermissionsViewer {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Adds \"Permissions\" to the menus of servers, channels and members: every permission each role, person or channel gives, and what a member's roles add up to.",
            authors: &["RustCord", "Qssaf"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::ServersAndChannels,
        }
    }
}
