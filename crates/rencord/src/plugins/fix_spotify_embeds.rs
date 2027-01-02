//! Port of Vencord's FixSpotifyEmbeds: Spotify's players in chat, which always play
//! at full volume, at one you choose.

use crate::{Category, Plugin, PluginMeta, SettingDef};

pub const ID: &str = "FixSpotifyEmbeds";
pub const VOLUME: &str = "volume";

pub struct FixSpotifyEmbeds;

impl Plugin for FixSpotifyEmbeds {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Spotify's players in chat are very loud and have no volume control: this sets their volume.",
            authors: &["RustCord", "Qssaf"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::Media,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::number(VOLUME, "Volume", "How loud Spotify's players are, in percent.", 10.0, 0.0, 100.0)]
    }
}
