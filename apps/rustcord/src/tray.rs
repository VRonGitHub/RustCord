//! The notification-area (tray) icon, like Discord's and Vesktop's: click it
//! to bring RustCord up; right-click for Open, About, Reset RustCord,
//! Restart and Quit (in a dark menu). Also: closing the window to it on
//! Windows, and Windows 11's rounded corners for the frameless window.
//!
//! The icon lives on its own thread with a hidden window for its messages
//! (plain Win32: Shell_NotifyIcon, TrackPopupMenu); picks reach the app over a
//! channel and wake it. On Linux it is a StatusNotifierItem on the session bus
//! (`ksni`), which is what KDE, XFCE and Cinnamon panels show.

#[cfg(not(any(windows, target_os = "linux")))]
use std::sync::mpsc::Receiver;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Open,
    About,
    /// Confirmed: log out, clear RustCord's settings and cache, restart.
    Reset,
    Restart,
    Quit,
    /// The menu's call items (Discord's, in a call only).
    ToggleMute,
    ToggleDeafen,
    VoiceSettings,
    /// A RustCord notification was clicked.
    Notification,
    /// Linux: the desktop started showing status notifier items again.
    #[cfg(target_os = "linux")]
    TrayUp,
    /// Linux: the desktop stopped showing them (a panel restart, or GNOME
    /// without the AppIndicator extension). The window must not stay hidden.
    #[cfg(target_os = "linux")]
    TrayDown,
}

#[cfg(windows)]
pub use win::{ask_others_to_quit, from_tray, is_foreground, notify, others_running, remove, round_corners, set_badge, set_call_menu, set_tray_icon, set_window_icons, start, system_animations, system_high_contrast, system_light_theme, take_keyboard_focus, to_tray};
#[cfg(target_os = "linux")]
pub use linux::{remove, start};

#[cfg(not(any(windows, target_os = "linux")))]
pub fn start(_: eframe::egui::Context) -> Option<Receiver<TrayAction>> {
    None
}
#[cfg(not(any(windows, target_os = "linux")))]
pub fn remove() {}
#[cfg(not(windows))]
pub fn round_corners(_: isize) {}
#[cfg(not(windows))]
pub fn to_tray(_: isize) {}
#[cfg(not(windows))]
pub fn from_tray(_: isize) {}
#[cfg(not(windows))]
pub fn is_foreground(_: isize) -> Option<bool> {
    None
}
#[cfg(not(windows))]
pub fn take_keyboard_focus(_: isize) {}
#[cfg(not(windows))]
pub fn set_window_icons(_: isize) {}
#[cfg(not(windows))]
pub fn notify(_: &str, _: &str) {}
#[cfg(not(any(windows, target_os = "macos")))]
pub fn set_badge(_: isize, _: Badge) {}
#[cfg(not(windows))]
pub fn set_tray_icon(_: TrayIcon) {}
#[cfg(not(windows))]
pub fn set_call_menu(_: Option<CallMenu>) {}

/// macOS: the badge on RustCord's Dock icon, as Discord's app shows it: the
/// mention count, or a dot for unread messages.
#[cfg(target_os = "macos")]
pub fn set_badge(_: isize, badge: Badge) {
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;
    // The Dock is reached from the main thread, which the UI runs on.
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    let label = match badge {
        Badge::None => None,
        Badge::Dot => Some(NSString::from_str("•")),
        Badge::Count(n) => Some(NSString::from_str(&n.to_string())),
    };
    NSApplication::sharedApplication(mtm).dockTile().setBadgeLabel(label.as_deref());
}

/// macOS: an Edit menu (Undo, Redo, Cut, Copy, Paste, Select All) in the
/// menu bar. Web views (the login page, captchas) only get Cmd+C / Cmd+V
/// through one (#21). RustCord's own text fields read those keys
/// themselves: the items are off while nothing in the window answers them,
/// so the keys reach the window as before.
#[cfg(target_os = "macos")]
pub fn add_edit_menu() {
    use objc2::{sel, MainThreadOnly};
    use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
    use objc2_foundation::NSString;
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    // winit's menu bar (the app menu) is there once the app has launched.
    let Some(bar) = NSApplication::sharedApplication(mtm).mainMenu() else { return };
    let edit = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Edit"));
    let items = [
        Some(("Undo", sel!(undo:), "z")),
        // An upper-case key means Shift too.
        Some(("Redo", sel!(redo:), "Z")),
        None,
        Some(("Cut", sel!(cut:), "x")),
        Some(("Copy", sel!(copy:), "c")),
        Some(("Paste", sel!(paste:), "v")),
        Some(("Select All", sel!(selectAll:), "a")),
    ];
    for item in items {
        let item = match item {
            // SAFETY: standard responder actions, sent to whatever is focused.
            Some((title, action, key)) => unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(action), &NSString::from_str(key))
            },
            None => NSMenuItem::separatorItem(mtm),
        };
        edit.addItem(&item);
    }
    let holder = NSMenuItem::new(mtm);
    holder.setSubmenu(Some(&edit));
    bar.addItem(&holder);
}
#[cfg(not(windows))]
pub fn system_animations() -> bool {
    true
}
#[cfg(not(windows))]
pub fn system_light_theme() -> bool {
    false
}
#[cfg(not(windows))]
pub fn system_high_contrast() -> bool {
    false
}

/// Linux: the notification-area icon, a StatusNotifierItem on D-Bus (what
/// KDE, XFCE and Cinnamon show; GNOME needs the AppIndicator extension).
#[cfg(target_os = "linux")]
mod linux {
    use super::TrayAction;
    use std::sync::mpsc::{Receiver, Sender};
    use std::sync::{Mutex, OnceLock};

    /// The running tray service, kept so it can be taken down before exiting.
    static TRAY: OnceLock<Mutex<Option<ksni::blocking::Handle<Tray>>>> = OnceLock::new();

