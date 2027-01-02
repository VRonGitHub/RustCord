//! The combined session includes keys held in another app. These queries
//! leave the events with that app and need no event tap.

use super::native::{virtual_key, Keys};
use super::{combo_uses, is_modifier_key, Duration, Instant, Mutex, WATCHED};
use dispatch2::DispatchQueue;
use eframe::winit::{keyboard::PhysicalKey, platform::scancode::PhysicalKeyExtScancode};
use objc2_core_graphics::{
    CGEventFlags, CGEventSource, CGEventSourceStateID, CGMouseButton, CGPreflightListenEventAccess,
    CGRequestListenEventAccess,
};
use std::ffi::c_void;
use std::sync::{LazyLock, Once};

const SESSION: CGEventSourceStateID = CGEventSourceStateID::CombinedSessionState;

pub(super) fn allowed() -> bool {
    CGPreflightListenEventAccess()
}

/// Called only when a shortcut is enabled or recorded. The system's
/// prompt belongs on the main thread, outside the voice settings lock.
pub(super) fn request_access() {
    static ASK: Once = Once::new();
    ASK.call_once(|| {
        DispatchQueue::main().exec_async(|| {
            if !allowed() {
                CGRequestListenEventAccess();
            }
            refresh_layout();
        });
    });
}

type Layout = [u8; 128];
static LAYOUT: LazyLock<Mutex<Layout>> = LazyLock::new(|| Mutex::new(layout(|_| None)));

/// winit's Mac scancodes are the kVK codes. Keep their positions for
/// non-Latin layouts and use the unmodified characters for letters.
fn layout(mut letter: impl FnMut(u16) -> Option<char>) -> Layout {
    std::array::from_fn(|code| {
        let physical = PhysicalKey::from_scancode(code as u32);
        virtual_key(physical, letter(code as u16)).unwrap_or(0) as u8
    })
}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: *const c_void;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
    fn TISGetInputSourceProperty(source: *mut c_void, property: *const c_void) -> *const c_void;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        layout: *const c_void,
        code: u16,
        action: u16,
        modifiers: u32,
        keyboard: u32,
        options: u32,
        dead_keys: *mut u32,
        capacity: usize,
        written: *mut usize,
        text: *mut u16,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(object: *const c_void);
}

/// The input source owns the layout bytes until released. Only the small
/// table of virtual keys is shared with the key thread.
fn refresh_layout() {
    // SAFETY: Called on the main queue. This property is a CFData. The
    // output buffer and length belong to this call, as does the dead key state.
    unsafe {
        let source = TISCopyCurrentKeyboardLayoutInputSource();
        if source.is_null() {
            return;
        }
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        let bytes = data
            .cast::<objc2_core_foundation::CFData>()
            .as_ref()
            .map(|data| data.byte_ptr());
        let keyboard = u32::from(LMGetKbdType());
        let map = layout(|code| {
            let bytes = bytes.filter(|p| !p.is_null())?;
            let mut text = [0u16; 16];
            let mut written = 0;
            let mut dead = 0;
            // kUCKeyActionDisplay with kUCKeyTranslateNoDeadKeysMask.
            let status = UCKeyTranslate(
                bytes.cast(),
                code,
                3,
                0,
                keyboard,
                1,
                &mut dead,
                text.len(),
                &mut written,
                text.as_mut_ptr(),
            );
            if status != 0 || written != 1 {
                return None;
            }
            char::from_u32(u32::from(text[0]))
        });
        CFRelease(source);
        *LAYOUT.lock().unwrap_or_else(|e| e.into_inner()) = map;
    }
}

#[derive(Default)]
pub(super) struct Reader {
    checked: Option<Instant>,
    access: bool,
}

impl Reader {
    pub(super) fn read(
        &mut self,
        ptt: u32,
        shortcuts: &[(u8, Option<(u32, u32)>); WATCHED],
        recording: bool,
    ) -> Option<Keys> {
        if self
            .checked
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
        {
            self.checked = Some(Instant::now());
            self.access = allowed();
            if self.access {
                DispatchQueue::main().exec_async(refresh_layout);
            }
        }
        if !self.access {
            return None;
        }
        let flags = CGEventSource::flags_state(SESSION);
        let mut keys = Keys::default();
        let combos = || shortcuts.iter().filter_map(|(_, combo)| *combo);
        // A modifier by itself needs to know whether anything else went
        // down while it was held. Ordinarily only the bound keys are read.
        let all =
            recording || combos().any(|(key, _)| is_modifier_key(key) && modifier_down(flags, key));
        let wanted = |vk| all || vk == ptt || combos().any(|combo| combo_uses(combo, vk));
        let map = *LAYOUT.lock().unwrap_or_else(|e| e.into_inner());
        for (code, vk) in map.into_iter().enumerate() {
            let vk = u32::from(vk);
            if vk == 0 {
                continue;
            }
            if is_modifier_key(vk) {
                if !modifier_down(flags, vk) {
                    continue;
                }
            } else if !wanted(vk) {
                continue;
            }
            if CGEventSource::key_state(SESSION, code as u16) {
                keys.add(vk);
            }
        }
        for (button, vk) in [1, 2, 4, 5, 6].into_iter().enumerate() {
            if wanted(vk) && CGEventSource::button_state(SESSION, CGMouseButton(button as u32)) {
                keys.add(vk);
            }
        }
        Some(keys)
    }
}

fn modifier_down(flags: CGEventFlags, vk: u32) -> bool {
    flags.contains(match vk {
        0xa0 | 0xa1 => CGEventFlags::MaskShift,
        0xa2 | 0xa3 => CGEventFlags::MaskControl,
        0xa4 | 0xa5 => CGEventFlags::MaskAlternate,
        _ => CGEventFlags::MaskCommand,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_codes_include_zero_and_both_sides() {
        let map = layout(|_| None);
        assert_eq!(map[0], 0x41);
        assert_eq!(map[0x7a], 0x70);
        assert_eq!(map[0x52], 0x60);
        assert_eq!(
            map[0x36..=0x3e],
            [0x5c, 0x5b, 0xa0, 0x14, 0xa4, 0xa2, 0xa1, 0xa5, 0xa3]
        );
        assert_eq!(layout(|code| (code == 0).then_some('q'))[0], 0x51);
    }
}
