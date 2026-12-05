//! Port of CallTimeCounter: shows a live call duration timer in the voice
//! connection panel while in a call.

use crate::{Plugin, PluginMeta, SettingDef};

pub struct CallTimeCounter;

impl Plugin for CallTimeCounter {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "CallTimeCounter",
            name: "CallTimeCounter",
            description: "Displays how long you have been in a voice call next to Voice Connected.",
            authors: &["RustCord"],
            vencord_equivalent: Some("VoiceChatDoubleClick"),
            default_enabled: false,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_matches_spec() {
        let meta = CallTimeCounter.meta();
        assert_eq!(meta.id, "CallTimeCounter");
        assert!(!meta.default_enabled);
    }
}