    struct Tray {
        tx: Sender<TrayAction>,
        ctx: eframe::egui::Context,
    }

    impl Tray {
        fn send(&self, action: TrayAction) {
            let _ = self.tx.send(action);
            // The window may be hidden: wake the UI so it sees the pick.
            self.ctx.request_repaint();
        }
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "rustcord".into()
        }
        fn title(&self) -> String {
            "RustCord".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            icon()
        }
        /// Left click, like Windows' tray icon: bring RustCord up.
        fn activate(&mut self, _x: i32, _y: i32) {
            self.send(TrayAction::Open);
        }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::{MenuItem, StandardItem};
            // (Windows also offers Reset; its native message box asks first.
            // There's no confirmation dialog here yet, so it's left out.)
            vec![
                StandardItem { label: "Open".into(), activate: Box::new(|t: &mut Tray| t.send(TrayAction::Open)), ..Default::default() }.into(),
                StandardItem { label: "About".into(), activate: Box::new(|t: &mut Tray| t.send(TrayAction::About)), ..Default::default() }.into(),
                StandardItem { label: "Restart".into(), activate: Box::new(|t: &mut Tray| t.send(TrayAction::Restart)), ..Default::default() }.into(),
                MenuItem::Separator,
                StandardItem { label: "Quit".into(), activate: Box::new(|t: &mut Tray| t.send(TrayAction::Quit)), ..Default::default() }.into(),
            ]
        }
        /// A panel restart takes the watcher away for a moment: keep the
        /// service waiting, and tell the app so a hidden window comes back.
        fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
            self.send(TrayAction::TrayDown);
            true
        }
        fn watcher_online(&self) {
            self.send(TrayAction::TrayUp);
        }
    }

    /// RustCord's icon at the sizes panels ask for. A host scales whatever it
    /// gets, but a few exact sizes stay crisp.
    fn icon() -> Vec<ksni::Icon> {
        static ICON: OnceLock<Vec<ksni::Icon>> = OnceLock::new();
        ICON.get_or_init(|| {
            let img = match image::load_from_memory(include_bytes!("../assets/icon-256.png")) {
                Ok(img) => img,
                Err(e) => {
                    log::warn!("tray: couldn't decode the icon ({e})");
                    return Vec::new();
                }
            };
            [16u32, 22, 24, 32, 48]
                .into_iter()
                .map(|size| {
                    let img = img.resize_exact(size, size, image::imageops::FilterType::Lanczos3).into_rgba8();
                    let (width, height) = img.dimensions();
                    let mut data = img.into_vec();
                    // ksni wants ARGB32 in network byte order; image gives RGBA.
                    for pixel in data.as_chunks_mut::<4>().0 {
                        pixel.rotate_right(1);
                    }
                    ksni::Icon { width: width as i32, height: height as i32, data }
                })
                .collect()
        })
        .clone()
    }

    /// Start the tray icon. Picks arrive on the returned channel. `None` when
    /// the desktop has no StatusNotifier host.
    pub fn start(ctx: eframe::egui::Context) -> Option<Receiver<TrayAction>> {
        use ksni::blocking::TrayMethods;
        let (tx, rx) = std::sync::mpsc::channel();
        match (Tray { tx, ctx }).spawn() {
            Ok(handle) => {
                *TRAY.get_or_init(|| Mutex::new(None)).lock().ok()? = Some(handle);
                log::info!("tray: Linux status notifier started");
                Some(rx)
            }
            Err(e) => {
                // GNOME without its AppIndicator extension is the usual case.
                log::info!("tray: no notification-area icon on this desktop ({e})");
                None
            }
        }
    }

    /// Take the icon away before exiting.
    pub fn remove() {
        if let Some(handle) = TRAY.get().and_then(|t| t.lock().ok()).and_then(|mut slot| slot.take()) {
            let _ = handle.shutdown();
        }
    }
}

/// What the taskbar button's badge shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    None,
    /// Unread messages, no mentions.
    Dot,
    /// This many mentions and DMs.
    Count(u32),
}

/// What the notification-area icon shows, Discord's six: in a call, how
/// you are in it; otherwise whether anything is unread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrayIcon {
    #[default]
    Normal,
    Unread,
    Connected,
    Speaking,
    Muted,
    Deafened,
}

/// How you are in the call you're in, for the tray menu's Mute and Deafen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallMenu {
    pub muted: bool,
    pub deafened: bool,
    /// A moderator's mute or deafen: the item is greyed, as in Discord.
    pub server_muted: bool,
    pub server_deafened: bool,
}

impl TrayIcon {
    #[cfg_attr(not(windows), allow(dead_code))]
    const ALL: [TrayIcon; 6] = [TrayIcon::Normal, TrayIcon::Unread, TrayIcon::Connected, TrayIcon::Speaking, TrayIcon::Muted, TrayIcon::Deafened];

    /// Discord's order: deafened, muted, speaking, connected (in a call), else unread.
    pub fn pick(in_call: bool, deafened: bool, muted: bool, speaking: bool, unread: bool) -> TrayIcon {
        match (in_call, deafened, muted, speaking) {
            (true, true, ..) => TrayIcon::Deafened,
            (true, _, true, _) => TrayIcon::Muted,
            (true, _, _, true) => TrayIcon::Speaking,
            (true, ..) => TrayIcon::Connected,
            _ if unread => TrayIcon::Unread,
            _ => TrayIcon::Normal,
        }
    }
}

#[cfg(windows)]
mod win {
    use super::TrayAction;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::mpsc::{Receiver, Sender};
    use std::sync::{Mutex, OnceLock};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_NOSOUND, NIIF_USER, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const WM_TRAY: u32 = WM_APP + 1;
    const ID_OPEN: usize = 1;
    const ID_ABOUT: usize = 2;
    const ID_RESET: usize = 3;
    const ID_RESTART: usize = 4;
    const ID_QUIT: usize = 5;
    const ID_MUTE: usize = 9;
    const ID_DEAFEN: usize = 10;
    const ID_VOICE_SETTINGS: usize = 11;

