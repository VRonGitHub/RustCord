//! One snapshot for the whole look, including a shortcut's other keys.
//! The window events also give RustCord a way to read its own keys when
//! the desktop won't let it see them elsewhere.

use super::{Duration, Instant, Mutex, WATCHED};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use eframe::winit::{
    event::{MouseButton, WindowEvent},
    keyboard::{Key, KeyCode, PhysicalKey},
    platform::modifier_supplement::KeyEventExtModifierSupplement,
    window::WindowId,
};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct Keys([u64; 4]);

impl Keys {
    pub(super) fn add(&mut self, vk: u32) {
        if (1..256).contains(&vk) {
            self.0[vk as usize / 64] |= 1 << (vk % 64);
        }
    }

    pub(super) fn has(&self, vk: u32) -> bool {
        match vk {
            0x10 => self.has(0xa0) || self.has(0xa1),
            0x11 => self.has(0xa2) || self.has(0xa3),
            0x12 => self.has(0xa4) || self.has(0xa5),
            _ => vk < 256 && self.0[vk as usize / 64] & (1 << (vk % 64)) != 0,
        }
    }
}

/// The letter printed by a key takes precedence over its US position.
/// The number pad has its own codes even when it types ordinary digits.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn virtual_key(physical: PhysicalKey, letter: Option<char>) -> Option<u32> {
    use KeyCode::*;
    let PhysicalKey::Code(code) = physical else {
        return None;
    };
    if let Some(c) = letter.filter(char::is_ascii_alphabetic) {
        return Some(u32::from(c.to_ascii_uppercase()));
    }
    Some(match code {
        Backspace => 8,
        Tab => 9,
        Enter | NumpadEnter => 0x0d,
        Pause => 0x13,
        CapsLock => 0x14,
        Escape => 0x1b,
        Space => 0x20,
        PageUp => 0x21,
        PageDown => 0x22,
        End => 0x23,
        Home => 0x24,
        ArrowLeft => 0x25,
        ArrowUp => 0x26,
        ArrowRight => 0x27,
        ArrowDown => 0x28,
        Insert => 0x2d,
        Delete => 0x2e,
        SuperLeft => 0x5b,
        SuperRight => 0x5c,
        NumpadMultiply => 0x6a,
        NumpadAdd => 0x6b,
        NumpadSubtract => 0x6d,
        NumpadDecimal | NumpadComma => 0x6e,
        NumpadDivide => 0x6f,
        NumLock => 0x90,
        ScrollLock => 0x91,
        ShiftLeft => 0xa0,
        ShiftRight => 0xa1,
        ControlLeft => 0xa2,
        ControlRight => 0xa3,
        AltLeft => 0xa4,
        AltRight => 0xa5,
        Semicolon => 0xba,
        Equal => 0xbb,
        Comma => 0xbc,
        Minus => 0xbd,
        Period => 0xbe,
        Slash => 0xbf,
        Backquote => 0xc0,
        BracketLeft => 0xdb,
        Backslash => 0xdc,
        BracketRight => 0xdd,
        Quote => 0xde,
        IntlBackslash => 0xe2,
        _ if (KeyA..=KeyZ).contains(&code) => 0x41 + (code as u32 - KeyA as u32),
        _ if (Digit0..=Digit9).contains(&code) => 0x30 + (code as u32 - Digit0 as u32),
        _ if (Numpad0..=Numpad9).contains(&code) => 0x60 + (code as u32 - Numpad0 as u32),
        _ if (F1..=F24).contains(&code) => 0x70 + (code as u32 - F1 as u32),
        _ => return None,
    })
}

#[derive(Default)]
struct Local {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    window: Option<WindowId>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    keys: Vec<(PhysicalKey, u32)>,
    buttons: Keys,
}

impl Local {
    fn snapshot(&self) -> Option<Keys> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.window?;
            let mut down = self.buttons;
            for &(_, vk) in &self.keys {
                down.add(vk);
            }
            Some(down)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        None
    }
}

static LOCAL: std::sync::LazyLock<Mutex<Local>> = std::sync::LazyLock::new(Mutex::default);

fn local() -> Option<Keys> {
    LOCAL.lock().unwrap_or_else(|e| e.into_inner()).snapshot()
}

