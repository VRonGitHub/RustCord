//! Port of Vencord's NoBlockedMessages: hides incoming messages from blocked
//! users (and, optionally, users you've ignored).
//!
//! Hiding is UI state (the client draws the chat), so the client asks
//! [`hides`] for each message; when `ignoreMessages` is on it asks [`ignores`]
//! before storing one.

use crate::{Plugin, PluginMeta, PluginSettings, SettingDef};

pub struct NoBlockedMessages;

pub const ID: &str = "NoBlockedMessages";

impl Plugin for NoBlockedMessages {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "NoBlockedMessages",
            description: "Hides all blocked/ignored messages from chat completely.",
            authors: &["RustCord"],
            vencord_equivalent: Some("NoBlockedMessages"),
            default_enabled: false,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::bool(
                "ignoreMessages",
                "Ignore messages",
                "Completely ignore incoming messages from blocked users.",
                false,
            ),
            SettingDef::bool(
                "applyToIgnoredUsers",
                "Apply to ignored users",
                "Also hide messages from users you've ignored (not only blocked users).",
                true,
            ),
        ]
    }
}

/// Whether a message from this author should be hidden from the chat.
/// `blocked` and `ignored` are the client's relationship flags for the author.
/// (Vencord hides blocked messages even when they aren't dropped.)
pub fn hides(settings: &PluginSettings, blocked: bool, ignored: bool) -> bool {
    blocked || (settings.bool("applyToIgnoredUsers") && ignored)
}

/// Whether incoming messages from this author should be dropped before they
/// reach the store, so they don't count as unread or mention you. Vencord's
/// `ignoreMessages` setting.
pub fn ignores(settings: &PluginSettings, blocked: bool, ignored: bool) -> bool {
    settings.bool("ignoreMessages") && hides(settings, blocked, ignored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SettingValue;

    fn settings(ignore: bool, ignored_users: bool) -> PluginSettings {
        let mut s = PluginSettings::new(NoBlockedMessages.settings(), Default::default());
        s.set("ignoreMessages", SettingValue::Bool(ignore));
        s.set("applyToIgnoredUsers", SettingValue::Bool(ignored_users));
        s
    }

    #[test]
    fn metadata_matches_spec() {
        let meta = NoBlockedMessages.meta();
        assert_eq!(meta.id, ID);
        assert_eq!(meta.name, "NoBlockedMessages");
        assert_eq!(meta.vencord_equivalent, Some("NoBlockedMessages"));
        assert!(!meta.default_enabled);
    }

    #[test]
    fn default_hides_but_does_not_drop() {
        let s = PluginSettings::new(NoBlockedMessages.settings(), Default::default());
        assert!(hides(&s, true, false));
        assert!(!ignores(&s, true, false));
    }

    #[test]
    fn hides_blocked_users() {
        let s = settings(false, true);
        assert!(hides(&s, true, false));
        assert!(hides(&s, true, true));
        assert!(!hides(&s, false, false));
    }

    #[test]
    fn ignored_users_are_optional() {
        let with = settings(false, true);
        assert!(hides(&with, false, true));

        let without = settings(false, false);
        assert!(!hides(&without, false, true));
        // Blocking still wins even when ignored users are left alone.
        assert!(hides(&without, true, false));
    }

    #[test]
    fn dropping_needs_ignore_messages() {
        let on = settings(true, true);
        assert!(ignores(&on, true, false));
        assert!(ignores(&on, false, true));

        let off = settings(false, true);
        assert!(!ignores(&off, true, true));
    }
}