    static TX: OnceLock<Mutex<Sender<TrayAction>>> = OnceLock::new();
    static CTX: OnceLock<eframe::egui::Context> = OnceLock::new();
    static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
    static TASKBAR_CREATED: AtomicIsize = AtomicIsize::new(0);
    /// What another RustCord program (a second launch, the installer) sends
    /// this window to have RustCord quit as the tray menu's Quit does, with
    /// its settings saved; the answer 1 means it is quitting (versions before
    /// 0.4.41 answer 0). taskkill's polite close can't do that: it only
    /// sends the window to the tray ("Minimize RustCord to System Tray"),
    /// and once it's there it doesn't reach it at all. (The setup sends it
    /// too: apps/setup/src/lib.rs.)
    const QUIT_MESSAGE: &str = "RustCordQuit";
    const CLASS: &str = "RustCordTrayWindow";
    static QUIT: AtomicIsize = AtomicIsize::new(0);
    /// The window's extended style from before it went to the tray.
    static EX_STYLE: AtomicIsize = AtomicIsize::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn send(a: TrayAction) {
        if let Some(tx) = TX.get().and_then(|t| t.lock().ok()) {
            let _ = tx.send(a);
        }
        if let Some(ctx) = CTX.get() {
            ctx.request_repaint();
        }
    }

    /// Start the tray icon. Picks arrive on the returned channel.
    pub fn start(ctx: eframe::egui::Context) -> Option<Receiver<TrayAction>> {
        let (tx, rx) = std::sync::mpsc::channel();
        TX.set(Mutex::new(tx)).ok()?;
        let _ = CTX.set(ctx);
        std::thread::Builder::new().name("rustcord-tray".into()).spawn(|| unsafe { run() }).ok()?;
        Some(rx)
    }

