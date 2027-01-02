//! X11 tells RustCord what is held without a grab. XWayland can see only
//! part of the desktop, so use the window events there too.

use super::native::{virtual_key, Keys};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use winit::keyboard::PhysicalKey;
use winit::platform::scancode::PhysicalKeyExtScancode;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{ConnectionExt as _, Device, DeviceType};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

static X11: LazyLock<bool> = LazyLock::new(|| {
    crate::linux::wayland_display().is_none()
        && std::env::var("XDG_SESSION_TYPE").as_deref() != Ok("wayland")
        && std::env::var_os("DISPLAY").is_some()
});
static UNAVAILABLE: AtomicBool = AtomicBool::new(false);

pub(super) fn system_wide() -> bool {
    *X11 && !UNAVAILABLE.load(Ordering::Acquire)
}

/// A stalled X server mustn't leave the microphone open. Only this reader
/// owns the connection. It sleeps between requests from the key thread.
struct Link {
    request: SyncSender<()>,
    reply: Receiver<Option<Keys>>,
}

impl Link {
    fn start() -> Option<Self> {
        let (request, requests) = sync_channel(1);
        let (replies, reply) = sync_channel(1);
        std::thread::Builder::new()
            .name("rustcord-x11-keys".into())
            .spawn(move || {
                let mut display = Display::open();
                while requests.recv().is_ok() {
                    let keys = display.as_mut().and_then(Display::read);
                    if replies.send(keys).is_err() || keys.is_none() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { request, reply })
    }
}

#[derive(Default)]
pub(super) struct Reader {
    link: Option<Link>,
    retry: Option<Instant>,
    pending: bool,
}

impl Reader {
    pub(super) fn read(&mut self) -> Option<Keys> {
        if !*X11 || self.retry.is_some_and(|at| at > Instant::now()) {
            return None;
        }
        let keys = self.query();
        if keys.is_none() {
            self.retry = Some(Instant::now() + Duration::from_secs(2));
        }
        if UNAVAILABLE.swap(keys.is_none(), Ordering::AcqRel) != keys.is_none() {
            if let Some(ctx) = super::CTX.get() {
                ctx.request_repaint();
            }
        }
        keys
    }

    fn query(&mut self) -> Option<Keys> {
        if self.link.is_none() {
            self.link = Link::start();
        }
        let link = self.link.as_ref()?;
        // If a reply finally came after a timeout, its keys are no longer current.
        if self.pending {
            match link.reply.try_recv() {
                Ok(_) => self.pending = false,
                Err(std::sync::mpsc::TryRecvError::Empty) => return None,
                Err(_) => {
                    self.link = None;
                    self.pending = false;
                    return None;
                }
            }
        }
        if link.request.send(()).is_ok() {
            match link.reply.recv_timeout(Duration::from_millis(100)) {
                Ok(Some(keys)) => return Some(keys),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    self.pending = true;
                    return None;
                }
                _ => {}
            }
        }
        self.link = None;
        None
    }
}

struct Display {
    conn: RustConnection,
    root: u32,
    pointer: Option<u16>,
    map: [[u8; 256]; 2],
}

impl Display {
    fn open() -> Option<Self> {
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        // XI2 also reports buttons 8 and 9. Core QueryPointer stops at 5.
        let pointer = (|| {
            conn.xinput_xi_query_version(2, 0).ok()?.reply().ok()?;
            let reply = conn
                .xinput_xi_get_client_pointer(x11rb::NONE)
                .ok()?
                .reply()
                .ok()?;
            if reply.set && reply.deviceid > 1 {
                return Some(reply.deviceid);
            }
            // A connection that never moved a pointer may not have one assigned.
            conn.xinput_xi_query_device(Device::ALL_MASTER)
                .ok()?
                .reply()
                .ok()?
                .infos
                .into_iter()
                .find(|d| d.enabled && d.type_ == DeviceType::MASTER_POINTER)
                .map(|d| d.deviceid)
        })();
        let mut display = Self {
            conn,
            root,
            pointer,
            map: [[0; 256]; 2],
        };
        display.remap()?;
        Some(display)
    }

