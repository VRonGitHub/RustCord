//! Port of Vencord's VolumeBooster: raises the 200% per-user and stream volume
//! cap up to 5× (1000%).

use crate::{Category, Plugin, PluginMeta, SettingDef};

pub const ID: &str = "VolumeBooster";
pub const MULTIPLIER: &str = "multiplier";

pub struct VolumeBooster;

impl Plugin for VolumeBooster {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "VolumeBooster",
            description: "Allows you to set user and stream volume above 200%.",
            authors: &["RustCord", "Nuckyz", "sadan"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: Category::VoiceAndVideo,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![SettingDef::number(
            MULTIPLIER,
            "Volume multiplier",
            "Multiplies the 200% per-user and stream volume limit.",
            2.0,
            1.0,
            5.0,
        )]
    }
}

/// Slider ceiling in percent for a given multiplier setting (clamped to 1×–5×).
pub fn max_percent(multiplier: f64) -> f32 {
    200.0 * (multiplier as f32).clamp(1.0, 5.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PluginSettings;

    #[test]
    fn defaults_and_bounds_match_spec() {
        let meta = VolumeBooster.meta();
        assert_eq!(meta.id, ID);
        assert_eq!(meta.vencord_equivalent, Some(ID));
        assert!(!meta.default_enabled);
        let settings = PluginSettings::new(VolumeBooster.settings(), Default::default());
        assert_eq!(settings.number(MULTIPLIER), 2.0);
        assert_eq!(max_percent(0.5), 200.0);
        assert_eq!(max_percent(2.0), 400.0);
        assert_eq!(max_percent(5.0), 1000.0);
        assert_eq!(max_percent(9.0), 1000.0);
    }
}
