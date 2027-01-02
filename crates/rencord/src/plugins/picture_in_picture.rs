//! Port of Vencord's PictureInPicture: a chat video in a small window that stays on
//! top.

use crate::{Category, Plugin, PluginMeta, SettingDef};

pub const ID: &str = "PictureInPicture";
pub const LOOP: &str = "loop";

pub struct PictureInPicture;

impl Plugin for PictureInPicture {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Adds a Picture in Picture button to videos, beside Download: the video plays on in a small window that stays on top while you read other channels.",
            authors: &["RustCord", "Qssaf"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::Media,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::bool(LOOP, "Loop", "Start the video over when it ends.", true)]
    }
}
