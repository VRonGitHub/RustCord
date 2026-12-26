//! ViewProfilePicture, after the BetterDiscord plugin by Skamt and Vencord's
//! ViewIcons: buttons in a profile's banner, and entries in the menus of
//! people, servers and groups, that open the avatar, icon or banner at full
//! size. RustCord draws them.

use crate::{Category, Plugin, PluginMeta, PluginSettings, SettingDef};

pub const ID: &str = "ViewProfilePicture";

pub struct ViewProfilePicture;

impl Plugin for ViewProfilePicture {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "ViewProfilePicture",
            description: "Opens avatars, server icons and banners at full size, from buttons in profiles and from the menus of people, servers and groups.",
            authors: &["RustCord", "EpicSkydex"],
            vencord_equivalent: Some("ViewIcons"),
            default_enabled: false,
            category: Category::FriendsAndProfiles,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::select("format", "Format", "What pictures that don't move open as (moving ones are always GIFs).", "png", &[("png", "PNG"), ("webp", "WebP"), ("jpg", "JPG")]),
            SettingDef::select("imgSize", "Size", "How big they open, in pixels.", "4096", &[("128", "128"), ("256", "256"), ("512", "512"), ("1024", "1024"), ("2048", "2048"), ("4096", "4096")]),
        ]
    }
}

/// A picture's CDN link in the format and size the settings ask for.
pub fn full_size(url: &str, settings: &PluginSettings) -> String {
    let path = url.split('?').next().unwrap_or(url);
    let path = match path.rsplit_once('.') {
        // (Discord's default avatars exist as PNGs only.)
        Some((base, "png" | "webp" | "jpg")) if !base.contains("/embed/avatars/") => format!("{base}.{}", settings.text("format")),
        _ => path.to_string(),
    };
    format!("{path}?size={}", settings.text("imgSize"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SettingValue;

    #[test]
    fn links_take_the_chosen_format_and_size() {
        let with = |format: &str, size: &str| PluginSettings::new(ViewProfilePicture.settings(), [("format", format), ("imgSize", size)].map(|(k, v)| (k.to_string(), SettingValue::Text(v.into()))).into());
        let cdn = "https://cdn.discordapp.com";
        assert_eq!(full_size(&format!("{cdn}/icons/1/abc.png?size=96"), &with("webp", "1024")), format!("{cdn}/icons/1/abc.webp?size=1024"));
        assert_eq!(full_size(&format!("{cdn}/avatars/1/a_abc.gif?size=80"), &with("jpg", "512")), format!("{cdn}/avatars/1/a_abc.gif?size=512"), "a moving one stays a GIF");
        assert_eq!(full_size(&format!("{cdn}/embed/avatars/3.png"), &with("webp", "1024")), format!("{cdn}/embed/avatars/3.png?size=1024"));
        let defaults = PluginSettings::new(ViewProfilePicture.settings(), Default::default());
        assert_eq!(full_size(&format!("{cdn}/banners/1/x.png?size=600"), &defaults), format!("{cdn}/banners/1/x.png?size=4096"));
    }
}