    fn remap(&mut self) -> Option<()> {
        let setup = self.conn.setup();
        let first = setup.min_keycode;
        let count = setup.max_keycode.checked_sub(first)?.checked_add(1)?;
        let mapping = self
            .conn
            .get_keyboard_mapping(first, count)
            .ok()?
            .reply()
            .ok()?;
        let stride = usize::from(mapping.keysyms_per_keycode);
        if stride == 0 || mapping.keysyms.len() != usize::from(count) * stride {
            return None;
        }
        // The core mapping gives the first two groups' unshifted and
        // shifted symbols first. Keep the position for non-Latin layouts.
        for (code, syms) in (first..=setup.max_keycode).zip(mapping.keysyms.chunks_exact(stride)) {
            let base = syms[0];
            let second = syms.get(2).copied().filter(|s| *s != 0).unwrap_or(base);
            for (map, sym) in self.map.iter_mut().zip([base, second]) {
                map[usize::from(code)] = key(code, sym).unwrap_or(0) as u8;
            }
        }
        Some(())
    }

    fn read(&mut self) -> Option<Keys> {
        let mut changed = false;
        while let Some(event) = self.conn.poll_for_event().ok()? {
            changed |= matches!(event, Event::MappingNotify(_));
        }
        if changed {
            self.remap()?;
        }
        let keyboard = self.conn.query_keymap().ok()?;
        let mut keys = Keys::default();
        let pointer = self.pointer.and_then(|device| {
            self.conn
                .xinput_xi_query_pointer(self.root, device)
                .ok()?
                .reply()
                .ok()
        });
        let group = if let Some(reply) = pointer {
            buttons(
                &mut keys,
                reply.buttons.first().copied().unwrap_or_default(),
            );
            reply.group.effective
        } else {
            self.pointer = None;
            let reply = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
            let mask = u16::from(reply.mask);
            buttons(&mut keys, u32::from((mask >> 7) & 0x3e));
            ((mask >> 13) & 3) as u8
        };
        let map = &self.map[usize::from(group == 1)];
        for (i, mut bits) in keyboard.reply().ok()?.keys.into_iter().enumerate() {
            while bits != 0 {
                let code = i * 8 + bits.trailing_zeros() as usize;
                keys.add(u32::from(map[code]));
                bits &= bits - 1;
            }
        }
        Some(keys)
    }
}

/// The wheel sends buttons 4 through 7. Back and Forward follow them.
fn buttons(keys: &mut Keys, mask: u32) {
    for (button, vk) in [(1, 1), (2, 4), (3, 2), (8, 5), (9, 6)] {
        if mask & (1 << button) != 0 {
            keys.add(vk);
        }
    }
}

/// Modifier remaps (including Caps Lock as Control) and letters follow
/// X's keyboard mapping. X11 keycodes start eight past Linux scancodes.
fn key(code: u8, sym: u32) -> Option<u32> {
    Some(match sym {
        0 => return None,
        0x41..=0x5a | 0x30..=0x39 => sym,
        0x61..=0x7a => sym - 0x20,
        0xffe1 => 0xa0,
        0xffe2 => 0xa1,
        0xffe3 => 0xa2,
        0xffe4 => 0xa3,
        0xffe5 => 0x14,
        0xffe9 => 0xa4,
        0xffea | 0xfe03 => 0xa5,
        0xffeb | 0xffe7 => 0x5b,
        0xffec | 0xffe8 => 0x5c,
        0xffbe..=0xffd5 => sym - 0xffbe + 0x70,
        0xffb0..=0xffb9 => sym - 0xffb0 + 0x60,
        0xff1b => 0x1b,
        0xff0d | 0xff8d => 0x0d,
        0xff08 => 8,
        0xff09 => 9,
        0x20 => 0x20,
        _ => {
            return virtual_key(
                PhysicalKey::from_scancode(u32::from(code.checked_sub(8)?)),
                None,
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_modifiers_and_number_pad() {
        assert_eq!(key(24, 0x61), Some(0x41));
        assert_eq!(key(24, 0x71), Some(0x51));
        assert_eq!(key(24, 0x6ca), Some(0x51));
        assert_eq!(key(66, 0xffe3), Some(0xa2));
        assert_eq!(key(108, 0xfe03), Some(0xa5));
        assert_eq!(key(133, 0xffeb), Some(0x5b));
        assert_eq!(key(134, 0xffec), Some(0x5c));
        assert_eq!(key(87, 0xff9c), Some(0x61));
        assert_eq!(key(95, 0xffc8), Some(0x7a));
        assert_eq!(key(38, 0), None);
    }

    #[test]
    fn wheel_does_not_count_as_a_side_button() {
        let mut keys = Keys::default();
        buttons(&mut keys, 0xf0);
        assert_eq!(keys, Keys::default());
        buttons(&mut keys, (1 << 2) | (1 << 8) | (1 << 9));
        assert!(keys.has(4) && keys.has(5) && keys.has(6));
    }
}
