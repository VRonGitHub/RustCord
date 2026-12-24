//! Editable keyboard shortcuts: the combinations recorded in Settings →
//! Keybinds for RustCord's own shortcuts, replacing the built-in ones.

use eframe::egui::{self, Key, Modifiers};
use std::collections::BTreeMap;

/// A recorded key combination: the key and the modifiers held with it.
/// "mod" is Ctrl off macOS and ⌘ on it, as in Discord's keybinds.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Binding {
    /// The key's egui name ([`egui::Key::name`]).
    pub key: String,
    /// Ctrl off macOS, ⌘ on it.
    #[serde(rename = "mod")]
    pub modifier: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Binding {
    /// The combination pressed now, when it can be an app-wide shortcut: a
    /// Ctrl/⌘ or Alt key, or an F key. A bare letter (or a letter with only
    /// Shift) would take typing away from RustCord's own text boxes.
    pub fn from_key(key: Key, m: Modifiers) -> Option<Self> {
        let usable = m.command || m.alt || is_function_key(key);
        usable.then(|| Self {
            key: key.name().to_string(),
            modifier: m.command,
            alt: m.alt,
            shift: m.shift,
        })
    }

    /// Whether pressing `key` with `m` is this combination.
    pub fn matches(&self, key: Key, m: Modifiers) -> bool {
        self.key == key.name()
            && self.modifier == m.command
            && self.alt == m.alt
            && self.shift == m.shift
    }

    /// The egui key this binding's name stands for.
    pub fn key(&self) -> Option<Key> {
        Key::from_name(&self.key)
    }
}

/// F1 to F35 (a key on its own is safe as a shortcut).
fn is_function_key(key: Key) -> bool {
    key.name()
        .strip_prefix('F')
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// The shortcuts changed from their built-in combinations, by shortcut id:
/// a recorded combination, or `None` for one switched off.
pub type KeybindOverrides = BTreeMap<String, Option<Binding>>;

/// egui memory: the shortcut (`id`) whose combination is being recorded.
const RECORDING: &str = "settings_keybind_recording";

/// The shortcut being recorded in Settings, if any.
pub fn recording(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp::<String>(egui::Id::new(RECORDING)))
}

/// Record the next combination for shortcut `id`.
pub fn start_recording(ctx: &egui::Context, id: &str) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(RECORDING), id.to_string()));
}

/// Stop recording (the combination was taken, or cancelled).
pub fn stop_recording(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<String>(egui::Id::new(RECORDING)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_bindings_need_a_modifier_or_an_f_key() {
        let ctrl = Modifiers {
            command: true,
            ..Default::default()
        };
        let shifted = Modifiers {
            shift: true,
            ..ctrl
        };
        let binding = Binding::from_key(Key::M, shifted).unwrap();
        assert_eq!(
            binding,
            Binding {
                key: "M".into(),
                modifier: true,
                alt: false,
                shift: true
            }
        );
        assert!(binding.matches(Key::M, shifted));
        assert!(!binding.matches(Key::M, ctrl));
        // Bare letters (and Shift + a letter) would take typing away.
        assert_eq!(Binding::from_key(Key::M, Modifiers::default()), None);
        assert_eq!(
            Binding::from_key(
                Key::M,
                Modifiers {
                    shift: true,
                    ..Default::default()
                }
            ),
            None
        );
        // An F key on its own is fine, and so is Alt with any key.
        assert_eq!(
            Binding::from_key(Key::F2, Modifiers::default())
                .unwrap()
                .key,
            "F2"
        );
        assert!(Binding::from_key(
            Key::ArrowUp,
            Modifiers {
                alt: true,
                ..Default::default()
            }
        )
        .is_some());
        assert_eq!(
            Binding::from_key(
                Key::F,
                Modifiers {
                    alt: true,
                    ..Default::default()
                }
            )
            .unwrap()
            .key,
            "F"
        );
    }
}
