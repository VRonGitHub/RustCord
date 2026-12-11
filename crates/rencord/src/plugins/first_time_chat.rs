//! Port of Vencord's FirstTimeChat: marks a user's first message in a channel
//! so it is easy to spot when someone posts there for the first time.

use crate::{Cx, Plugin, PluginMeta};
use discord::model::Id;
use std::collections::{HashMap, HashSet};

pub struct FirstTimeChat {
    seen_by_channel: HashMap<Id, HashSet<Id>>,
}

impl Default for FirstTimeChat {
    fn default() -> Self {
        Self::new()
    }
}

impl FirstTimeChat {
    pub fn new() -> Self {
        Self {
            seen_by_channel: HashMap::new(),
        }
    }

    pub fn is_first_message(&mut self, channel: Id, author: Id) -> bool {
        let seen = self.seen_by_channel.entry(channel).or_default();
        seen.insert(author)
    }

    pub fn reset(&mut self) {
        self.seen_by_channel.clear();
    }
}

impl Plugin for FirstTimeChat {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "FirstTimeChat",
            name: "FirstTimeChat",
            description: "Marks a user's first seen message in a channel.",
            authors: &["RustCord", "oniczzz"],
            vencord_equivalent: Some("FirstTimeChat"),
            default_enabled: false,
        }
    }

    fn message_create(&mut self, _cx: &Cx, channel: Id, author: Id) {
        let _ = self.is_first_message(channel, author);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PluginSettings, Rencord};

    fn empty_settings() -> PluginSettings {
        PluginSettings::new(Vec::new(), Default::default())
    }

    #[test]
    fn metadata_matches_spec() {
        let plugin = FirstTimeChat::new();
        let meta = plugin.meta();
        assert_eq!(meta.id, "FirstTimeChat");
        assert_eq!(meta.vencord_equivalent, Some("FirstTimeChat"));
        assert!(!meta.default_enabled);
        assert!(meta.authors.contains(&"RustCord"));
        assert!(meta.authors.contains(&"oniczzz"));
    }

    #[test]
    fn first_message_is_detected_per_channel() {
        let mut plugin = FirstTimeChat::new();
        assert!(plugin.is_first_message(Id(100), Id(1)));
        assert!(!plugin.is_first_message(Id(100), Id(1)));
        assert!(plugin.is_first_message(Id(200), Id(1)));
    }

    #[test]
    fn reset_clears_seen_history() {
        let mut plugin = FirstTimeChat::new();
        let settings = empty_settings();
        let cx = Cx {
            me: None,
            settings: &settings,
        };
        plugin.message_create(&cx, Id(100), Id(1));
        assert!(!plugin.is_first_message(Id(100), Id(1)));

        plugin.reset();
        assert!(plugin.is_first_message(Id(100), Id(1)));
    }

    #[test]
    fn registered_in_rencord_disabled_by_default() {
        let r = Rencord::load(None);
        let entry = r
            .entries()
            .iter()
            .find(|e| e.meta.id == "FirstTimeChat")
            .expect("FirstTimeChat registered");
        assert!(!entry.enabled);
    }
}
