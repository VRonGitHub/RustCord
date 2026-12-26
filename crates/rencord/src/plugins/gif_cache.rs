//! GifCache (Qssaf's Vencord userplugin): GIFs, and if you like every picture
//! people send, kept in RustCord's disk cache so they download only once. The
//! client does the work (`net_images`, with the rules in the `gif_cache`
//! crate); this carries the switch and the settings.

use crate::{Category, Plugin, PluginMeta, SettingDef};

pub const ID: &str = "GifCache";
pub const GIFS: &str = "gifs";
pub const IMAGES: &str = "images";
pub const MAX_SIZE_MB: &str = "maxSizeMB";
/// RustCord's own disk cache size, used when the plugin is off.
pub const DEFAULT_MAX_SIZE_MB: f64 = 400.0;

pub struct GifCache;

impl Plugin for GifCache {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Keeps GIFs (Tenor, Giphy, Klipy, GIF attachments and GIF videos) in RustCord's disk cache, so they download once instead of after every restart. RustCord already keeps avatars, emoji and stickers there. Pictures from messages are stored unencrypted in RustCord's cache folder, where anything running as you can read them.",
            authors: &["Qssaf"],
            vencord_equivalent: Some("GifCache"),
            default_enabled: false,
            category: Category::Media,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::bool(GIFS, "GIFs", "GIFs from the GIF picker and links, GIF and WebP attachments, and GIF videos.", true),
            SettingDef::bool(IMAGES, "Pictures in messages", "Every other picture people send or link, DMs included. Off by default: these sit on disk unencrypted.", false),
            SettingDef::number(MAX_SIZE_MB, "Disk cache size (MB)", "How big the disk cache may get, avatars and emoji included; the oldest files go first. Applies from the next start.", DEFAULT_MAX_SIZE_MB, 100.0, 20_000.0),
        ]
    }
}
