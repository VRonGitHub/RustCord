//! Vencord plugins that change what RustCord draws. Like MessageSelect,
//! the client does the work (it looks each up by its `*_ID`); the plugin
//! carries the switch, the settings and the small rules below.

use crate::{Category, Plugin, PluginMeta, SettingDef};

pub const READ_ALL_ID: &str = "ReadAllNotificationsButton";
pub const SHOW_ME_YOUR_NAME_ID: &str = "ShowMeYourName";
pub const TYPING_INDICATOR_ID: &str = "TypingIndicator";
pub const TYPING_TWEAKS_ID: &str = "TypingTweaks";
pub const CALL_TIMER_ID: &str = "CallTimer";
pub const DOCK_ID: &str = "Dock";
pub const ACCOUNT_PANEL_ID: &str = "AccountPanelServerProfile";
pub const FULL_SEARCH_CONTEXT_ID: &str = "FullSearchContext";
pub const PERMISSIONS_VIEWER_ID: &str = "PermissionsViewer";
pub const PICTURE_IN_PICTURE_ID: &str = "PictureInPicture";
pub const PETPET_ID: &str = "petpet";
pub const FIX_SPOTIFY_ID: &str = "FixSpotifyEmbeds";
pub const NO_PROFILE_THEMES_ID: &str = "NoProfileThemes";

fn meta(id: &'static str, category: Category, description: &'static str) -> PluginMeta {
    PluginMeta { id, name: id, description, authors: &["RustCord", "MidnightKingg"], vencord_equivalent: Some(id), default_enabled: false, category }
}

/// Vencord's ReadAllNotificationsButton: "Read All" under Home in the server
/// list, marking every server read at once.
pub struct ReadAllNotificationsButton;

impl Plugin for ReadAllNotificationsButton {
    fn meta(&self) -> PluginMeta {
        meta(READ_ALL_ID, Category::ServersAndChannels, "Adds a \"Read All\" button under Home in the server list: it marks every server as read at once.")
    }
}

/// Vencord's ShowMeYourName: a member's username beside their nickname in chat.
pub struct ShowMeYourName;

impl Plugin for ShowMeYourName {
    fn meta(&self) -> PluginMeta {
        meta(SHOW_ME_YOUR_NAME_ID, Category::Appearance, "Shows people's usernames in chat beside (or instead of) their nicknames.")
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::select(
                "mode",
                "Show",
                "Which names a message's author shows.",
                "user-nick",
                &[("user-nick", "Username (Nickname)"), ("nick-user", "Nickname (Username)"), ("user", "Username only")],
            ),
            SettingDef::select(
                "friendNicknames",
                "Friend nicknames",
                "Where to show friend nicknames.",
                "dms",
                &[("off", "Off"), ("dms", "DMs only"), ("always", "Everywhere")],
            ),
        ]
    }
}

/// The name a message shows and the one in brackets after it, for `mode`
/// ("user-nick", "nick-user" or "user"). The same name twice shows once.
pub fn shown_names(mode: &str, nick: &str, username: &str) -> (String, Option<String>) {
    if username.is_empty() || nick.eq_ignore_ascii_case(username) {
        return (nick.to_string(), None);
    }
    match mode {
        "nick-user" => (nick.to_string(), Some(username.to_string())),
        "user" => (username.to_string(), None),
        _ => (username.to_string(), Some(nick.to_string())),
    }
}

/// Vencord's TypingIndicator: dots beside a channel in the list while
/// someone types in it.
pub struct TypingIndicator;

impl Plugin for TypingIndicator {
    fn meta(&self) -> PluginMeta {
        meta(TYPING_INDICATOR_ID, Category::Appearance, "Shows typing dots beside a channel in the channel list while someone is typing in it.")
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::bool("includeMutedChannels", "Muted channels too", "Show the dots on channels you've muted.", false),
            SettingDef::bool("includeCurrentChannel", "The open channel too", "Show the dots on the channel you're looking at.", true),
            SettingDef::bool("includeBlockedUsers", "Blocked people too", "Show it when people you've blocked type.", false),
            SettingDef::bool("includeIgnoredUsers", "Ignored people too", "Show it when people you ignore type.", false),
            SettingDef::select("indicatorMode", "Show", "How a channel shows that someone is typing in it.", "dots", &[("dots", "Dots"), ("avatars", "Avatars"), ("both", "Avatars and dots")]),
        ]
    }
}

/// Vencord's AccountPanelServerProfile: your profile in the open server,
/// from your account panel.
pub struct AccountPanelServerProfile;

impl Plugin for AccountPanelServerProfile {
    fn meta(&self) -> PluginMeta {
        meta(ACCOUNT_PANEL_ID, Category::FriendsAndProfiles, "Right-click your account panel at the bottom left to see your profile in the open server.")
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::bool("prioritizeServerProfile", "Server profile first", "A click opens your profile in the server, a right-click your account.", false)]
    }
}

/// Vencord's PictureInPicture: a chat video in a small window that stays on
/// top.
pub struct PictureInPicture;

impl Plugin for PictureInPicture {
    fn meta(&self) -> PluginMeta {
        meta(PICTURE_IN_PICTURE_ID, Category::Media, "Adds a Picture in Picture button to videos, beside Download: the video plays on in a small window that stays on top while you read other channels.")
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::bool("loop", "Loop", "Start the video over when it ends.", true)]
    }
}