pub(super) fn local_pressed(vk: u32) -> bool {
    local().is_some_and(|keys| keys.has(vk))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn window_input(id: WindowId, event: &WindowEvent) {
    use WindowEvent::*;
    if !matches!(
        event,
        Focused(_) | Destroyed | KeyboardInput { .. } | MouseInput { .. } | ModifiersChanged(_)
    ) {
        return;
    }
    let mut local = LOCAL.lock().unwrap_or_else(|e| e.into_inner());
    match event {
        Focused(true) => {
            *local = Local {
                window: Some(id),
                ..Default::default()
            };
        }
        _ if local.window != Some(id) => {}
        Focused(false) | Destroyed => *local = Local::default(),
        KeyboardInput {
            event,
            is_synthetic,
            ..
        } => {
            // Let go by position even when the layout changed in between.
            if !event.state.is_pressed() {
                local.keys.retain(|(key, _)| *key != event.physical_key);
            } else if !*is_synthetic
                && !event.repeat
                && !local.keys.iter().any(|(key, _)| *key == event.physical_key)
            {
                let letter = match event.key_without_modifiers() {
                    Key::Character(text) => text.chars().next(),
                    _ => None,
                };
                if let Some(vk) = virtual_key(event.physical_key, letter) {
                    local.keys.push((event.physical_key, vk));
                }
            }
        }
        ModifiersChanged(mods) => {
            let state = mods.state();
            local.keys.retain(|(_, vk)| match vk {
                0xa0 | 0xa1 => state.shift_key(),
                0xa2 | 0xa3 => state.control_key(),
                0xa4 | 0xa5 => state.alt_key(),
                0x5b | 0x5c => state.super_key(),
                _ => true,
            });
        }
        MouseInput { button, state, .. } => {
            let vk = match button {
                MouseButton::Left => 1,
                MouseButton::Right => 2,
                MouseButton::Middle => 4,
                MouseButton::Back => 5,
                MouseButton::Forward => 6,
                _ => return,
            };
            if state.is_pressed() {
                local.buttons.add(vk);
            } else {
                local.buttons.0[0] &= !(1 << vk);
            }
        }
        _ => {}
    }
}

/// A recording row renews this while visible. Closing Settings also stops
/// the extra polling, even if the row never gets another frame.
static RECORD: Mutex<Option<Recording>> = Mutex::new(None);
const VISIBLE: Duration = Duration::from_millis(250);

struct Recording {
    at: Instant,
    changes: std::collections::VecDeque<Keys>,
}

impl Recording {
    fn push(&mut self, keys: Keys) {
        // A tap can be over between two frames of Settings. Keep the
        // first look as well, for the keys already held at the start.
        if self.changes.back() != Some(&keys) && self.changes.len() < 16 {
            self.changes.push_back(keys);
        }
    }
}

pub(super) fn begin_recording() {
    *RECORD.lock().unwrap_or_else(|e| e.into_inner()) = Some(Recording {
        at: Instant::now(),
        changes: Default::default(),
    });
    super::wake_watcher();
}

pub(super) fn end_recording() {
    *RECORD.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub(super) fn escape_pressed() -> bool {
    RECORD
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|r| r.changes.iter().any(|keys| keys.has(0x1b)))
}

pub(super) fn recording() -> Option<Keys> {
    let mut record = RECORD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(active) = record.as_mut().filter(|r| r.at.elapsed() < VISIBLE) {
        active.at = Instant::now();
        return active.changes.pop_front();
    }
    drop(record);
    begin_recording();
    None
}

pub(super) fn is_recording() -> bool {
    let mut record = RECORD.lock().unwrap_or_else(|e| e.into_inner());
    if record.as_ref().is_some_and(|r| r.at.elapsed() >= VISIBLE) {
        *record = None;
    }
    record.is_some()
}

pub(super) fn system_wide() -> bool {
    #[cfg(target_os = "linux")]
    return super::linux::system_wide();
    #[cfg(target_os = "macos")]
    return super::macos::allowed();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    false
}

#[derive(Default)]
pub(super) struct Reader {
    #[cfg(target_os = "linux")]
    desktop: super::linux::Reader,
    #[cfg(target_os = "macos")]
    desktop: super::macos::Reader,
}

impl Reader {
    pub(super) fn look(
        &mut self,
        _ptt: u32,
        _shortcuts: &[(u8, Option<(u32, u32)>); WATCHED],
    ) -> Option<Keys> {
        let recording = is_recording();
        #[cfg(target_os = "linux")]
        let global = self.desktop.read();
        #[cfg(target_os = "macos")]
        let global = self.desktop.read(_ptt, _shortcuts, recording);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let global = None;
        let sample = global.or_else(local);
        if recording {
            if let (Some(row), Some(keys)) = (
                RECORD.lock().unwrap_or_else(|e| e.into_inner()).as_mut(),
                sample,
            ) {
                row.push(keys);
            }
        }
        sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_between_frames_keeps_its_press_and_release() {
        let mut r = Recording {
            at: Instant::now(),
            changes: Default::default(),
        };
        let up = Keys::default();
        let mut down = up;
        down.add(0x41);
        for sample in [up, up, down, down, up] {
            r.push(sample);
        }
        assert_eq!(r.changes.into_iter().collect::<Vec<_>>(), [up, down, up]);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn losing_focus_releases_buttons_even_without_a_button_up_event() {
        use eframe::winit::event::{DeviceId, ElementState};
        let window = WindowId::dummy();
        window_input(window, &WindowEvent::Focused(true));
        window_input(
            window,
            &WindowEvent::MouseInput {
                device_id: DeviceId::dummy(),
                button: MouseButton::Back,
                state: ElementState::Pressed,
            },
        );
        assert!(local_pressed(5));
        window_input(window, &WindowEvent::Focused(false));
        assert_eq!(local(), None);
        window_input(window, &WindowEvent::Focused(true));
        assert!(!local_pressed(5));
        window_input(window, &WindowEvent::Destroyed);
        assert_eq!(local(), None);
    }

    #[test]
    fn a_side_also_counts_as_the_ordinary_modifier() {
        let mut down = Keys::default();
        for vk in [0xa0, 0xa3, 0xa5, 0x5b, 4, 6] {
            down.add(vk);
        }
        for vk in [0x10, 0x11, 0x12, 0x5b, 4, 6] {
            assert!(down.has(vk));
        }
        for vk in [0xa1, 0xa2, 0xa4, 0x5c, 5, 256] {
            assert!(!down.has(vk));
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn letters_follow_the_layout_and_the_number_pad_stays_separate() {
        use KeyCode::*;
        let key = |code, letter| virtual_key(PhysicalKey::Code(code), letter);
        assert_eq!(key(KeyQ, Some('a')), Some(0x41));
        assert_eq!(key(KeyZ, None), Some(0x5a));
        assert_eq!(key(Digit9, Some('9')), Some(0x39));
        assert_eq!(key(Numpad9, Some('9')), Some(0x69));
        assert_eq!(key(F24, None), Some(0x87));
    }
}
