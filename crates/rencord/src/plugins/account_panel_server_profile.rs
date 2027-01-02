//! Port of Vencord's AccountPanelServerProfile: your profile in the open server,
//! from your account panel.

use crate::{Category, Plugin, PluginMeta, SettingDef};

pub const ID: &str = "AccountPanelServerProfile";
pub const SERVER_FIRST: &str = "prioritizeServerProfile";

pub struct AccountPanelServerProfile;

impl Plugin for AccountPanelServerProfile {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Right-click your account panel at the bottom left to see your profile in the open server.",
            authors: &["RustCord", "Qssaf"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::FriendsAndProfiles,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::bool(SERVER_FIRST, "Server profile first", "A click opens your profile in the server, a right-click your account.", false)]
    }
}