/// Vencord's petpet: `/petpet` makes a GIF of a hand patting a picture.
pub struct Petpet;

impl Plugin for Petpet {
    fn meta(&self) -> PluginMeta {
        meta(PETPET_ID, Category::Chat, "Adds /petpet: a GIF of a hand patting someone's avatar or any picture. It waits in the message box for you to send.")
    }
}

/// Vencord's FixSpotifyEmbeds: Spotify's previews play at full volume.
pub struct FixSpotifyEmbeds;

impl Plugin for FixSpotifyEmbeds {
    fn meta(&self) -> PluginMeta {
        meta(FIX_SPOTIFY_ID, Category::Media, "Spotify's players in chat are very loud and have no volume control: this sets their volume.")
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::number("volume", "Volume", "How loud Spotify's players are, in percent.", 10.0, 0.0, 100.0)]
    }
}

/// Vencord's NoProfileThemes.
pub struct NoProfileThemes;

impl Plugin for NoProfileThemes {
    fn meta(&self) -> PluginMeta {
        meta(NO_PROFILE_THEMES_ID, Category::Appearance, "Draws everyone's profile but your own in your theme's colours instead of their Nitro ones.")
    }
}

/// Vencord's PermissionsViewer: who may do what, from the menus of servers,
/// channels and members.
pub struct PermissionsViewer;

impl Plugin for PermissionsViewer {
    fn meta(&self) -> PluginMeta {
        meta(PERMISSIONS_VIEWER_ID, Category::ServersAndChannels, "Adds \"Permissions\" to the menus of servers, channels and members: every permission each role, person or channel gives, and what a member's roles add up to.")
    }
}

/// Vencord's FullSearchContext: a search result's menu is a message's whole
/// menu.
pub struct FullSearchContext;

impl Plugin for FullSearchContext {
    fn meta(&self) -> PluginMeta {
        meta(FULL_SEARCH_CONTEXT_ID, Category::Chat, "Right-clicking a search result or a pinned message opens the same menu as in chat: react, reply, forward, your plugins' actions and the rest.")
    }
}

/// Vencord's TypingTweaks: avatars and role colours in the "… is typing…"
/// line above the message box, and a longer line when several people type.
pub struct TypingTweaks;

impl Plugin for TypingTweaks {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            authors: &["RustCord", "MattiaPARRINELLO"],
            ..meta(TYPING_TWEAKS_ID, Category::Appearance, "Show avatars and role colours in the typing indicator.")
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::bool("showAvatars", "Show avatars", "Show avatars in the typing indicator.", true),
            SettingDef::bool("showRoleColors", "Show role colours", "Show role colours in the typing indicator.", true),
            SettingDef::bool("alternativeFormatting", "Alternative formatting", "Show who is typing when several people are typing.", true),
        ]
    }
}

/// Vencord's CallTimer: "Connected for 1:02:03" under the channel in the
/// Voice Connected panel.
pub struct CallTimer;

impl Plugin for CallTimer {
    fn meta(&self) -> PluginMeta {
        meta(CALL_TIMER_ID, Category::VoiceAndVideo, "Shows how long you've been in the call, under the channel in the Voice Connected panel.")
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::select("format", "Format", "How the time reads.", "stopwatch", &[("stopwatch", "Stopwatch (1:02:03)"), ("human", "Words (1h 2m 3s)")])]
    }
}

/// The macOS UI theme's Dock on its own: the server list magnifies under
/// the pointer whatever the UI theme. RustCord's own, no Vencord plugin.
pub struct Dock;

impl Plugin for Dock {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: DOCK_ID,
            name: DOCK_ID,
            description: "Magnifies the server list under the pointer like macOS's Dock, in any UI theme. The macOS UI theme has it on already.",
            authors: &["RustCord"],
            vencord_equivalent: None,
            default_enabled: false,
            category: Category::Appearance,
        }
    }
}

/// A call's length for CallTimer, as a stopwatch or in words.
pub fn call_time(secs: u64, words: bool) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    match (words, h) {
        (true, 0) if m == 0 => format!("{s}s"),
        (true, 0) => format!("{m}m {s}s"),
        (true, _) => format!("{h}h {m}m {s}s"),
        (false, 0) => format!("{m}:{s:02}"),
        (false, _) => format!("{h}:{m:02}:{s:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_me_your_name_picks_the_names_like_vencord() {
        assert_eq!(shown_names("user-nick", "Boss", "deadlyskull"), ("deadlyskull".into(), Some("Boss".into())));
        assert_eq!(shown_names("nick-user", "Boss", "deadlyskull"), ("Boss".into(), Some("deadlyskull".into())));
        assert_eq!(shown_names("user", "Boss", "deadlyskull"), ("deadlyskull".into(), None));
        assert_eq!(shown_names("user-nick", "Deadlyskull", "deadlyskull"), ("Deadlyskull".into(), None), "the same name shows once");
    }

    #[test]
    fn the_call_timer_reads_as_a_stopwatch_or_in_words() {
        assert_eq!(call_time(65, false), "1:05");
        assert_eq!(call_time(3723, false), "1:02:03");
        assert_eq!(call_time(42, true), "42s");
        assert_eq!(call_time(3723, true), "1h 2m 3s");
    }
}
