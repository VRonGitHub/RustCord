//! Port of Vencord's ReadAllNotificationsButton: adds a "Read All" button
//! below the Home icon in the server rail to mark unread servers (and
//! optionally DMs) as read.

use crate::{Plugin, PluginMeta, SettingDef};

pub struct ReadAllNotifications;

impl Plugin for ReadAllNotifications {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "ReadAllNotifications",
            name: "ReadAllNotifications",
            description: "Adds a Read All button below the Home icon to mark all servers as read.",
            authors: &["RustCord"],
            vencord_equivalent: Some("ReadAllNotificationsButton"),
            default_enabled: false,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::bool(
            "includeDms",
            "Include DMs",
            "Also mark direct messages and group DMs as read.",
            false,
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PluginSettings;

    #[test]
    fn defaults_to_servers_only() {
        let meta = ReadAllNotifications.meta();
        assert_eq!(meta.id, "ReadAllNotifications");
        assert!(!meta.default_enabled);
        let settings = PluginSettings::new(ReadAllNotifications.settings(), Default::default());
        assert!(!settings.bool("includeDms"));
    }
}
