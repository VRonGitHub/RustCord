//! The icon each built-in plugin has in Settings → Rencord Plugins: one of Discord's that says
//! what the plugin is about. A plugin that isn't listed has its category's.

use crate::style::icon;
use rencord::{Category, Entry};

pub(super) fn of(e: &Entry) -> &'static str {
    own(e.meta.id).unwrap_or(category(e.meta.category))
}

pub(super) fn category(category: Category) -> &'static str {
    match category {
        Category::Chat => icon::CHAT,
        Category::Appearance => icon::EYE,
        Category::ServersAndChannels => icon::HASH,
        Category::FriendsAndProfiles => icon::FRIENDS,
        Category::VoiceAndVideo => icon::VOICE,
        Category::Media => icon::GIF,
        Category::PrivacyAndSafety => icon::SHIELD,
        Category::Utility => icon::BOLT,
    }
}

fn own(id: &str) -> Option<&'static str> {
    Some(match id {
        "AlwaysExpandRoles" => icon::BADGE,
        "AlwaysTrust" => icon::OPEN_EXTERNAL,
        "AnonymiseFileNames" => icon::FILE,
        "AutoClaimGifts" => icon::GIFT,
        "AutoDNDWhilePlaying" => icon::DENY,
        "BetterFolders" => icon::FOLDER,
        "BetterGifPicker" => icon::GIF,
        "BetterNsfwTag" => icon::TEXT_LOCK,
        "BetterRoleDot" => icon::BADGE,
        "BetterSessions" => icon::DESKTOP,
        "BlurNSFW" => icon::EYE_SLASH,
        "CallTimer" => icon::TIMER,
        "CharacterCounter" => icon::POLLS,
        "ClearURLs" => icon::LINK,
        "CompressToFit" => icon::IMAGE_PLUS,
        "CopyAttachmentLinks" => icon::LINK,
        "CopyEmojiMarkdown" => icon::EMOJI,
        "CopyFileContents" => icon::COPY,
        "CopyMessageQuote" => icon::QUOTE,
        "CopyMessageTimestamp" => icon::COPY,
        "CopyUserURLs" => icon::LINK,
        "CustomIdle" => icon::HOURGLASS,
        "CustomRPC" => icon::GAME_CONTROLLER,
        "DoNotTrack" => icon::SHIELD,
        "Dock" => icon::APPS,
        "DontRoundMyTimestamps" => icon::HOURGLASS,
        "FakeMessage" => icon::CHAT,
        "FakeNitro" => icon::NITRO,
        "FakeProfileThemes" => icon::USER_CIRCLE_FILLED,
        "FavoriteEmojiFirst" => icon::STAR,
        "ForceOwnerCrown" => icon::CROWN,
        "FriendsSince" => icon::CALENDAR,
        "GameActivityToggle" => icon::GAME_CONTROLLER,
        "GifPaste" => icon::GIF,
        "HideChatsOnStream" => icon::EYE_SLASH,
        "ImageFilename" => icon::FILE,
        "ImageLink" => icon::LINK,
        "ImageZoom" => icon::ZOOM_IN,
        "McpServer" => icon::ROBOT,
        "MemberCount" => icon::PEOPLE,
        "MessageClickActions" => icon::REPLY,
        "MessageFilter" => icon::FILTERS,
        "MessageLatency" => icon::TIMER,
        "MessageLogger" => icon::DELETE,
        "MessageSelect" => icon::LIST_VIEW,
        "MicSoundboard" => icon::MIC,
        "MusicRichPresence" => icon::MUSIC,
        "NewGuildSettings" => icon::SETTINGS,
        "NoBlockedMessages" => icon::CHAT_X,
        "NoMosaic" => icon::EMBED,
        "NoPendingCount" => icon::UNREAD,
        "NoReplyMention" => icon::BELL_SLASH,
        "NoServerEmojis" => icon::EMOJI,
        "NoTypingAnimation" => icon::MORE,
        "OnePingPerDM" => icon::BELL,
        "OpenInApp" => icon::WINDOW_LAUNCH,
        "PinDMs" => icon::PIN,
        "PlainFolderIcon" => icon::FOLDER,
        "PlatformIndicators" => icon::MOBILE,
        "PreviewMessage" => icon::EYE,
        "QuestHelper" => icon::QUESTS,
        "QuickMention" => icon::USER,
        "QuickReply" => icon::REPLY,
        "ReadAllNotificationsButton" => icon::CHECK,
        "RelationshipNotifier" => icon::FRIENDS,
        "RepeatCounter" => icon::CHAT,
        "ReplyTimestamp" => icon::HOURGLASS,
        "RevealAllSpoilers" => icon::EYE,
        "ReverseImageSearch" => icon::SEARCH,
        "RoleColorEverywhere" | "IrcColors" => icon::USER_CIRCLE_FILLED,
        "SendTimestamps" => icon::CALENDAR,
        "ServerDetails" => icon::CIRCLE_INFO,
        "ServerListIndicators" => icon::LIST_VIEW,
        "ShowAllMessageButtons" => icon::MORE,
        "ShowHiddenChannels" => icon::TEXT_LOCK,
        "ShowMeYourName" => icon::USER,
        "ShowTimeoutDuration" => icon::TIMER,
        "SilentMessageToggle" => icon::BELL_SLASH,
        "SilentTyping" => icon::EYE_SLASH,
        "SortFriendRequests" => icon::ARROWS_UP_DOWN,
        "SpotifyControls" => icon::PLAY,
        "StaffTag" => icon::CROWN,
        "StreamerModeOnStream" => icon::EYE_SLASH,
        "TextReplace" => icon::STRIKETHROUGH,
        "Translate" => icon::LANGUAGE,
        "TypingIndicator" => icon::MORE,
        "TypingTweaks" => icon::EDIT,
        "Unindent" => icon::CODE,
        "USRBG" => icon::IMAGE_PLUS,
        "UserHistory" => icon::USER_CIRCLE,
        "UserVoiceShow" => icon::VOICE,
        "VcNarrator" => icon::SPEAKER_LOW,
        "ViewProfilePicture" => icon::PROFILE,
        "ViewRaw" => icon::CODE,
        "VoiceChatDoubleClick" => icon::VOICE,
        "VoiceDownload" => icon::DOWNLOAD,
        "VoiceEffects" => icon::ORBS,
        "VoiceMessages" => icon::MIC,
        "VolumeBooster" => icon::SPEAK,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_plugin_has_an_icon_of_its_own_choice() {
        let without: Vec<_> = rencord::plugins::builtin().iter().map(|p| p.meta().id).filter(|id| own(id).is_none()).collect();
        assert!(without.is_empty(), "{without:?}");
    }
}