    /// Other RustCords' tray windows on this desktop, with their process ids.
    fn other_tray_windows() -> Vec<(HWND, u32)> {
        let class = wide(CLASS);
        let mut found = Vec::new();
        let mut after: HWND = std::ptr::null_mut();
        loop {
            after = unsafe { FindWindowExW(std::ptr::null_mut(), after, class.as_ptr(), std::ptr::null()) };
            if after.is_null() {
                return found;
            }
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(after, &mut pid) };
            if pid != std::process::id() {
                found.push((after, pid));
            }
        }
    }

    /// Ask every other RustCord to quit, with its settings saved. How many
    /// are quitting (versions before 0.4.41 don't know the message).
    pub fn ask_others_to_quit() -> usize {
        let name = wide(QUIT_MESSAGE);
        let quit = unsafe { RegisterWindowMessageW(name.as_ptr()) };
        let mut quitting = 0;
        for (window, _) in other_tray_windows() {
            let mut answer = 0;
            unsafe { SendMessageTimeoutW(window, quit, 0, 0, SMTO_ABORTIFHUNG, 1000, &mut answer) };
            quitting += usize::from(answer == 1);
        }
        quitting
    }

    /// Whether another RustCord is still running (its tray window goes away
    /// as it quits).
    pub fn others_running() -> bool {
        !other_tray_windows().is_empty()
    }

    /// Take the icon away (before exiting, so no "ghost" icon stays behind).
    pub fn remove() {
        let h = TRAY_HWND.load(Ordering::Acquire);
        if h != 0 {
            unsafe {
                PostMessageW(h as HWND, WM_CLOSE, 0, 0);
            }
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
    }

    /// A Windows notification from the tray icon (silent: RustCord plays its
    /// own sound). Clicking it sends [`TrayAction::Notification`].
    pub fn notify(title: &str, text: &str) {
        let h = TRAY_HWND.load(Ordering::Acquire);
        if h == 0 {
            return;
        }
        unsafe {
            let mut nid = icon_data(h as HWND);
            nid.uFlags = NIF_INFO;
            nid.dwInfoFlags = NIIF_USER | NIIF_NOSOUND;
            let put = |text: &str, out: &mut [u16]| {
                let max = out.len() - 1;
                for (i, c) in text.encode_utf16().take(max).enumerate() {
                    out[i] = c;
                }
            };
            put(title, &mut nid.szInfoTitle);
            // An empty text would remove the notification instead of showing it.
            put(if text.is_empty() { " " } else { text }, &mut nid.szInfo);
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    /// Windows' "Animation effects" (Settings → Accessibility → Visual effects).
    pub fn system_animations() -> bool {
        let mut on: i32 = 1;
        unsafe {
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as *mut core::ffi::c_void, 0);
        }
        on != 0
    }

    /// A Windows contrast theme is on (Settings → Accessibility → Contrast themes).
    pub fn system_high_contrast() -> bool {
        // HIGHCONTRASTW
        #[repr(C)]
        struct HighContrast {
            size: u32,
            flags: u32,
            scheme: *mut u16,
        }
        let mut hc = HighContrast { size: std::mem::size_of::<HighContrast>() as u32, flags: 0, scheme: std::ptr::null_mut() };
        // SPI_GETHIGHCONTRAST = 0x42, HCF_HIGHCONTRASTON = 1.
        let ok = unsafe { SystemParametersInfoW(0x42, hc.size, &mut hc as *mut HighContrast as *mut core::ffi::c_void, 0) };
        ok != 0 && hc.flags & 1 != 0
    }

    /// Windows' app mode is Light (Settings → Personalisation → Colours).
    pub fn system_light_theme() -> bool {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
        let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let name = wide("AppsUseLightTheme");
        let mut value: u32 = 0;
        let mut size = 4u32;
        let ok = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut value as *mut u32 as *mut core::ffi::c_void, &mut size) };
        ok == 0 && value != 0
    }

    /// One of Discord's icons from RustCord's icon font (which fills its em
    /// box) at `n` px: coverage 0–255. Drawn as egui draws that font, with
    /// ab_glyph: Windows' own font loader turns it down.
    fn icon_coverage(glyph: char, n: usize) -> Vec<u8> {
        use ab_glyph::{point, Font, FontRef, PxScale};
        let mut out = vec![0u8; n * n];
        let Ok(font) = FontRef::try_from_slice(crate::style::DISCORD_ICONS) else { return out };
        // Its ascent is the em and its descent 0: the baseline is the bottom.
        let g = font.glyph_id(glyph).with_scale_and_position(PxScale::from(n as f32), point(0.0, n as f32));
        if let Some(outline) = font.outline_glyph(g) {
            let b = outline.px_bounds();
            outline.draw(|x, y, c| {
                let (x, y) = (b.min.x as i64 + x as i64, b.min.y as i64 + y as i64);
                if (0..n as i64).contains(&x) && (0..n as i64).contains(&y) {
                    out[y as usize * n + x as usize] = (c.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            });
        }
        out
    }

    /// Where `text` is inked when Windows draws it in Segoe UI with greyscale
    /// smoothing: an `n`×`n` grid of coverage (0–255), the ink centred, made
    /// smaller until it is at most 3/4 of `n` wide (Discord's "9+"). Regular
    /// at 16 and 20 px, where Discord's strokes are one pixel; Semibold above.
    unsafe fn text_coverage(text: &str, n: usize) -> Vec<u8> {
        use windows_sys::Win32::Graphics::Gdi::*;
        let mut out = vec![0u8; n * n];
        // Drawn on a grid twice the size, so the ink can be found and centred.
        let s = n * 2;
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = s as i32;
        info.bmiHeader.biHeight = -(s as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if dc.is_null() || dib.is_null() || bits.is_null() {
            if !dib.is_null() {
                DeleteObject(dib);
            }
            if !dc.is_null() {
                DeleteDC(dc);
            }
            return out;
        }
        let old = SelectObject(dc, dib);
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, 0x00ff_ffff);
        let face = wide("Segoe UI");
        let chars: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: the DIB section is s×s pixels of 4 bytes, alive until DeleteObject below.
        let px = std::slice::from_raw_parts_mut(bits as *mut u8, s * s * 4);
        let weight = if n < 24 { FW_NORMAL } else { FW_SEMIBOLD };
        let mut em = (n as f32 * 0.66).round() as i32;
        let ink = loop {
            px.fill(0);
            let font = CreateFontW(-em, 0, 0, 0, weight as _, 0, 0, 0, DEFAULT_CHARSET as _, OUT_DEFAULT_PRECIS as _, CLIP_DEFAULT_PRECIS as _, ANTIALIASED_QUALITY as _, DEFAULT_PITCH as _, face.as_ptr());
            let prev = SelectObject(dc, font);
            TextOutW(dc, (n / 4) as i32, (n / 4) as i32, chars.as_ptr(), chars.len() as i32);
            GdiFlush();
            SelectObject(dc, prev);
            DeleteObject(font);
            // White text on black: the green channel is the coverage.
            let (mut x0, mut y0, mut x1, mut y1) = (s, s, 0, 0);
            for y in 0..s {
                for x in 0..s {
                    if px[(y * s + x) * 4 + 1] > 0 {
                        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                    }
                }
            }
            if x1 < x0 {
                break None;
            }
            if (x1 - x0 + 1) * 4 <= n * 3 || em <= 6 {
                break Some((x0, y0, (x1 - x0 + 1).min(n), (y1 - y0 + 1).min(n)));
            }
            em -= 1;
        };
        if let Some((x0, y0, w, h)) = ink {
            let (ox, oy) = ((n - w).div_ceil(2), (n - h).div_ceil(2));
            for y in 0..h {
                for x in 0..w {
                    out[(oy + y) * n + ox + x] = px[((y0 + y) * s + x0 + x) * 4 + 1];
                }
            }
        }
        SelectObject(dc, old);
        DeleteObject(dib);
        DeleteDC(dc);
        out
    }

    /// The badge as Discord's taskbar badge: a coral circle 7/8 of the icon
    /// with the count ("9+" past nine) or a dot in it, drawn at the size the
    /// taskbar shows it (16 px at 100 %), so it isn't shrunk and blurred.
    unsafe fn badge_icon(badge: super::Badge) -> HICON {
        let n = GetSystemMetrics(SM_CXSMICON).clamp(16, 64) as usize;
        let mut cv = Canvas::new(n);
        let c = n as f32 / 2.0 - 0.5;
        cv.shape(Some([0xf3, 0x5a, 0x5a]), 1.0, circle(c, c, n as f32 * 0.4375));
        match badge {
            super::Badge::Count(k) => {
                let text = if k > 9 { "9+".to_string() } else { k.max(1).to_string() };
                cv.ink(&text_coverage(&text, n), [255, 255, 255]);
            }
            _ => cv.shape(Some([255, 255, 255]), 1.0, circle(c, c, n as f32 * 0.1875)),
        }
        cv.icon()
    }

    /// How far (x, y) is outside a circle; negative inside.
    fn circle(cx: f32, cy: f32, r: f32) -> impl Fn(f32, f32) -> f32 {
        move |x, y| ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r
    }

    /// A small icon being drawn, in premultiplied BGRA (what a 32-bit icon wants).
    struct Canvas {
        n: usize,
        px: Vec<u8>,
    }

    impl Canvas {
        fn new(n: usize) -> Self {
            Canvas { n, px: vec![0; n * n * 4] }
        }

        /// Lay `color` over pixel (x, y) at opacity `a`.
        fn put(&mut self, x: usize, y: usize, [r, g, b]: [u8; 3], a: f32) {
            let i = (y * self.n + x) * 4;
            let a = a.clamp(0.0, 1.0);
            let old = self.px[i + 3] as f32 / 255.0;
            let out = a + old * (1.0 - a);
            if out <= 0.0 {
                return;
            }
            for (k, c) in [b, g, r].into_iter().enumerate() {
                let prev = self.px[i + k] as f32;
                self.px[i + k] = (c as f32 * a + prev * (1.0 - a)).round() as u8;
            }
            self.px[i + 3] = (out * 255.0).round() as u8;
        }

        /// Paint `color` at `alpha` (or, with None, cut the icon away) wherever
        /// `outside(x, y)`, a shape's distance (negative inside), is under half
        /// a pixel: smooth edges.
        fn shape(&mut self, color: Option<[u8; 3]>, alpha: f32, outside: impl Fn(f32, f32) -> f32) {
            for y in 0..self.n {
                for x in 0..self.n {
                    let a = (0.5 - outside(x as f32, y as f32)).clamp(0.0, 1.0) * alpha;
                    if a <= 0.0 {
                        continue;
                    }
                    match color {
                        Some(c) => self.put(x, y, c, a),
                        None => {
                            let i = (y * self.n + x) * 4;
                            for v in &mut self.px[i..i + 4] {
                                *v = (*v as f32 * (1.0 - a)).round() as u8;
                            }
                        }
                    }
                }
            }
        }

        /// Coverage (0–255 a pixel, row by row) inked in `color`.
        fn ink(&mut self, coverage: &[u8], color: [u8; 3]) {
            for (i, &v) in coverage.iter().enumerate() {
                if v > 0 {
                    self.put(i % self.n, i / self.n, color, v as f32 / 255.0);
                }
            }
        }

        unsafe fn icon(&self) -> HICON {
            use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
            let n = self.n as i32;
            let color = CreateBitmap(n, n, 1, 32, self.px.as_ptr() as *const core::ffi::c_void);
            // A 1-bit bitmap's rows are padded to 16 bits.
            let mask_bits = vec![0u8; self.n.div_ceil(16) * 2 * self.n];
            let mask = CreateBitmap(n, n, 1, 1, mask_bits.as_ptr() as *const core::ffi::c_void);
            let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
            let icon = CreateIconIndirect(&info);
            DeleteObject(color as _);
            DeleteObject(mask as _);
            icon
        }
    }

    /// The exe's icon (rustcord.rc: resource 1) at `n` px.
    unsafe fn exe_icon(n: usize) -> HICON {
        LoadImageW(GetModuleHandleW(std::ptr::null()), std::ptr::without_provenance(1), IMAGE_ICON, n as i32, n as i32, LR_DEFAULTCOLOR) as HICON
    }

    /// The exe's icon as `n`×`n` straight BGRA, None if it can't be read.
    unsafe fn exe_icon_pixels(n: usize) -> Option<Vec<u8>> {
        use windows_sys::Win32::Graphics::Gdi::{DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
        let icon = exe_icon(n);
        if icon.is_null() {
            return None;
        }
        let mut ii: ICONINFO = std::mem::zeroed();
        let ok = GetIconInfo(icon, &mut ii) != 0;
        DestroyIcon(icon);
        if !ok {
            return None;
        }
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = n as i32;
        info.bmiHeader.biHeight = -(n as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut px = vec![0u8; n * n * 4];
        let dc = GetDC(std::ptr::null_mut());
        let rows = GetDIBits(dc, ii.hbmColor, 0, n as u32, px.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS);
        ReleaseDC(std::ptr::null_mut(), dc);
        DeleteObject(ii.hbmColor as _);
        DeleteObject(ii.hbmMask as _);
        (rows == n as i32).then_some(px)
    }

    /// Discord's red, of its tray's unread dot and slashes.
    const TRAY_RED: [u8; 3] = [0xf0, 0x47, 0x47];

    /// RustCord's tray icon in Discord's other states, drawn at `n` px: its
    /// red dot on RustCord's icon for unread messages, its green circle in a
    /// call (solid while you speak), and its slashed mic and headphones.
    unsafe fn drawn_tray_icon(state: super::TrayIcon, n: usize) -> HICON {
        tray_canvas(state, n).icon()
    }

    unsafe fn tray_canvas(state: super::TrayIcon, n: usize) -> Canvas {
        use super::TrayIcon::*;
        let mut cv = Canvas::new(n);
        let f = n as f32;
        let c = f / 2.0 - 0.5;
        match state {
            Normal | Unread => {
                if let Some(logo) = exe_icon_pixels(n) {
                    for (i, p) in logo.as_chunks::<4>().0.iter().enumerate() {
                        cv.put(i % n, i / n, [p[2], p[1], p[0]], p[3] as f32 / 255.0);
                    }
                }
                if state == Unread {
                    // Top right, cut out of the icon.
                    let (x, y, r) = (f * 0.78, f * 0.19, f * 0.17);
                    cv.shape(None, 1.0, circle(x, y, r + f * 0.07));
                    cv.shape(Some(TRAY_RED), 1.0, circle(x, y, r));
                }
            }
            Connected | Speaking => {
                let r = f * 0.4375;
                let shine = if state == Speaking {
                    cv.shape(Some([0x43, 0xb5, 0x81]), 1.0, circle(c, c, r));
                    ([0xb3, 0xe1, 0xcc], 1.0)
                } else {
                    // A dark green ring round a see-through green.
                    let inner = r - f * 0.06;
                    cv.shape(Some([0x2e, 0x7c, 0x58]), 0.95, circle(c, c, r));
                    cv.shape(None, 1.0, circle(c, c, inner));
                    cv.shape(Some([0x44, 0xb4, 0x82]), 0.4, circle(c, c, inner));
                    ([0xca, 0xea, 0xdb], 0.7)
                };
                // The shine: a thin quarter ring, up and to the left.
                let (ring, half) = (f * 0.2, f * 0.025);
                cv.shape(Some(shine.0), shine.1, move |x, y| if x > c + 0.5 || y > c + 0.5 { f32::MAX } else { (((x - c).powi(2) + (y - c).powi(2)).sqrt() - ring).abs() - half });
            }
            Muted | Deafened => {
                // Discord's mic and headphones (U+E720, U+E7F6 in RustCord's icon font).
                cv.ink(&icon_coverage(if state == Muted { '\u{E720}' } else { '\u{E7F6}' }, n), [255, 255, 255]);
                // The slash, top left to bottom right, cut into the icon.
                let (a, b) = (f * 0.1, f * 0.88);
                let along = move |x: f32, y: f32| {
                    let t = (((x - a) + (y - a)) / (2.0 * (b - a))).clamp(0.0, 1.0);
                    let p = a + t * (b - a);
                    ((x - p).powi(2) + (y - p).powi(2)).sqrt()
                };
                let half = f * 0.045;
                cv.shape(None, 1.0, move |x, y| along(x, y) - half - f * 0.06);
                cv.shape(Some(TRAY_RED), 1.0, move |x, y| along(x, y) - half);
            }
        }
        cv
    }

    /// The tray icons made so far, one per [`super::TrayIcon`], and the one shown.
    static TRAY_ICONS: [AtomicIsize; 6] = [const { AtomicIsize::new(0) }; 6];
    static TRAY_STATE: AtomicIsize = AtomicIsize::new(0);

    unsafe fn tray_icon(state: super::TrayIcon) -> HICON {
        let slot = &TRAY_ICONS[state as usize];
        let made = slot.load(Ordering::Acquire);
        if made != 0 {
            return made as HICON;
        }
        let n = GetSystemMetrics(SM_CXSMICON).clamp(16, 64) as usize;
        let icon = if state == super::TrayIcon::Normal { exe_icon(n) } else { drawn_tray_icon(state, n) };
        slot.store(icon as isize, Ordering::Release);
        icon
    }

    /// The call the menu shows, as bits: 1 in a call, 2 muted, 4 deafened,
    /// 8 server muted, 16 server deafened.
    static CALL_MENU: AtomicIsize = AtomicIsize::new(0);

    /// What the tray menu's call items show: None out of a call.
    pub fn set_call_menu(call: Option<super::CallMenu>) {
        let bits = call.map_or(0, |c| 1 | (c.muted as isize) << 1 | (c.deafened as isize) << 2 | (c.server_muted as isize) << 3 | (c.server_deafened as isize) << 4);
        CALL_MENU.store(bits, Ordering::Release);
    }

    /// Show `state` in the notification area, as Discord's tray icon does.
    pub fn set_tray_icon(state: super::TrayIcon) {
        TRAY_STATE.store(state as isize, Ordering::Release);
        let h = TRAY_HWND.load(Ordering::Acquire);
        if h == 0 {
            return;
        }
        unsafe {
            let mut nid = icon_data(h as HWND);
            nid.uFlags = NIF_ICON;
            nid.hIcon = tray_icon(state);
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    #[cfg(test)]
    mod badge_tests {
        #[test]
        fn call_menu_keeps_how_you_are() {
            use std::sync::atomic::Ordering;
            super::set_call_menu(Some(crate::tray::CallMenu { muted: true, deafened: false, server_muted: false, server_deafened: true }));
            assert_eq!(super::CALL_MENU.load(Ordering::Acquire), 1 | 2 | 16);
            super::set_call_menu(None);
            assert_eq!(super::CALL_MENU.load(Ordering::Acquire), 0);
        }

        #[test]
        fn tray_icons_are_drawn() {
            use crate::tray::TrayIcon::*;
            for n in [16usize, 24] {
                for glyph in ['\u{E720}', '\u{E7F6}'] {
                    let cov = super::icon_coverage(glyph, n);
                    assert!(cov.iter().filter(|&&v| v > 160).count() > n, "{glyph:?} at {n} px is barely inked");
                }
                for state in [Unread, Connected, Speaking, Muted, Deafened] {
                    // SAFETY: GDI calls on objects made here; the icon is destroyed again.
                    unsafe {
                        let cv = super::tray_canvas(state, n);
                        assert!(cv.px.chunks_exact(4).filter(|p| p[3] > 200).count() > n, "{state:?} at {n} px is nearly empty");
                        let icon = cv.icon();
                        assert!(!icon.is_null(), "{state:?} at {n} px");
                        super::DestroyIcon(icon);
                    }
                }
            }
        }

        #[test]
        fn badge_numbers_are_inked_inside_the_circle() {
            for n in [16usize, 24, 32] {
                for text in ["1", "3", "8", "9+"] {
                    // SAFETY: GDI calls on objects the function makes and frees itself.
                    let cov = unsafe { super::text_coverage(text, n) };
                    assert!(cov.iter().any(|&v| v > 160), "{text} at {n} px has no ink");
                    let c = n as f32 / 2.0 - 0.5;
                    for (i, &v) in cov.iter().enumerate() {
                        let d = (((i % n) as f32 - c).powi(2) + ((i / n) as f32 - c).powi(2)).sqrt();
                        assert!(v == 0 || d < n as f32 * 0.4375, "{text} at {n} px inks outside the circle");
                    }
                }
            }
        }
    }

    /// Put the badge on RustCord's taskbar button (call from the UI thread).
    pub fn set_badge(hwnd: isize, badge: super::Badge) {
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
        use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
        thread_local! {
            static TASKBAR: Option<ITaskbarList3> = unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok() };
        }
        TASKBAR.with(|tb| {
            let Some(tb) = tb else { return };
            unsafe {
                let h = windows::Win32::Foundation::HWND(hwnd as *mut core::ffi::c_void);
                if badge == super::Badge::None {
                    let _ = tb.SetOverlayIcon(h, windows::Win32::UI::WindowsAndMessaging::HICON::default(), windows::core::PCWSTR::null());
                    return;
                }
                let icon = badge_icon(badge);
                if icon.is_null() {
                    return;
                }
                let text = wide("Unread messages");
                let _ = tb.SetOverlayIcon(h, windows::Win32::UI::WindowsAndMessaging::HICON(icon as *mut core::ffi::c_void), windows::core::PCWSTR(text.as_ptr()));
                DestroyIcon(icon);
            }
        });
    }

    /// Is `hwnd` (or a window it owns, like a menu) the one the user is
    /// using? Windows' own answer; None when there is no foreground window
    /// (switching, the lock screen), when nothing can be said.
    pub fn is_foreground(hwnd: isize) -> Option<bool> {
        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null() {
                return None;
            }
            Some(fg as isize == hwnd || GetAncestor(fg, GA_ROOTOWNER) as isize == hwnd)
        }
    }

    /// Give `hwnd` the keyboard back if a child window (an embedded player's
    /// WebView2) has it. Only while RustCord is the foreground window.
    pub fn take_keyboard_focus(hwnd: isize) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
        unsafe {
            let f = GetFocus();
            if f as isize != hwnd {
                SetFocus(hwnd as HWND);
            }
        }
    }

    /// "Minimize RustCord to System Tray": the window leaves the taskbar and
    /// Alt+Tab (it becomes a tool window) and is minimized. It isn't hidden:
    /// Windows sends a hidden window no paint messages, and RustCord's frames
    /// run on those, so it would stop handling anything (its connection, the
    /// tray's own menu) until it came back. The taskbar only looks at the
    /// style when a window is shown, hence hiding it for that moment.
    pub fn to_tray(hwnd: isize) {
        unsafe {
            let h = hwnd as HWND;
            let maximized = IsZoomed(h) != 0;
            let ex = GetWindowLongW(h, GWL_EXSTYLE);
            EX_STYLE.store(ex as isize, Ordering::Relaxed);
            ShowWindow(h, SW_HIDE);
            SetWindowLongW(h, GWL_EXSTYLE, (ex | WS_EX_TOOLWINDOW as i32) & !(WS_EX_APPWINDOW as i32));
            // Minimized off the screen, where Windows keeps minimized windows
            // that are on the taskbar: one that isn't would otherwise sit as
            // a small bar above the taskbar.
            let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
            wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
            if GetWindowPlacement(h, &mut wp) == 0 {
                ShowWindow(h, SW_SHOWMINNOACTIVE);
                return;
            }
            wp.showCmd = SW_SHOWMINNOACTIVE as u32;
            wp.flags = WPF_SETMINPOSITION | if maximized { WPF_RESTORETOMAXIMIZED } else { 0 };
            wp.ptMinPosition = POINT { x: -32000, y: -32000 };
            SetWindowPlacement(h, &wp);
        }
    }

    /// Back from the tray: on the taskbar again, as it was (maximized or not).
    pub fn from_tray(hwnd: isize) {
        unsafe {
            let h = hwnd as HWND;
            ShowWindow(h, SW_HIDE);
            SetWindowLongW(h, GWL_EXSTYLE, EX_STYLE.load(Ordering::Relaxed) as i32);
            ShowWindow(h, SW_RESTORE);
        }
    }

    /// Windows 11 rounds a frameless window's corners only when asked.
    pub fn round_corners(hwnd: isize) {
        use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
        let pref = DWMWCP_ROUND;
        unsafe {
            DwmSetWindowAttribute(hwnd as HWND, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &pref as *const _ as *const core::ffi::c_void, std::mem::size_of_val(&pref) as u32);
        }
    }

    /// The window's taskbar / Alt+Tab (big) and title (small) icons, taken
    /// from the exe's own icon at exactly the sizes Windows asks for: the
    /// one eframe sets is a single 256 px image Windows scales down roughly.
    pub fn set_window_icons(hwnd: isize) {
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            for (kind, cx, cy) in [(ICON_BIG, SM_CXICON, SM_CYICON), (ICON_SMALL, SM_CXSMICON, SM_CYSMICON)] {
                let icon = LoadImageW(hinst, 1 as *const u16, IMAGE_ICON, GetSystemMetrics(cx), GetSystemMetrics(cy), LR_DEFAULTCOLOR);
                if !icon.is_null() {
                    SendMessageW(hwnd as HWND, WM_SETICON, kind as WPARAM, icon as LPARAM);
                }
            }
        }
    }

    unsafe fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid
    }

    unsafe fn add_icon(hwnd: HWND) {
        // (Also after Explorer restarts: the state shown before comes back.)
        let state = super::TrayIcon::ALL[TRAY_STATE.load(Ordering::Acquire) as usize];
        let mut nid = icon_data(hwnd);
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = tray_icon(state);
        let tip = wide("RustCord");
        for (i, c) in tip.iter().take(nid.szTip.len() - 1).enumerate() {
            nid.szTip[i] = *c;
        }
        Shell_NotifyIconW(NIM_ADD, &nid);
    }

    /// Discord's call items, in a call only, between separators: Mute and
    /// Deafen ticked as you are (greyed while a moderator has you muted or
    /// deafened), then Voice Settings.
    unsafe fn add_call_items(menu: HMENU) {
        let call = CALL_MENU.load(Ordering::Acquire);
        if call & 1 == 0 {
            return;
        }
        let add = |flags, id: usize, label: &str| {
            let w = wide(label);
            AppendMenuW(menu, flags, id, w.as_ptr());
        };
        let ticked = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        if call & 8 != 0 {
            add(MF_STRING | MF_GRAYED | MF_CHECKED, ID_MUTE, "Server Muted");
        } else {
            add(MF_STRING | ticked(call & 2 != 0), ID_MUTE, "Mute");
        }
        if call & 16 != 0 {
            add(MF_STRING | MF_GRAYED | MF_CHECKED, ID_DEAFEN, "Server Deafened");
        } else {
            add(MF_STRING | ticked(call & 4 != 0), ID_DEAFEN, "Deafen");
        }
        add(MF_STRING, ID_VOICE_SETTINGS, "Voice Settings");
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    }

    unsafe fn show_menu(hwnd: HWND) {
        let menu = CreatePopupMenu();
        let items: [(usize, &str); 5] = [(ID_OPEN, "Open"), (ID_ABOUT, "About"), (ID_RESET, "Reset RustCord"), (ID_RESTART, "Restart"), (ID_QUIT, "Quit")];
        for (id, label) in items {
            if id == ID_ABOUT {
                add_call_items(menu);
            }
            if id == ID_RESTART {
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            }
            let w = wide(label);
            AppendMenuW(menu, MF_STRING, id, w.as_ptr());
        }
        SetMenuDefaultItem(menu, ID_OPEN as u32, 0);
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        // Without this the menu doesn't close when you click elsewhere.
        SetForegroundWindow(hwnd);
        TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, std::ptr::null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_TRAY => {
                match (lparam & 0xffff) as u32 {
                    WM_LBUTTONUP => send(TrayAction::Open),
                    WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                    // NIN_BALLOONUSERCLICK: RustCord's notification was clicked.
                    0x0405 => send(TrayAction::Notification),
                    _ => {}
                }
                0
            }
            WM_COMMAND => {
                match wparam & 0xffff {
                    ID_OPEN => send(TrayAction::Open),
                    ID_ABOUT => send(TrayAction::About),
                    ID_MUTE => send(TrayAction::ToggleMute),
                    ID_DEAFEN => send(TrayAction::ToggleDeafen),
                    ID_VOICE_SETTINGS => send(TrayAction::VoiceSettings),
                    ID_RESET => {
                        let text = wide("Reset RustCord?\n\nThis logs you out, clears RustCord's cache and resets all of its settings. RustCord restarts afterwards.");
                        let title = wide("Reset RustCord");
                        if MessageBoxW(hwnd, text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONWARNING | MB_SETFOREGROUND) == IDYES {
                            send(TrayAction::Reset);
                        }
                    }
                    ID_RESTART => send(TrayAction::Restart),
                    ID_QUIT => send(TrayAction::Quit),
                    _ => {}
                }
                0
            }
            WM_CLOSE => {
                let nid = icon_data(hwnd);
                Shell_NotifyIconW(NIM_DELETE, &nid);
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            m if m != 0 && m as isize == QUIT.load(Ordering::Relaxed) => {
                send(TrayAction::Quit);
                1
            }
            // Explorer restarted: the icon has to be added again.
            m if m != 0 && m as isize == TASKBAR_CREATED.load(Ordering::Relaxed) => {
                add_icon(hwnd);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    /// Dark context menus, like Discord's: Windows themes a process's popup
    /// menus dark only when it opts in through uxtheme's SetPreferredAppMode
    /// (ordinal 135, Windows 10 1903+; "ForceDark" = 2) and AllowDarkModeForWindow
    /// (133) on the menu's owner; FlushMenuThemes (136) applies it. Only
    /// exported by ordinal, so looked up at run time; older Windows keeps
    /// light menus.
    unsafe fn dark_menus(hwnd: HWND) {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        let name = wide("uxtheme.dll");
        let ux = LoadLibraryW(name.as_ptr());
        if ux.is_null() {
            return;
        }
        let ordinal = |n: usize| GetProcAddress(ux, n as *const u8);
        if let Some(f) = ordinal(135) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set_mode(2);
        }
        if let Some(f) = ordinal(133) {
            let allow: unsafe extern "system" fn(HWND, i32) -> i32 = std::mem::transmute(f);
            allow(hwnd, 1);
        }
        if let Some(f) = ordinal(136) {
            let flush: unsafe extern "system" fn() = std::mem::transmute(f);
            flush();
        }
    }

    unsafe fn run() {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide(CLASS);
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&wc);
        let title = wide("RustCord tray");
        let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), WS_OVERLAPPED, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null());
        if hwnd.is_null() {
            log::warn!("tray: couldn't create the tray window");
            return;
        }
        TRAY_HWND.store(hwnd as isize, Ordering::Release);
        dark_menus(hwnd);
        let tc = wide("TaskbarCreated");
        TASKBAR_CREATED.store(RegisterWindowMessageW(tc.as_ptr()) as isize, Ordering::Relaxed);
        let quit = wide(QUIT_MESSAGE);
        QUIT.store(RegisterWindowMessageW(quit.as_ptr()) as isize, Ordering::Relaxed);
        add_icon(hwnd);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        TRAY_HWND.store(0, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::TrayIcon::{self, *};

    #[test]
    fn tray_icon_follows_discords_order() {
        // (in a call, deafened, muted, speaking, unread)
        assert_eq!(TrayIcon::pick(true, true, true, true, true), Deafened);
        assert_eq!(TrayIcon::pick(true, false, true, true, true), Muted);
        assert_eq!(TrayIcon::pick(true, false, false, true, true), Speaking);
        assert_eq!(TrayIcon::pick(true, false, false, false, true), Connected);
        // Out of a call, mute and deafen don't show: only unread does.
        assert_eq!(TrayIcon::pick(false, true, true, false, true), Unread);
        assert_eq!(TrayIcon::pick(false, true, true, false, false), Normal);
    }
}
