//! Port of Vencord's NoPendingCount: hides the counts on the Friends and
//! Message Requests entries.
//!
//! The badges are drawn by the client, so it asks the helpers below; the
//! plugin only carries the settings.

use crate::{Plugin, PluginMeta, PluginSettings, SettingDef};

pub struct NoPendingCount;

pub const ID: &str = "NoPendingCount";

impl Plugin for NoPendingCount {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "NoPendingCount",
            description:
                "Removes the ping count badges from the Friends and Message Requests buttons.",
            authors: &["RustCord"],
            vencord_equivalent: Some("NoPendingCount"),
            default_enabled: false,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::bool(
                "hideFriendRequestsCount",
                "Hide friend requests count",
                "Don't show how many friend requests are waiting.",
                true,
            ),
            SettingDef::bool(
                "hideMessageRequestsCount",
                "Hide message requests count",
                "Don't show how many message requests are waiting.",
                true,
            ),
        ]
    }
}

/// Whether the Friends badge should stay empty.
pub fn hides_friend_requests(settings: &PluginSettings) -> bool {
    settings.bool("hideFriendRequestsCount")
}

/// Whether the Message Requests badge should stay empty.
pub fn hides_message_requests(settings: &PluginSettings) -> bool {
    settings.bool("hideMessageRequestsCount")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SettingValue;

    #[test]
    fn metadata_matches_spec() {
        let meta = NoPendingCount.meta();
        assert_eq!(meta.id, ID);
        assert_eq!(meta.name, "NoPendingCount");
        assert_eq!(meta.vencord_equivalent, Some("NoPendingCount"));
        assert!(!meta.default_enabled);
    }

    #[test]
    fn both_badges_hidden_by_default() {
        let s = PluginSettings::new(NoPendingCount.settings(), Default::default());
        assert!(hides_friend_requests(&s));
        assert!(hides_message_requests(&s));
    }

    #[test]
    fn each_badge_can_be_kept() {
        let mut s = PluginSettings::new(NoPendingCount.settings(), Default::default());
        s.set("hideFriendRequestsCount", SettingValue::Bool(false));
        assert!(!hides_friend_requests(&s));
        assert!(hides_message_requests(&s));

        s.set("hideMessageRequestsCount", SettingValue::Bool(false));
        assert!(!hides_message_requests(&s));
    }
}
