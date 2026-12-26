//! Editable keyboard shortcuts: the combinations recorded in Settings →
//! Keybinds for RustCord's own shortcuts, replacing the built-in ones.

use crate::app::RustCord;
use crate::hotkey::{Pressed, Toggle};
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

    /// Whether a text box has its own use for this combination, so that as an
    /// app-wide shortcut it would take it away: selecting, copying, undoing,
    /// moving and deleting by word, and the letters typed with AltGr (which
    /// is Ctrl + Alt; ⌥ on macOS).
    pub fn edits_text(&self, mac: bool) -> bool {
        let Some(key) = self.key() else { return false };
        let character = (key.symbol_or_name().chars().count() == 1 || key == Key::Quote) && !matches!(key, Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight);
        let typed = if mac { self.alt && !self.modifier } else { self.alt && self.modifier && !self.shift };
        let moves = matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End | Key::Backspace | Key::Delete);
        let edits = matches!(key, Key::A | Key::C | Key::X | Key::V | Key::Z | Key::Y | Key::Insert);
        (typed && character) || (self.modifier && !self.alt && (moves || edits)) || (mac && self.alt && moves)
    }

    /// This combination as Windows' virtual key and `overlay::MOD_*` bits, as
    /// toggle keybinds are saved.
    pub fn virtual_key(&self) -> Option<(u32, u32)> {
        use crate::overlay::{MOD_ALT, MOD_CONTROL, MOD_SHIFT};
        let mods = [(self.alt, MOD_ALT), (self.modifier, MOD_CONTROL), (self.shift, MOD_SHIFT)];
        let mods = mods.into_iter().filter(|(on, _)| *on).fold(0, |m, (_, bit)| m | bit);
        Some((crate::overlay::virtual_key(self.key()?)?, mods))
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

impl RustCord {
    /// The Custom Keybinds that do what a button in the app does.
    pub(crate) fn more_keybinds(&mut self, ctx: &egui::Context, pressed: Pressed) {
        let in_voice = self.voice.is_some();
        if pressed.has(Toggle::Camera) && self.voice.as_ref().is_some_and(|v| v.connected) {
            self.toggle_camera();
        }
        if pressed.has(Toggle::VoiceMode) {
            self.voice_ui.prefs.push_to_talk ^= true;
            self.voice_ui.changed();
        }
        // (A DM's call has the DM itself for its chat.)
        if let Some(call) = self.voice.as_ref().filter(|v| pressed.has(Toggle::VoiceChat) && v.guild.is_some()).map(|v| v.channel) {
            // With the call not on screen, it opens with its chat.
            if self.current_channel == Some(call) {
                self.golive_ui.chat_open ^= true;
            } else {
                self.open_call_view();
                self.golive_ui.chat_open = true;
            }
        }
        if pressed.has(Toggle::Soundboard) && in_voice {
            self.soundboard_at_pointer(ctx);
        }
        if pressed.has(Toggle::Clip) {
            self.save_clip();
        }
        if pressed.has(Toggle::Disconnect) && in_voice {
            self.leave_voice();
        }
        let elsewhere = |id| self.voice.as_ref().is_none_or(|v| v.channel != id);
        if let Some(channel) = self.voice_ui.prefs.switch_voice_channel.filter(|id| pressed.has(Toggle::SwitchVoice) && elsewhere(*id) && self.store.channels.contains_key(id)) {
            self.join_voice(channel);
        }
        if pressed.has(Toggle::Back) != pressed.has(Toggle::Forward) {
            self.navigate_history(pressed.has(Toggle::Forward));
        }
        if self.switcher.is_none() && !self.settings_open {
            if pressed.has(Toggle::NewTab) {
                self.open_new_tab_picker(ctx);
            }
            if pressed.has(Toggle::CloseTab) && self.tabs.len() > 1 {
                self.close_tab(self.tabs.active_id());
            }
            if pressed.has(Toggle::NextTab) != pressed.has(Toggle::PreviousTab) {
                if let Some(id) = self.tabs.beside(pressed.has(Toggle::NextTab)) {
                    self.switch_tab(id);
                }
            }
        }
        if pressed.has(Toggle::QuickSwitcher) {
            if self.switcher.is_some() {
                self.close_switcher(ctx);
            } else {
                self.open_switcher(ctx);
            }
        }
    }

    /// Opens the soundboard where the pointer is (Discord's keybinds do), or closes it.
    pub(crate) fn soundboard_at_pointer(&mut self, ctx: &egui::Context) {
        if self.voice.is_none() && !self.soundboard_open() {
            return;
        }
        let at = ctx.input(|i| i.pointer.latest_pos()).unwrap_or_else(|| ctx.screen_rect().center());
        self.toggle_soundboard(egui::Rect::from_center_size(at, egui::Vec2::ZERO));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(key: Key, modifier: bool, alt: bool, shift: bool) -> Binding {
        Binding { key: key.name().into(), modifier, alt, shift }
    }

    #[test]
    fn text_boxes_keep_their_own_combinations() {
        for key in [Key::A, Key::C, Key::V, Key::X, Key::Z, Key::Backspace, Key::ArrowLeft] {
            assert!(keys(key, true, false, false).edits_text(false), "{key:?}");
        }
        assert!(keys(Key::Z, true, false, true).edits_text(false));
        // AltGr + E is Ctrl + Alt + E, and ⌥ E types on macOS.
        assert!(keys(Key::Quote, true, true, false).edits_text(false));
        assert!(keys(Key::E, true, true, false).edits_text(false));
        assert!(keys(Key::E, false, true, false).edits_text(true) && !keys(Key::E, false, true, false).edits_text(false));
        for free in [keys(Key::M, true, false, true), keys(Key::K, true, false, false), keys(Key::F2, false, false, false), keys(Key::ArrowUp, true, true, false)] {
            assert!(!free.edits_text(false) && !free.edits_text(true), "{free:?}");
        }
    }

    #[test]
    fn combinations_are_known_by_windows_codes() {
        use crate::overlay::{MOD_ALT, MOD_CONTROL, MOD_SHIFT};
        assert_eq!(keys(Key::F2, false, false, false).virtual_key(), Some((0x71, 0)));
        assert_eq!(keys(Key::M, true, false, true).virtual_key(), Some((0x4d, MOD_CONTROL | MOD_SHIFT)));
        assert_eq!(keys(Key::Num0, false, true, false).virtual_key(), Some((0x30, MOD_ALT)));
        assert_eq!(keys(Key::Comma, true, false, false).virtual_key(), Some((0xbc, MOD_CONTROL)));
    }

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
