//! Rencord's ViewProfilePicture in menus (Vencord's ViewIcons): avatars,
//! icons and banners at full size.

use crate::app::RustCord;
use crate::features::MediaView;
use discord::model::{Id, User};
use rencord::plugins::view_profile_picture::{full_size, ID};

/// What a menu offers to open: its label and the picture's link.
pub(super) type Picture = (&'static str, String);

impl RustCord {
    /// A CDN picture's link in the format and size the plugin is set to.
    /// None while the plugin is off.
    pub(super) fn full_picture(&self, url: &str) -> Option<String> {
        Some(full_size(url, &self.rencord.enabled(ID)?.settings))
    }

    pub(super) fn view_picture(&mut self, link: String) {
        self.viewer = Some(MediaView { image: link.clone(), video: None, link, size: None, file: None }.into());
    }

    /// Someone's avatars: their own, and the one they have in `guild`.
    pub(super) fn avatar_pictures(&self, user: &User, guild: Option<Id>) -> Vec<Picture> {
        let mut found = vec![("View Avatar", user.avatar_animated(4096))];
        if let Some(there) = self.look_in(guild, user.id).and_then(|l| l.avatar.as_deref()) {
            found.push(("View Server Avatar", user.guild_avatar_animated(guild, Some(there), 4096)));
        }
        self.at_full_size(found)
    }

    /// A server's icon and banner.
    pub(super) fn guild_pictures(&self, guild: &discord::model::Guild) -> Vec<Picture> {
        let link = |folder: &str, hash: Option<&str>| {
            let hash = hash.filter(|h| !h.is_empty())?;
            Some(format!("https://cdn.discordapp.com/{folder}/{}/{hash}.{}", guild.id, if hash.starts_with("a_") { "gif" } else { "png" }))
        };
        let found = [("View Icon", link("icons", guild.icon.as_deref())), ("View Banner", link("banners", guild.banner.as_deref()))];
        self.at_full_size(found.into_iter().filter_map(|(label, url)| Some((label, url?))).collect())
    }

    /// A group DM's own icon.
    pub(super) fn group_pictures(&self, channel: Id) -> Vec<Picture> {
        let icon = self.store.channels.get(&channel).and_then(|c| c.icon.as_deref()).filter(|h| !h.is_empty());
        self.at_full_size(icon.map(|h| ("View Icon", format!("https://cdn.discordapp.com/channel-icons/{channel}/{h}.png"))).into_iter().collect())
    }

    /// (Nothing while the plugin is off.)
    fn at_full_size(&self, found: Vec<Picture>) -> Vec<Picture> {
        found.into_iter().filter_map(|(label, url)| Some((label, self.full_picture(&url)?))).collect()
    }
}
