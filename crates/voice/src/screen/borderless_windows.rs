// RustCord's own (MIT OR Apache-2.0, like the rest of this crate). See crates/voice/NOTICE.md.
//! One window without the yellow border that Windows 10 draws around whatever Windows Graphics
//! Capture records, and that nothing turns off there (#208).
//!
//! What is recorded is the window's live preview, as the taskbar shows it (a DWM thumbnail). It
//! fills a window of RustCord's own that lies off every screen, and the border goes around that
//! one. The preview is the shared window alone, whatever lies over it, and costs no more than
//! recording the window itself.
//!
//! Windows 10 records only windows that Alt + Tab lists, and doesn't know the size of one that is
//! on no screen. So RustCord's starts as a normal window, under all others and with one pixel on
//! a screen. As soon as it is recorded it leaves the screen, Alt + Tab and the taskbar: the
//! recording goes on.
//!
//! Where that brings nothing, the window itself is recorded, border and all: only whoever shares
//! it sees that. Where Windows Graphics Capture doesn't answer (#750) or doesn't take the window,
//! the window is asked to draw itself (`PrintWindow`), which costs several times as much.
//!
//! (Chrome cuts a window out of its screen's picture while nothing lies over it. That is cheap
//! as well, but what else is on the screen can get into it: a notification that closes the
//! moment it is looked for, or what shines through the window.)
//!
//! A whole screen can be copied from the desktop, where the graphics card is too old for either
//! of Windows' captures (#727).
#![allow(unsafe_code)]

use super::{
    DENIED, Flags, RawFrame, Recording, frame_bytes, fullscreen::Freshness, start_item, within,
};
use std::{
    sync::{
        Arc, Once,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::{
            Dwm::{
                DWM_THUMBNAIL_PROPERTIES, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE,
                DWM_TNP_VISIBLE, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
                DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
                DwmUpdateThumbnailProperties,
            },
            Gdi::{
                BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BLACK_BRUSH, BitBlt,
                CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
                GdiFlush, GetCurrentObject, GetDC, GetMonitorInfoW, GetObjectW, GetStockObject,
                GetWindowDC, HBITMAP, HBRUSH, HDC, HGDIOBJ, HMONITOR, MONITOR_DEFAULTTONEAREST,
                MONITORINFO, MonitorFromWindow, OBJ_BITMAP, ReleaseDC, SRCCOPY, SelectObject,
            },
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
                MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
            },
            Shell::{ITaskbarList, TaskbarList},
            WindowsAndMessaging::{
                CS_GLOBALCLASS, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
                GWLP_USERDATA, GetMessageW, GetWindowDisplayAffinity, GetWindowLongPtrW,
                GetWindowRect, HWND_BOTTOM, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible,
                MSG, PostQuitMessage, RegisterClassW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
                SWP_SHOWWINDOW, SetTimer, SetWindowLongPtrW, SetWindowPos, WINDOWPOS, WM_CLOSE,
                WM_DESTROY, WM_TIMER, WM_WINDOWPOSCHANGING, WNDCLASSW, WS_EX_APPWINDOW,
                WS_EX_NOACTIVATE, WS_POPUP,
            },
        },
    },
    core::{PCWSTR, w},
};
use windows_capture::{monitor::Monitor, window::Window};

/// The longest pause between two looks at a window that shows nothing new.
const PAUSE: Duration = Duration::from_millis(100);
/// How often the preview is made as large as the window is.
const FIT_EVERY_MS: u32 = 30;
/// How long the first picture may take.
const FIRST_WAIT: Duration = Duration::from_secs(1);
/// How long starting may take altogether: Windows Graphics Capture's answer
/// ([`super::ANSWER_WAIT`]), the first picture, and a look at the window if there is none.
const START_WAIT: Duration = Duration::from_secs(8);
/// How long a thread is waited for that is to end.
const END_WAIT: Duration = Duration::from_secs(2);
/// Where the preview's window lies once it is recorded: off every screen there can be.
const FAR_AWAY: i32 = -30_000;
/// So many previews in a row that were no good, and they aren't tried any more.
const MOST_IN_VAIN: u32 = 2;
/// `PrintWindow` also for what Direct3D draws (Windows 8.1 and later).
const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

/// How many previews in a row were no good.
static IN_VAIN: AtomicU32 = AtomicU32::new(0);

/// How a window is shared.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Way {
    /// By its preview, recorded by Windows Graphics Capture.
    Preview,
    /// As it draws itself.
    Drawn,
}

/// A window being shared on a thread of its own; dropping it ends the thread.
pub(super) struct Borderless {
    quit: Arc<AtomicBool>,
    /// Closed once the thread has ended.
    ended: Option<Receiver<()>>,
}

impl Drop for Borderless {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Release);
        // (A window that hangs can keep the thread for as long as it is asked to draw: it is
        // left behind, and ends after that.)
        if let Some(ended) = &self.ended {
            let _ = ended.recv_timeout(END_WAIT);
        }
    }
}

/// Shares `window` into `flags`' frames, or says why that can't be done.
pub(super) fn start(
    window: HWND,
    mut flags: Flags,
    way: Way,
    cancel: &AtomicBool,
) -> Result<Borderless, &'static str> {
    if protected(window) {
        return Err("it keeps itself out of recordings");
    }
    if way == Way::Preview && IN_VAIN.load(Ordering::Relaxed) >= MOST_IN_VAIN {
        return Err("previews are no good on this PC");
    }
    let freshness = flags
        .freshness
        .get_or_insert_with(|| Arc::new(Freshness::new()))
        .clone();
    // (As a number: the handle only names the window, and the thread must be sendable.)
    let window = window.0 as usize;
    on_a_thread(cancel, move |quit, opened| {
        let share = Share {
            window: HWND(window as *mut _),
            flags,
            freshness,
            quit,
            opened: Some(opened),
        };
        share.run(way);
    })
}

/// Shares a whole screen into `flags`' frames, copied from the desktop.
pub(super) fn start_screen(
    monitor: Monitor,
    flags: Flags,
    cancel: &AtomicBool,
) -> Result<Borderless, &'static str> {
    let monitor = monitor.as_raw_hmonitor() as usize;
    on_a_thread(cancel, move |quit, opened| {
        copy_screen(HMONITOR(monitor as *mut _), flags, &quit, &opened);
    })
}

/// Told once whether there is a first picture.
type Opened = SyncSender<Result<(), &'static str>>;

fn on_a_thread(
    cancel: &AtomicBool,
    work: impl FnOnce(Arc<AtomicBool>, Opened) + Send + 'static,
) -> Result<Borderless, &'static str> {
    let quit = Arc::new(AtomicBool::new(false));
    let (done, ended) = sync_channel(0);
    let (opened, outcome) = sync_channel(1);
    let thread_quit = quit.clone();
    std::thread::Builder::new()
        .name("rustcord-window-picture".into())
        .spawn(move || {
            let _done: SyncSender<()> = done;
            physical_pixels();
            work(thread_quit, opened);
        })
        .map_err(|_| "no thread could be started")?;
    let mut share = Borderless {
        quit,
        ended: Some(ended),
    };
    let asked = Instant::now();
    loop {
        match outcome.recv_timeout(PAUSE / 2) {
            Ok(opened) => return opened.map(|()| share),
            Err(RecvTimeoutError::Disconnected) => return Err("it is gone"),
            Err(RecvTimeoutError::Timeout)
                if asked.elapsed() < START_WAIT && !cancel.load(Ordering::Acquire) => {}
            Err(RecvTimeoutError::Timeout) => {
                // It may hang with the window: nobody waits for it.
                share.ended = None;
                return Err("it isn't responding");
            }
        }
    }
}

/// One picture of a window into `flags`' frames, as it draws itself. Whether it did.
pub(super) fn still(window: HWND, mut flags: Flags) -> bool {
    let window = window.0 as usize;
    let work = move || {
        physical_pixels();
        let window = HWND(window as *mut _);
        let Place::Shown(frame) = look(window) else {
            return false;
        };
        let mut paper = Paper::default();
        paper
            .draw(window, frame)
            .is_some_and(|picture| picture.is_lit() && picture.hand_on(&mut flags) == Ok(true))
    };
    within(FIRST_WAIT, &AtomicBool::new(false), work, |_| ()).unwrap_or(false)
}

/// One picture of a whole screen into `flags`' frames, copied from the desktop. Whether there
/// was one.
pub(super) fn screen_still(monitor: Monitor, mut flags: Flags) -> bool {
    let monitor = monitor.as_raw_hmonitor() as usize;
    let work = move || {
        physical_pixels();
        let Some(area) = area_of(HMONITOR(monitor as *mut _)) else {
            return false;
        };
        let mut paper = Paper::default();
        paper
            .copy(area)
            .is_some_and(|picture| picture.hand_on(&mut flags) == Ok(true))
    };
    within(FIRST_WAIT, &AtomicBool::new(false), work, |_| ()).unwrap_or(false)
}

/// Copies the screen whenever a picture is due, until the share is over.
fn copy_screen(screen: HMONITOR, mut flags: Flags, quit: &AtomicBool, opened: &Opened) {
    let (mut paper, mut pace) = (Paper::default(), Pace::default());
    let (began, mut begun) = (Instant::now(), false);
    while !quit.load(Ordering::Acquire) && !flags.stop.load(Ordering::Acquire) {
        let wait = pace.wait().max(flags.due_in());
        if !wait.is_zero() {
            std::thread::sleep(wait.min(PAUSE));
            continue;
        }
        let Some(area) = area_of(screen) else {
            flags.stop.store(true, Ordering::Release);
            return;
        };
        let asked = Instant::now();
        let new = paper
            .copy(area)
            .is_some_and(|picture| pace.hand_on(&picture, &mut flags) == Ok(true));
        if new && !begun {
            begun = true;
            let _ = opened.send(Ok(()));
        } else if !begun && began.elapsed() >= FIRST_WAIT {
            let _ = opened.send(Err("the desktop can't be copied"));
            return;
        }
        pace.rest(asked, new, flags.interval);
    }
}

/// How often what has to be asked for its picture is asked.
#[derive(Default)]
struct Pace {
    /// What the last picture looked like ([`Picture::looks`]).
    looks: Option<u64>,
    pause: Duration,
    until: Option<Instant>,
}

impl Pace {
    fn wait(&self) -> Duration {
        self.until.map_or(Duration::ZERO, |until| {
            until.saturating_duration_since(Instant::now())
        })
    }

    /// Hands on a picture that is another than the last. Whether it was.
    fn hand_on(&mut self, picture: &Picture, flags: &mut Flags) -> Result<bool, &'static str> {
        let looks = picture.looks();
        if self.looks == Some(looks) || !picture.hand_on(flags)? {
            return Ok(false);
        }
        self.looks = Some(looks);
        Ok(true)
    }

    /// After a picture asked for at `asked`: as often as the share wants them, less and less
    /// often while nothing changes. Asking takes half of the time at most.
    fn rest(&mut self, asked: Instant, new: bool, interval: Duration) {
        self.pause = if new {
            interval
        } else {
            (self.pause * 2).clamp(interval, PAUSE.max(interval))
        };
        self.until = Some(asked + self.pause.max(asked.elapsed() * 2));
    }
}

/// Windows' own pixels for this thread, whatever the screens' scale is.
fn physical_pixels() {
    // SAFETY: changes only what coordinates mean on this thread.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Where the shared window is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    /// Nowhere: it is closed.
    Gone,
    /// It is minimized or hidden, or keeps itself out of recordings: there is nothing of it to
    /// be shown.
    Hidden,
    Shown(RECT),
}

fn look(window: HWND) -> Place {
    // SAFETY: a handle that is no window's any more only makes this return false.
    if !unsafe { IsWindow(Some(window)) }.as_bool() {
        return Place::Gone;
    }
    frame_of(window)
        .filter(|frame| frame.right > frame.left && frame.bottom > frame.top)
        .filter(|_| shown(window))
        .map_or(Place::Hidden, Place::Shown)
}

/// Whether there is something of the window to be shown.
fn shown(window: HWND) -> bool {
    // SAFETY: a handle that is no window's any more only makes these return false.
    let there = unsafe { IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() };
    there && !protected(window)
}

/// Whether the application keeps this window out of recordings.
fn protected(window: HWND) -> bool {
    let mut affinity = 0;
    // SAFETY: writes a u32 into the local.
    unsafe { GetWindowDisplayAffinity(window, &mut affinity) }.is_ok() && affinity != 0
}

/// The window's place on the desktop, as it is seen there.
fn frame_of(window: HWND) -> Option<RECT> {
    let mut frame = RECT::default();
    // SAFETY: writes a RECT into the local of that size.
    let known = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut frame).cast(),
            size_of::<RECT>() as u32,
        )
    };
    known
        .ok()
        .map_or_else(|| outer_of(window), |()| Some(frame))
}

/// The same with the edges around it that nobody sees: they are there to resize it by.
fn outer_of(window: HWND) -> Option<RECT> {
    let mut outer = RECT::default();
    // SAFETY: writes a RECT into the local.
    unsafe { GetWindowRect(window, &mut outer) }.ok()?;
    Some(outer)
}

/// Where in its outer rectangle a window is seen.
fn inside(frame: &RECT, outer: &RECT) -> Option<RECT> {
    let part = RECT {
        left: frame.left.max(outer.left) - outer.left,
        top: frame.top.max(outer.top) - outer.top,
        right: frame.right.min(outer.right) - outer.left,
        bottom: frame.bottom.min(outer.bottom) - outer.top,
    };
    (part.right > part.left && part.bottom > part.top).then_some(part)
}

/// Whether Windows shows the window in another size than it draws itself: its program knows
/// nothing of scaled screens.
fn enlarged(window: HWND) -> bool {
    let (mut x, mut y) = (0, 0);
    // SAFETY: writes both numbers into the locals; a stale handle only makes the calls fail.
    unsafe {
        let screen = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut x, &mut y).is_ok()
            && GetDpiForWindow(window) != x
    }
}

/// Where a screen lies on the desktop.
fn area_of(screen: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a correctly sized MONITORINFO; a stale handle only fails.
    unsafe { GetMonitorInfoW(screen, &mut info) }
        .as_bool()
        .then_some(info.rcMonitor)
}

/// Why a way to share the window has come to its end.
enum End {
    /// The share is over, or the window closed.
    Over,
    /// No pictures come that way (any more).
    Nothing(&'static str),
}

/// What the thread keeps while a window is shared.
struct Share {
    window: HWND,
    flags: Flags,
    freshness: Arc<Freshness>,
    quit: Arc<AtomicBool>,
    /// Until there was a picture, or there can't be one yet.
    opened: Option<Opened>,
}

impl Share {
    /// Shares the window until that is over.
    fn run(mut self, way: Way) {
        self.wait_until_shown();
        let end = match way {
            _ if self.over() => End::Over,
            Way::Preview => self.preview(),
            Way::Drawn => self.drawn(),
        };
        if let End::Nothing(reason) = end {
            if let Some(opened) = self.opened.take() {
                // (Whoever asked for it goes on from here.)
                let _ = opened.send(Err(reason));
                return;
            }
            // Once viewers watch, it goes on in whichever way there is.
            log::info!("Go Live: the window's preview is no good any more ({reason})");
            // (What the privacy settings forbid stays forbidden.)
            if self.itself().is_err_and(|reason| reason != DENIED) {
                self.drawn();
            }
        }
        if !self.quit.load(Ordering::Acquire) {
            self.flags.stop.store(true, Ordering::Release);
        }
    }

    fn over(&self) -> bool {
        self.quit.load(Ordering::Acquire) || self.flags.stop.load(Ordering::Acquire)
    }

    fn begun(&mut self) {
        if let Some(opened) = self.opened.take() {
            let _ = opened.send(Ok(()));
        }
    }

    /// A window that is minimized is shared from when it comes back.
    fn wait_until_shown(&mut self) {
        while !self.over() && look(self.window) == Place::Hidden {
            self.begun();
            std::thread::sleep(PAUSE);
        }
    }

    /// Has Windows Graphics Capture record the window's preview.
    fn preview(&mut self) -> End {
        let Some(preview) = Preview::open(self.window) else {
            return End::Nothing("there is none");
        };
        let (first, pictures) = sync_channel(1);
        let closed = Arc::new(AtomicBool::new(false));
        let previewed = Previewed {
            window: self.window.0 as usize,
            first,
            closed: closed.clone(),
        };
        let recording = match self.record(HWND(preview.own as *mut _), Some(previewed)) {
            Ok(recording) => recording,
            Err(reason) => return End::Nothing(reason),
        };
        preview.recorded.store(true, Ordering::Release);
        let end = match self.first_good(&pictures) {
            Ok(first) => {
                // The next ones go out without a look. (None is under way: this one has the
                // encoder's place.)
                drop(pictures);
                self.flags.pass_on(first.into_picture());
                self.begun();
                log::info!("Go Live: sharing the window by its preview");
                IN_VAIN.store(0, Ordering::Relaxed);
                self.watch(&closed)
            }
            Err(end) => end,
        };
        recording.give_up();
        // (A window that is black by itself says nothing about previews.)
        if matches!(end, End::Nothing(_)) && self.ask(|picture| picture.is_lit()) == Some(true) {
            IN_VAIN.fetch_add(1, Ordering::Relaxed);
        }
        end
    }

    /// The preview's first picture that isn't black. A black one may only mean that Windows
    /// shows nothing there.
    fn first_good(&mut self, pictures: &Receiver<First>) -> Result<First, End> {
        let (mut asked, mut nothing) = (Instant::now(), "it brings nothing");
        while asked.elapsed() < FIRST_WAIT {
            if self.over() {
                return Err(End::Over);
            }
            match look(self.window) {
                Place::Gone => return Err(End::Over),
                Place::Hidden => {
                    self.begun();
                    asked = Instant::now();
                }
                Place::Shown(_) => {}
            }
            if let Ok(first) = pictures.recv_timeout(PAUSE / 10) {
                if first
                    .picture
                    .as_ref()
                    .is_some_and(|picture| lit(&picture.data))
                {
                    return Ok(first);
                }
                nothing = "it is black";
            }
        }
        Err(End::Nothing(nothing))
    }

    /// For as long as the preview shows what the window does. (`closed`: Windows records it no
    /// more. Windows 10 does that when its desktop starts again, or the preview is hidden.)
    fn watch(&self, closed: &AtomicBool) -> End {
        let mut doubt = Doubt::new(Instant::now());
        loop {
            std::thread::sleep(PAUSE / 2);
            if self.over() {
                return End::Over;
            }
            match look(self.window) {
                Place::Gone => return End::Over,
                Place::Hidden => doubt = Doubt::new(Instant::now()),
                Place::Shown(_) if closed.load(Ordering::Acquire) => {
                    return End::Nothing("Windows has closed it");
                }
                Place::Shown(_) => {
                    let came = |since| self.freshness.arrived_since(since);
                    if doubt.grows(Instant::now(), came, || self.ask(|picture| picture.looks())) {
                        return End::Nothing("it stands still");
                    }
                }
            }
        }
    }

    /// Something about the window as it draws itself now, if it does in good time.
    fn ask<T: Send + 'static>(&self, what: fn(&Picture) -> T) -> Option<T> {
        let window = self.window.0 as usize;
        let work = move || {
            physical_pixels();
            let window = HWND(window as *mut _);
            let Place::Shown(frame) = look(window) else {
                return None;
            };
            let mut paper = Paper::default();
            paper.draw(window, frame).map(|picture| what(&picture))
        };
        within(FIRST_WAIT, &self.quit, work, |_| ())?
    }

    /// Has the window draw itself.
    fn drawn(&mut self) -> End {
        let (mut paper, mut pace) = (Paper::default(), Pace::default());
        let began = Instant::now();
        while !self.over() {
            // Nothing is asked for before it is due: if it were left out, and nothing changed
            // after it, viewers would never see it.
            let wait = pace.wait().max(self.flags.due_in());
            if !wait.is_zero() {
                std::thread::sleep(wait.min(PAUSE));
                continue;
            }
            let frame = match look(self.window) {
                Place::Gone => return End::Over,
                Place::Shown(frame) if self.opened.is_some() || !hangs(self.window) => frame,
                // (What hangs changes nothing, and asking it would take as long as it does.)
                Place::Shown(_) | Place::Hidden => {
                    self.begun();
                    std::thread::sleep(PAUSE);
                    continue;
                }
            };
            let asked = Instant::now();
            let picture = paper.draw(self.window, frame);
            // (That can have taken so long that something else shares the window by now.)
            if self.over() {
                break;
            }
            // (One that can't draw itself leaves black behind.)
            let picture = picture.filter(|picture| self.opened.is_none() || picture.is_lit());
            let mut new = false;
            if let Some(picture) = picture {
                match pace.hand_on(&picture, &mut self.flags) {
                    Ok(other) => new = other,
                    Err(_) => return End::Over,
                }
                if self.opened.is_some() {
                    log::info!("Go Live: sharing the window as it draws itself");
                    self.begun();
                }
            } else if self.opened.is_some() && began.elapsed() >= FIRST_WAIT {
                return End::Nothing("it draws nothing");
            }
            pace.rest(asked, new, self.flags.interval);
        }
        End::Over
    }

    /// Has Windows Graphics Capture record the window itself, or says why it doesn't.
    fn itself(&self) -> Result<(), &'static str> {
        let recording = self.record(self.window, None).inspect_err(|reason| {
            log::info!("Go Live: the window can't be recorded either ({reason})");
        })?;
        while !self.over() && look(self.window) != Place::Gone {
            std::thread::sleep(PAUSE);
        }
        recording.give_up();
        Ok(())
    }

    /// `window`: the shared one itself, or the one that shows its preview.
    fn record(&self, window: HWND, preview: Option<Previewed>) -> Result<Recording, &'static str> {
        let flags = Flags {
            preview,
            ..self.flags.clone()
        };
        start_item(Window::from_raw_hwnd(window.0), flags, &self.quit)
            .map_err(|refused| refused.reason("Windows Graphics Capture isn't responding"))
    }
}

/// What a session that records a window's preview has to know about it.
#[derive(Clone)]
pub(super) struct Previewed {
    window: usize,
    /// Takes its first pictures.
    first: SyncSender<First>,
    closed: Arc<AtomicBool>,
}

/// One of a preview's first pictures. It holds the encoder's place, and gives it back unless it
/// goes out.
struct First {
    picture: Option<RawFrame>,
    pending: Arc<AtomicBool>,
}

impl First {
    fn into_picture(mut self) -> RawFrame {
        self.picture.take().expect("taken only once")
    }
}

impl Drop for First {
    fn drop(&mut self) {
        if self.picture.is_some() {
            self.pending.store(false, Ordering::Release);
        }
    }
}

impl Previewed {
    /// Whether it shows the window: of one that is minimized, hidden or closed it shows
    /// something else.
    pub(super) fn shows_it(&self) -> bool {
        shown(HWND(self.window as *mut _))
    }

    /// Windows has closed the preview. (The window may well go on: [`Share::watch`].)
    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    /// Its first pictures are looked at before they go out ([`Share::first_good`]). The others
    /// come back.
    pub(super) fn first_look(
        &self,
        picture: RawFrame,
        pending: &Arc<AtomicBool>,
    ) -> Option<RawFrame> {
        let first = First {
            picture: Some(picture),
            pending: pending.clone(),
        };
        match self.first.try_send(first) {
            Err(TrySendError::Disconnected(first)) => Some(first.into_picture()),
            // (There is room for it: one at a time is under way.)
            Ok(()) | Err(TrySendError::Full(_)) => None,
        }
    }
}

/// Whether the preview has stopped showing what its window does. Windows wouldn't say so. When no
/// new pictures come, the window is asked now and then what it looks like: if it keeps changing,
/// they should have come.
struct Doubt {
    /// When this was looked at last, and how long until the next time.
    asked: Instant,
    pause: Duration,
    /// The pause while pictures come.
    calm: Duration,
    /// What the window looked like when it was asked last, since a picture came.
    looks: Option<u64>,
    /// How many times it had changed.
    missed: u32,
}

impl Doubt {
    const SOON: Duration = Duration::from_millis(300);
    /// The longest pause while pictures come, and while a window doesn't change.
    const CALM: Duration = Duration::from_millis(2400);
    const LATER: Duration = Duration::from_secs(8);
    const MOST: u32 = 2;

    fn new(now: Instant) -> Self {
        Self {
            asked: now,
            pause: Self::SOON,
            calm: Self::SOON,
            looks: None,
            missed: 0,
        }
    }

    /// `came`: whether a picture has come since then; `looks`: what the window looks like now.
    fn grows(
        &mut self,
        now: Instant,
        came: impl FnOnce(Instant) -> bool,
        looks: impl FnOnce() -> Option<u64>,
    ) -> bool {
        if now.duration_since(self.asked) < self.pause {
            return false;
        }
        let since = std::mem::replace(&mut self.asked, now);
        if came(since) {
            self.calm = (self.calm * 2).min(Self::CALM);
            self.pause = self.calm;
            (self.looks, self.missed) = (None, 0);
            return false;
        }
        let looks = looks();
        let changed = looks != self.looks;
        if changed && self.looks.is_some() && looks.is_some() {
            self.missed += 1;
        }
        self.looks = looks.or(self.looks);
        self.pause = if changed && looks.is_some() {
            Self::SOON
        } else {
            (self.pause * 2).min(Self::LATER)
        };
        self.missed >= Self::MOST
    }
}

/// A window's live preview, in a window of RustCord's own.
struct Preview {
    own: usize,
    quit: Arc<AtomicBool>,
    /// Set as soon as Windows records it.
    recorded: Arc<AtomicBool>,
    /// Closed once its thread has ended.
    ended: Receiver<()>,
}

impl Preview {
    fn open(of: HWND) -> Option<Self> {
        let of = of.0 as usize;
        let (quit, recorded) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
        let (shown, own) = sync_channel(1);
        let (done, ended) = sync_channel(0);
        let (thread_quit, thread_recorded) = (quit.clone(), recorded.clone());
        // (Whoever has a window has to look at its messages, whatever else there is to do.)
        std::thread::Builder::new()
            .name("rustcord-window-preview".into())
            .spawn(move || {
                let _done: SyncSender<()> = done;
                physical_pixels();
                if let Some(mut stage) = Stage::open(HWND(of as *mut _)) {
                    let _ = shown.send(stage.own.0 as usize);
                    stage.keep(&thread_quit, &thread_recorded);
                }
            })
            .ok()?;
        let own = own.recv().ok()?;
        Some(Self {
            own,
            quit,
            recorded,
            ended,
        })
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Release);
        // (It can take longer while Explorer hangs. Then it is left behind, and ends after that.)
        let _ = self.ended.recv_timeout(END_WAIT);
    }
}

/// The window that shows the preview, on the thread it belongs to.
struct Stage {
    of: HWND,
    own: HWND,
    thumbnail: Option<isize>,
    fit: Fit,
}

/// How large the preview is, and which part of it is shown if not all.
#[derive(Clone, Copy, Default, PartialEq)]
struct Fit {
    size: (i32, i32),
    part: Option<RECT>,
}

impl Stage {
    fn open(of: HWND) -> Option<Self> {
        // It never comes to the front by itself. Only because of `WS_EX_APPWINDOW` do the taskbar
        // and Alt + Tab list it all the same, and Windows 10 record it. Without a name it isn't
        // offered to be shared (`super::sources`).
        let ex = WS_EX_APPWINDOW | WS_EX_NOACTIVATE;
        let (class, at) = (black_window(), FAR_AWAY);
        let show = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        // SAFETY: the window is this thread's own, and destroyed on it by `drop`, which also
        // gives the thumbnail back.
        unsafe {
            let own = CreateWindowExW(
                ex, class, None, WS_POPUP, at, at, 1, 1, None, None, None, None,
            )
            .ok()?;
            let mut stage = Self {
                of,
                own,
                thumbnail: None,
                fit: Fit::default(),
            };
            stage.show()?;
            stage.fit()?;
            SetWindowPos(own, Some(HWND_BOTTOM), 0, 0, 0, 0, show).ok()?;
            Some(stage)
        }
    }

    /// Has Windows show the window's preview here, instead of what it showed before.
    fn show(&mut self) -> Option<()> {
        // SAFETY: this stage's own window, and a thumbnail that is given back once.
        unsafe {
            if let Some(before) = self.thumbnail.take() {
                let _ = DwmUnregisterThumbnail(before);
            }
            self.thumbnail = Some(DwmRegisterThumbnail(self.own, self.of).ok()?);
        }
        Some(())
    }

    /// Makes the preview as large as the window is.
    fn fit(&mut self) -> Option<()> {
        let fit = self.fitting()?;
        if fit == self.fit {
            return Some(());
        }
        if self.fit.part.is_some() && fit.part.is_none() {
            // (A part once chosen can't be taken back.)
            self.show()?;
        }
        let (width, height) = fit.size;
        let mut properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE,
            rcDestination: RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            },
            fVisible: true.into(),
            ..Default::default()
        };
        if let Some(part) = fit.part {
            properties.dwFlags |= DWM_TNP_RECTSOURCE;
            properties.rcSource = part;
        }
        // (Once it is recorded it stays away whatever is asked for here: see `black_window`.)
        let screens = Monitor::enumerate().ok()?;
        let handles = screens.iter().map(|screen| screen.as_raw_hmonitor());
        let (x, y) = first_pixel(handles.filter_map(|screen| area_of(HMONITOR(screen))))?;
        let (x, y) = (x + 1 - width, y + 1 - height);
        let (under, only) = (Some(HWND_BOTTOM), SWP_NOACTIVATE);
        // SAFETY: this stage's own window and thumbnail; the call reads the properties.
        unsafe {
            SetWindowPos(self.own, under, x, y, width, height, only).ok()?;
            DwmUpdateThumbnailProperties(self.thumbnail?, &properties).ok()?;
        }
        self.fit = fit;
        Some(())
    }

    fn fitting(&self) -> Option<Fit> {
        if enlarged(self.of) {
            // SAFETY: this stage's own thumbnail.
            let size = unsafe { DwmQueryThumbnailSourceSize(self.thumbnail?) }.ok()?;
            let size = (size.cx, size.cy);
            return Some(Fit { size, part: None });
        }
        // (Previews are counted with the edges that nobody sees.)
        let part = inside(&frame_of(self.of)?, &outer_of(self.of)?)?;
        Some(Fit {
            size: (part.right - part.left, part.bottom - part.top),
            part: Some(part),
        })
    }

    /// Looks at the window's messages, until `quit`. Once it is `recorded` it leaves, and keeps
    /// the size of the window it shows.
    fn keep(&mut self, quit: &AtomicBool, recorded: &AtomicBool) {
        let (mut message, mut away) = (MSG::default(), false);
        // SAFETY: the timer and the messages are this thread's own window's. (The timer ends
        // with it, and wakes the thread up to look at `quit`.)
        unsafe {
            if SetTimer(Some(self.own), 1, FIT_EVERY_MS, None) == 0 {
                return;
            }
            while !quit.load(Ordering::Acquire) && GetMessageW(&mut message, None, 0, 0).0 > 0 {
                // (Its size stays as it is until then: to open a recording, it is read twice.)
                if message.message == WM_TIMER && recorded.load(Ordering::Acquire) {
                    if !std::mem::replace(&mut away, true) {
                        self.leave();
                    }
                    // (A window that is minimized is as small as its title.)
                    if shown(self.of) {
                        let _ = self.fit();
                    }
                }
                DispatchMessageW(&message);
            }
        }
    }

    /// Leaves the screen, the taskbar and Alt + Tab, now that it is recorded. (If one of them
    /// can't be left, it is only seen there for as long as the share goes on.)
    fn leave(&self) {
        let only = SWP_NOSIZE | SWP_NOACTIVATE;
        // SAFETY: this stage's own window; COM ends on this thread after its only object.
        unsafe {
            SetWindowLongPtrW(self.own, GWLP_USERDATA, 1);
            let under = Some(HWND_BOTTOM);
            let _ = SetWindowPos(self.own, under, FAR_AWAY, FAR_AWAY, 0, 0, only);
            if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
                return;
            }
            let taskbar = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER);
            let _ = taskbar.and_then(|taskbar: ITaskbarList| {
                taskbar.HrInit()?;
                taskbar.DeleteTab(self.own)
            });
            CoUninitialize();
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        // SAFETY: this stage's own, each given back once, on the thread they belong to.
        unsafe {
            if let Some(thumbnail) = self.thumbnail.take() {
                let _ = DwmUnregisterThumbnail(thumbnail);
            }
            let _ = DestroyWindow(self.own);
        }
    }
}

/// The first pixel of the topmost screen (of several, the leftmost). A window that ends there has
/// no other pixel on any screen.
fn first_pixel(screens: impl Iterator<Item = RECT>) -> Option<(i32, i32)> {
    let (top, left) = screens.map(|area| (area.top, area.left)).min()?;
    Some((left, top))
}

/// The kind of window the preview is in. It is only black: viewers see that where a window is
/// see-through. And once it is recorded (`GWLP_USERDATA` isn't 0) it stays far away, whoever
/// moves it: Windows itself moves windows when screens come and go. Nobody else closes it, either.
fn black_window() -> PCWSTR {
    unsafe extern "system" fn answer(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: with `WM_WINDOWPOSCHANGING` comes a WINDOWPOS that is there to be changed.
        // Everything but a request to close goes on to Windows' own answer.
        unsafe {
            match message {
                WM_CLOSE => return LRESULT(0),
                // (So that its thread doesn't wait for messages that never come.)
                WM_DESTROY => PostQuitMessage(0),
                WM_WINDOWPOSCHANGING if GetWindowLongPtrW(window, GWLP_USERDATA) != 0 => {
                    if let Some(place) = (l.0 as *mut WINDOWPOS).as_mut() {
                        (place.x, place.y) = (FAR_AWAY, FAR_AWAY);
                    }
                }
                _ => {}
            }
            DefWindowProcW(window, message, w, l)
        }
    }
    const NAME: PCWSTR = w!("RustCordWindowPreview");
    static ONCE: Once = Once::new();
    // SAFETY: the class names a procedure that is there for as long as RustCord runs, and one of
    // Windows' own brushes.
    ONCE.call_once(|| unsafe {
        RegisterClassW(&WNDCLASSW {
            // (Found by its name alone.)
            style: CS_GLOBALCLASS,
            lpfnWndProc: Some(answer),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: NAME,
            ..Default::default()
        });
    });
    NAME
}

/// Whether the window hasn't looked at its messages for a while.
fn hangs(window: HWND) -> bool {
    // SAFETY: a stale handle only makes the call return false.
    unsafe { IsHungAppWindow(window) }.as_bool()
}

/// What the window draws itself on.
#[derive(Default)]
struct Paper(Option<Sheet>);

struct Sheet {
    dc: HDC,
    bitmap: HBITMAP,
    /// What was selected into `dc` before.
    before: HGDIOBJ,
    pixels: *const u8,
    width: usize,
    height: usize,
}

/// The window as it drew itself: BGRA rows that lie `stride` bytes apart.
struct Picture<'a> {
    pixels: &'a [u8],
    stride: usize,
    width: u32,
    height: u32,
}

impl Paper {
    /// Has the window draw itself. (One that can't may leave it black.)
    fn draw(&mut self, window: HWND, frame: RECT) -> Option<Picture<'_>> {
        let outer = outer_of(window)?;
        // It isn't asked while it hangs: the answer could take just as long.
        if hangs(window) {
            return None;
        }
        let size = (outer.right - outer.left, outer.bottom - outer.top);
        let part = drawn_part(&frame, &outer, surface_size(window).unwrap_or(size))?;
        frame_bytes(part.width, part.height).ok()?;
        let sheet = self.sheet(size)?;
        // SAFETY: the sheet's device context has its bitmap selected, which is as large as the
        // window. Whatever the window draws is there once the calls so far are through.
        unsafe {
            PrintWindow(window, sheet.dc, PW_RENDERFULLCONTENT)
                .ok()
                .ok()?;
            let _ = GdiFlush();
        }
        sheet.picture(&part)
    }

    /// Copies this part of the desktop, as it is on the screens.
    fn copy(&mut self, area: RECT) -> Option<Picture<'_>> {
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let part = Part {
            left: 0,
            top: 0,
            width: u32::try_from(width).ok()?,
            height: u32::try_from(height).ok()?,
        };
        frame_bytes(part.width, part.height).ok()?;
        let sheet = self.sheet((width, height))?;
        // SAFETY: the sheet's bitmap is as large as the part; the desktop's device context is
        // released again.
        unsafe {
            let desktop = GetDC(None);
            let copied = BitBlt(
                sheet.dc,
                0,
                0,
                width,
                height,
                Some(desktop),
                area.left,
                area.top,
                SRCCOPY,
            );
            ReleaseDC(None, desktop);
            copied.ok()?;
            let _ = GdiFlush();
        }
        sheet.picture(&part)
    }

    /// Paper of this size.
    fn sheet(&mut self, (width, height): (i32, i32)) -> Option<&Sheet> {
        let size = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
        if self
            .0
            .as_ref()
            .is_none_or(|sheet| (sheet.width, sheet.height) != size)
        {
            self.0 = None;
            self.0 = Sheet::new(size);
        }
        self.0.as_ref()
    }
}

impl Sheet {
    fn new((width, height): (usize, usize)) -> Option<Self> {
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            // Negative: the rows from the top down.
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let info = BITMAPINFO {
            bmiHeader: header,
            ..Default::default()
        };
        // SAFETY: what is created here is released here on failure, else by `drop`.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let mut pixels = std::ptr::null_mut();
            match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0) {
                Ok(bitmap) if !pixels.is_null() => {
                    let before = SelectObject(dc, bitmap.into());
                    Some(Self {
                        dc,
                        bitmap,
                        before,
                        pixels: pixels.cast(),
                        width,
                        height,
                    })
                }
                _ => {
                    let _ = DeleteDC(dc);
                    None
                }
            }
        }
    }

    /// This part of what is on the sheet.
    fn picture(&self, part: &Part) -> Option<Picture<'_>> {
        let stride = self.width * 4;
        let from = part.top as usize * stride + part.left as usize * 4;
        let len = stride * (part.height as usize).checked_sub(1)? + part.width as usize * 4;
        // SAFETY: the bitmap's `height` rows of `stride` bytes. They stay as they are until the
        // sheet is drawn on again, which `Paper` does only when no picture is left.
        let pixels = unsafe { std::slice::from_raw_parts(self.pixels, stride * self.height) };
        let pixels = pixels.get(from..from + len)?;
        Some(Picture {
            pixels,
            stride,
            width: part.width,
            height: part.height,
        })
    }
}

impl Drop for Sheet {
    fn drop(&mut self) {
        // SAFETY: this sheet's own, each released once.
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// How large the window's own picture is. Windows enlarges a program that knows nothing of
/// scaled screens, and it draws itself in its own size.
fn surface_size(window: HWND) -> Option<(i32, i32)> {
    let mut bitmap = BITMAP::default();
    // SAFETY: writes at most `size_of::<BITMAP>()` bytes into the local; the device context is
    // released again.
    let written = unsafe {
        let dc = GetWindowDC(Some(window));
        if dc.is_invalid() {
            return None;
        }
        let surface = GetCurrentObject(dc, OBJ_BITMAP);
        let written = GetObjectW(
            surface,
            size_of::<BITMAP>() as i32,
            Some((&raw mut bitmap).cast()),
        );
        ReleaseDC(Some(window), dc);
        written
    };
    (written > 0 && bitmap.bmWidth > 0 && bitmap.bmHeight > 0)
        .then_some((bitmap.bmWidth, bitmap.bmHeight))
}

/// Where in what the window draws its frame is.
#[derive(Debug, PartialEq)]
struct Part {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

/// `outer`: the window with its edges, which is what it draws; `surface`: how large that is.
fn drawn_part(frame: &RECT, outer: &RECT, surface: (i32, i32)) -> Option<Part> {
    let inside = inside(frame, outer)?;
    let size = (outer.right - outer.left, outer.bottom - outer.top);
    // A picture larger than the window isn't one that Windows enlarges.
    let surface = if surface.0 < size.0 && surface.1 < size.1 {
        surface
    } else {
        size
    };
    let scale = |at: i32, part: i32, whole: i32| i64::from(at) * i64::from(part) / i64::from(whole);
    let (left, right) = (
        scale(inside.left, surface.0, size.0),
        scale(inside.right, surface.0, size.0),
    );
    let (top, bottom) = (
        scale(inside.top, surface.1, size.1),
        scale(inside.bottom, surface.1, size.1),
    );
    let part = Part {
        left: u32::try_from(left).ok()?,
        top: u32::try_from(top).ok()?,
        width: u32::try_from(right - left).ok()?,
        height: u32::try_from(bottom - top).ok()?,
    };
    (part.width > 0 && part.height > 0).then_some(part)
}

/// Whether any of these pixels isn't black.
fn lit(pixels: &[u8]) -> bool {
    let mut pixels = pixels.as_chunks::<4>().0.iter();
    pixels.any(|pixel| pixel[..3] != [0; 3])
}

impl Picture<'_> {
    /// Whether it went out: not if the encoder hasn't taken the last one yet.
    fn hand_on(&self, flags: &mut Flags) -> Result<bool, &'static str> {
        // (The encoder's place is taken only now. A window that hangs would keep it for as long,
        // from whatever shares it instead by then.)
        if !flags.due() {
            return Ok(false);
        }
        flags
            .deliver(self.pixels, self.stride, self.width, self.height)
            .map(|()| true)
    }

    fn rows(&self) -> impl Iterator<Item = &[u8]> {
        self.pixels
            .chunks(self.stride)
            .map(|row| &row[..self.width as usize * 4])
    }

    fn is_lit(&self) -> bool {
        self.rows().any(lit)
    }

    /// A number that differs when the picture does.
    fn looks(&self) -> u64 {
        const TIMES: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut hash = u64::from(self.width) << 32 | u64::from(self.height);
        for row in self.rows() {
            let (pairs, rest) = row.as_chunks::<8>();
            for pair in pairs {
                hash = (hash ^ u64::from_le_bytes(*pair))
                    .wrapping_mul(TIMES)
                    .rotate_left(29);
            }
            for &byte in rest {
                hash = (hash ^ u64::from(byte)).wrapping_mul(TIMES).rotate_left(29);
            }
        }
        hash
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        Foundation::COLORREF,
        Graphics::Gdi::{CreateSolidBrush, FillRect},
        UI::WindowsAndMessaging::{
            FindWindowW, GetClientRect, GetPropW, PM_REMOVE, PeekMessageW, PostMessageW, SW_HIDE,
            SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_NOZORDER, SetWindowDisplayAffinity,
            ShowWindow, WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR, WDA_NONE, WS_EX_TOOLWINDOW,
            WS_OVERLAPPEDWINDOW,
        },
    };

    fn rect(left: i32, top: i32, width: i32, height: i32) -> RECT {
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    #[test]
    fn what_a_window_draws_is_its_frame_without_the_edges() {
        // A maximized window: 8 pixels of it lie past every edge.
        let (outer, frame) = (rect(-8, -8, 1936, 1056), rect(0, 0, 1920, 1040));
        let part = |left, top, width, height| {
            Some(Part {
                left,
                top,
                width,
                height,
            })
        };
        assert_eq!(
            drawn_part(&frame, &outer, (1936, 1056)),
            part(8, 8, 1920, 1040)
        );
        // Windows enlarges it by half, and it knows nothing of that.
        assert_eq!(
            drawn_part(&rect(12, 0, 1200, 900), &rect(0, 0, 1224, 912), (816, 608)),
            part(8, 0, 800, 600)
        );
        // A surface larger than the window says nothing about it.
        assert_eq!(
            drawn_part(&frame, &outer, (4480, 1080)),
            part(8, 8, 1920, 1040)
        );
        assert_eq!(
            drawn_part(&rect(5000, 0, 10, 10), &outer, (1936, 1056)),
            None
        );
    }

    #[test]
    fn a_window_is_seen_inside_its_edges() {
        let (outer, frame) = (rect(93, 50, 814, 607), rect(100, 50, 800, 600));
        assert_eq!(inside(&frame, &outer), Some(rect(7, 0, 800, 600)));
        // A window that has none, and one that has just moved away.
        assert_eq!(inside(&frame, &frame), Some(rect(0, 0, 800, 600)));
        assert_eq!(
            inside(&rect(110, 50, 800, 600), &outer),
            Some(rect(17, 0, 797, 600))
        );
        assert_eq!(inside(&rect(2000, 50, 800, 600), &outer), None);
    }

    #[test]
    fn a_preview_starts_with_one_pixel_on_one_screen() {
        let main = rect(0, 0, 1920, 1080);
        for screens in [
            vec![main],
            vec![main, rect(1920, 0, 1920, 1080)],
            vec![
                main,
                rect(-2560, 0, 2560, 1440),
                rect(300, -1080, 1920, 1080),
            ],
            vec![
                main,
                rect(-1080, -400, 1080, 1920),
                rect(1920, -400, 800, 600),
            ],
        ] {
            let (x, y) = first_pixel(screens.iter().copied()).unwrap();
            let window = rect(x + 1 - 640, y + 1 - 480, 640, 480);
            let parts = screens.iter().filter_map(|screen| inside(screen, &window));
            let seen = parts.map(|part| (part.right - part.left) * (part.bottom - part.top));
            assert_eq!(seen.sum::<i32>(), 1, "{screens:?}");
        }
    }

    /// Three pixels in each of three rows, in the middle of something larger.
    fn picture(pixels: &[u8]) -> Picture<'_> {
        Picture {
            pixels: &pixels[4..4 + 20 * 2 + 12],
            stride: 20,
            width: 3,
            height: 3,
        }
    }

    #[test]
    fn a_picture_is_known_by_its_own_pixels() {
        let mut pixels = vec![0_u8; 20 * 4];
        assert!(!picture(&pixels).is_lit());
        let black = picture(&pixels).looks();
        // Beside it, and what stands for opacity.
        (pixels[0], pixels[17], pixels[4 + 3]) = (9, 9, 255);
        assert!(!picture(&pixels).is_lit());
        let mut seen = vec![black, picture(&pixels).looks()];
        for at in [4, 4 + 8, 4 + 20 + 5, 4 + 40 + 10] {
            let before = std::mem::replace(&mut pixels[at], 1);
            assert!(picture(&pixels).is_lit(), "{at}");
            seen.push(picture(&pixels).looks());
            pixels[at] = before;
        }
        let count = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), count, "two pictures look the same");
    }

    fn flags(fps: u32) -> (Flags, Receiver<RawFrame>) {
        let (frames, received) = sync_channel(1);
        let flags = Flags {
            frames,
            recycle: None,
            stop: Arc::default(),
            given_up: Arc::default(),
            pending: Arc::default(),
            next_frame: Instant::now(),
            interval: Duration::from_secs(1) / fps,
            once: false,
            freshness: None,
            preview: None,
        };
        (flags, received)
    }

    #[test]
    fn a_part_of_a_larger_picture_is_handed_on() {
        let pixels: Vec<u8> = (0..80).collect();
        let (mut flags, received) = flags(30);
        let mut pace = Pace::default();
        assert_eq!(pace.hand_on(&picture(&pixels), &mut flags), Ok(true));
        let frame = received.try_recv().unwrap();
        assert_eq!((frame.width, frame.height, frame.stride), (3, 3, 12));
        let expected: Vec<u8> = [4..16, 24..36, 44..56].into_iter().flatten().collect();
        assert_eq!(frame.data, expected);
        // The next one waits for the encoder, and then for its time. It isn't forgotten.
        let other: Vec<u8> = (1..81).collect();
        assert_eq!(flags.due_in(), Duration::from_millis(1));
        assert_eq!(pace.hand_on(&picture(&other), &mut flags), Ok(false));
        flags.pending.store(false, Ordering::Release);
        assert!(flags.due_in() > Duration::from_millis(5));
        assert_eq!(pace.hand_on(&picture(&other), &mut flags), Ok(false));
        assert!(!flags.pending.load(Ordering::Acquire));
        std::thread::sleep(flags.due_in() + Duration::from_millis(1));
        assert_eq!(pace.hand_on(&picture(&other), &mut flags), Ok(true));
        assert_eq!(received.try_recv().unwrap().data[0], 5);
    }

    /// What a session knows about the preview of no window.
    fn previewed(first: SyncSender<First>) -> Previewed {
        Previewed {
            window: 0,
            first,
            closed: Arc::default(),
        }
    }

    #[test]
    fn a_previews_first_pictures_are_looked_at() {
        let pixels: Vec<u8> = (0..80).collect();
        let (mut flags, received) = flags(1000);
        let (first, looked_at) = sync_channel(1);
        flags.preview = Some(previewed(first));
        assert_eq!(picture(&pixels).hand_on(&mut flags), Ok(true));
        let black = looked_at.try_recv().unwrap();
        assert!(received.try_recv().is_err());
        // It keeps the encoder's place until it goes out, or is thrown away.
        assert_eq!(picture(&pixels).hand_on(&mut flags), Ok(false));
        drop(black);
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(picture(&pixels).hand_on(&mut flags), Ok(true));
        let good = looked_at.try_recv().unwrap().into_picture();
        // Nobody looks at the next ones.
        drop(looked_at);
        assert!(flags.pending.load(Ordering::Acquire));
        flags.pass_on(good);
        assert_eq!(received.try_recv().unwrap().data[0], 4);
        flags.pending.store(false, Ordering::Release);
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(picture(&pixels).hand_on(&mut flags), Ok(true));
        assert!(received.try_recv().is_ok());
    }

    #[test]
    fn a_session_that_was_given_up_leaves_the_encoder_free() {
        let pixels: Vec<u8> = (0..80).collect();
        let (mut flags, received) = flags(1000);
        let next = |flags: &mut Flags| {
            std::thread::sleep(Duration::from_millis(5));
            picture(&pixels).hand_on(flags)
        };
        // With one of its first pictures still on the way to being looked at.
        let (first, looked_at) = sync_channel(1);
        flags.preview = Some(previewed(first));
        assert_eq!(next(&mut flags), Ok(true));
        drop(looked_at);
        assert!(!flags.pending.load(Ordering::Acquire));
        // With one that was being read just then.
        flags.given_up.store(true, Ordering::Release);
        assert_eq!(next(&mut flags), Ok(true));
        assert!(received.try_recv().is_err());
        assert!(!flags.pending.load(Ordering::Acquire));
    }

    #[test]
    fn what_shows_nothing_new_is_asked_less_often() {
        let interval = Duration::from_secs(1) / 60;
        let mut pace = Pace::default();
        assert_eq!(pace.wait(), Duration::ZERO);
        pace.rest(Instant::now(), true, interval);
        assert_eq!(pace.pause, interval);
        for _ in 0..9 {
            pace.rest(Instant::now(), false, interval);
        }
        assert_eq!(pace.pause, PAUSE);
        pace.rest(Instant::now(), true, interval);
        assert_eq!(pace.pause, interval);
        // Something slow gets as much time off as it took.
        pace.rest(Instant::now() - Duration::from_millis(200), true, interval);
        assert!(pace.wait() > Duration::from_millis(150));
    }

    #[test]
    fn a_preview_that_stands_still_is_noticed() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        // Pictures came until then, of a window that keeps moving.
        for (last, soon) in [(0, 1000), (400, 2500), (60_000, 6000)] {
            let came = |since| since < after(last);
            let (mut doubt, mut moving) = (Doubt::new(start), 0);
            let end = (0..100_000).step_by(50).find(|&ms| {
                doubt.grows(after(ms), came, || {
                    moving += 1;
                    Some(moving)
                })
            });
            let took = end.map(|end| end - last);
            assert!(
                took.is_some_and(|took| took <= soon),
                "{last}: noticed after {took:?}"
            );
        }
        // One of a window that does nothing, or doesn't say.
        let came = |since| since < after(100);
        for looks in [Some(7), None] {
            let (mut doubt, mut asked) = (Doubt::new(start), 0);
            for ms in (0..60_000).step_by(50) {
                let looks = || {
                    asked += 1;
                    looks
                };
                assert!(!doubt.grows(after(ms), came, looks), "{ms}");
            }
            assert!((5..=15).contains(&asked), "asked {asked} times in a minute");
        }
        // One that moves now and then, and its preview with it.
        for every in [500, 1000, 3000, 7000] {
            let (mut doubt, mut asked) = (Doubt::new(start), 0);
            for ms in (0..60_000).step_by(50) {
                let moved = ms / every * every;
                let looks = || {
                    asked += 1;
                    Some(moved)
                };
                assert!(
                    !doubt.grows(after(ms), |since| since <= after(moved), looks),
                    "{ms}"
                );
            }
            assert!(
                asked <= 40,
                "every {every}: asked {asked} times in a minute"
            );
        }
    }

    /// How many of a hundred pixels differ. All of them in pictures of another size.
    fn differing(a: &RawFrame, b: &RawFrame) -> f64 {
        if (a.width, a.height) != (b.width, b.height) {
            return 100.0;
        }
        let pixels = a
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .zip(b.data.as_chunks::<4>().0);
        let far = pixels
            .filter(|(x, y)| x[..3].iter().zip(&y[..3]).any(|(p, q)| p.abs_diff(*q) > 8))
            .count();
        far as f64 * 100.0 / f64::from(a.width * a.height)
    }

    /// The pictures that come within `time`, the last of them, and how long the first took.
    fn collect(
        flags: &Flags,
        received: &Receiver<RawFrame>,
        time: Duration,
    ) -> (usize, Option<RawFrame>, Duration) {
        let (asked, mut count, mut last, mut first) = (Instant::now(), 0, None, Duration::MAX);
        while asked.elapsed() < time {
            if let Ok(frame) = received.recv_timeout(Duration::from_millis(5)) {
                flags.pending.store(false, Ordering::Release);
                first = first.min(asked.elapsed());
                (count, last) = (count + 1, Some(frame));
            }
        }
        (count, last, first)
    }

    /// How many pictures come from each within `time`, and how much the two most alike differ:
    /// whatever moves does so between two pictures, too.
    fn compare(
        ours: &(Flags, Receiver<RawFrame>),
        theirs: &(Flags, Receiver<RawFrame>),
        time: Duration,
    ) -> (usize, usize, f64) {
        let (asked, mut counts, mut closest) = (Instant::now(), [0; 2], 100.0_f64);
        let mut last = [None, None];
        while asked.elapsed() < time {
            for (n, (flags, received)) in [ours, theirs].into_iter().enumerate() {
                let Ok(frame) = received.recv_timeout(Duration::from_millis(2)) else {
                    continue;
                };
                flags.pending.store(false, Ordering::Release);
                counts[n] += 1;
                last[n] = Some(frame);
                if let [Some(ours), Some(theirs)] = &last {
                    closest = closest.min(differing(ours, theirs));
                }
            }
        }
        (counts[0], counts[1], closest)
    }

    /// The windows on this PC's desktop, each shared this way and by Windows Graphics Capture.
    /// `cargo test -p voice --lib -- --ignored --nocapture windows_are_shared_alone`.
    #[test]
    #[ignore = "looks at the windows on the desktop"]
    fn windows_are_shared_alone() {
        physical_pixels();
        let (going, mut tried) = (AtomicBool::new(false), 0);
        for window in Window::enumerate().unwrap() {
            let handle = HWND(window.as_raw_hwnd());
            let Place::Shown(frame) = look(handle) else {
                continue;
            };
            if super::super::cloaked(&window)
                || window.title().unwrap_or_default().is_empty()
                || frame.right - frame.left < 200
            {
                continue;
            }
            let name = window.process_name().unwrap_or_default();
            for way in [Way::Preview, Way::Drawn] {
                let (ours, theirs) = (flags(60), flags(60));
                let Ok(control) = start_item(window, theirs.0.clone(), &going) else {
                    println!("{name:?}: not for Windows Graphics Capture");
                    continue;
                };
                let asked = Instant::now();
                match start(handle, ours.0.clone(), way, &going) {
                    Ok(_share) => {
                        let opened = asked.elapsed();
                        let seconds = Duration::from_secs(2);
                        let (count, direct, other) = compare(&ours, &theirs, seconds);
                        println!(
                            "{name:?} {way:?}: {count} pictures in 2 s, {direct} directly, {other:.2} % other pixels, open after {opened:?}"
                        );
                        // (A video may have moved on between any two of them.)
                        assert!(other < 100.0, "nothing alike");
                        tried += 1;
                    }
                    Err(reason) => println!("{name:?} {way:?}: {reason}"),
                }
                control.stop();
            }
        }
        assert!(tried > 0, "no window to try this with");
    }

    /// A window of this test's own, under all the others. While it is `moving`, its colour changes
    /// 30 times a second.
    struct Lively {
        window: HWND,
        moving: Arc<AtomicBool>,
    }

    impl Lively {
        fn open(at: (i32, i32)) -> Self {
            let (opened, window) = sync_channel(1);
            let moving = Arc::new(AtomicBool::new(true));
            let moves = moving.clone();
            std::thread::spawn(move || {
                physical_pixels();
                // (A window that Windows 10 records, too.)
                let (ex, only) = (
                    WS_EX_NOACTIVATE | WS_EX_APPWINDOW,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                // SAFETY: a plain window of the system's STATIC class, this thread's own.
                unsafe {
                    let window = CreateWindowExW(
                        ex,
                        w!("STATIC"),
                        w!("lively"),
                        WS_OVERLAPPEDWINDOW,
                        at.0,
                        at.1,
                        640,
                        480,
                        None,
                        None,
                        None,
                        None,
                    )
                    .unwrap();
                    SetWindowPos(window, Some(HWND_BOTTOM), 0, 0, 0, 0, only).unwrap();
                    opened.send(window.0 as usize).unwrap();
                    let (mut message, mut turn, mut painted) = (MSG::default(), 0_u32, (0, 0, 0));
                    while IsWindow(Some(window)).as_bool() {
                        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                            DispatchMessageW(&message);
                        }
                        turn += u32::from(moves.load(Ordering::Acquire));
                        let mut all = RECT::default();
                        let _ = GetClientRect(window, &mut all);
                        if std::mem::replace(&mut painted, (turn, all.right, all.bottom))
                            != (turn, all.right, all.bottom)
                        {
                            let dc = GetDC(Some(window));
                            let colour = 0x0040_5060 + turn * 0x0003_0507 % 0x0080_8080;
                            let brush = CreateSolidBrush(COLORREF(colour));
                            FillRect(dc, &all, brush);
                            let _ = DeleteObject(brush.into());
                            ReleaseDC(Some(window), dc);
                        }
                        std::thread::sleep(Duration::from_millis(33));
                    }
                }
            });
            Self {
                window: HWND(window.recv().unwrap() as *mut _),
                moving,
            }
        }
    }

    impl Drop for Lively {
        fn drop(&mut self) {
            // SAFETY: the window above, which closes at that.
            let _ = unsafe { PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }

    /// A window that is resized, minimized, hidden, protected and closed while it is shared:
    /// `cargo test -p voice --lib -- --ignored --nocapture a_shared_window_is_followed`.
    /// (It lies at `AT`, under every other window. Some of it has to be on a screen: Windows
    /// draws what isn't less often.)
    #[test]
    #[ignore = "opens a window on the desktop"]
    fn a_shared_window_is_followed() {
        physical_pixels();
        let at = std::env::var("AT").ok();
        let at = at.as_deref().and_then(|at| at.split_once(','));
        let at = at.map_or((300, 300), |(x, y)| {
            (x.parse().unwrap(), y.parse().unwrap())
        });
        let going = AtomicBool::new(false);
        // (How many pictures a second come at least, of 30.)
        for (way, least) in [(Way::Preview, 20), (Way::Drawn, 10)] {
            let lively = Lively::open(at);
            let window = lively.window;
            std::thread::sleep(Duration::from_millis(200));
            let ours = flags(60);
            let share = start(window, ours.0.clone(), way, &going)
                .map_err(|reason| panic!("{reason}"))
                .unwrap();
            let next = |what: &str, first: u64| {
                // (What is on its way still comes.)
                let before = collect(&ours.0, &ours.1, Duration::from_millis(first)).1;
                let (count, last, _) = collect(&ours.0, &ours.1, Duration::from_millis(1000));
                let last = last.or(before);
                let size = last.as_ref().map(|last| (last.width, last.height));
                println!("{way:?} {what}: {count} pictures, {size:?}");
                (count, last)
            };
            let size = |picture: &Option<RawFrame>| {
                let picture = picture.as_ref().expect("no picture");
                (picture.width as i32, picture.height as i32)
            };
            let frame = || {
                let frame = frame_of(window).unwrap();
                (frame.right - frame.left, frame.bottom - frame.top)
            };
            // SAFETY: all of it with the window above.
            unsafe {
                let resize = |width, height| {
                    let keep = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
                    SetWindowPos(window, None, 0, 0, width, height, keep).unwrap();
                };
                let (count, picture) = next("open", 400);
                assert!(count > least);
                assert_eq!(size(&picture), frame());
                resize(900, 500);
                let (count, picture) = next("larger", 400);
                assert!(count > least);
                assert_eq!(size(&picture), frame());
                // One that shows nothing new otherwise.
                lively.moving.store(false, Ordering::Release);
                next("still", 400);
                resize(700, 600);
                let (_, picture) = next("another shape", 0);
                assert_eq!(size(&picture), frame());
                lively.moving.store(true, Ordering::Release);
                for (what, how) in [("minimized", SW_SHOWMINNOACTIVE), ("hidden", SW_HIDE)] {
                    let _ = ShowWindow(window, how);
                    assert_eq!(next(what, 400).0, 0);
                    let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                    let (count, picture) = next("back", 400);
                    assert!(count > least, "{what}");
                    assert_eq!(size(&picture), frame(), "{what}");
                }
                for affinity in [WDA_MONITOR, WDA_EXCLUDEFROMCAPTURE] {
                    SetWindowDisplayAffinity(window, affinity).unwrap();
                    assert_eq!(next("kept out of recordings", 400).0, 0);
                    assert!(start(window, flags(60).0, way, &going).is_err());
                    SetWindowDisplayAffinity(window, WDA_NONE).unwrap();
                    assert!(next("back", 400).0 > least);
                }
                if way == Way::Preview {
                    // The taskbar and Alt + Tab have left it out since it was recorded, and
                    // nobody is offered it to share.
                    let stage = FindWindowW(black_window(), None).unwrap();
                    let id = super::super::SourceId::Window(stage.0 as u64);
                    let offered = super::super::sources().unwrap();
                    assert!(offered.iter().all(|source| source.id != id));
                    assert!(!GetPropW(stage, w!("ITaskList_Deleted")).is_invalid());
                    // Windows moves windows when screens come and go. The preview's stays away.
                    let only = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                    SetWindowPos(stage, None, 100, 100, 0, 0, only).unwrap();
                    let place = outer_of(stage).unwrap();
                    assert_eq!((place.left, place.top), (FAR_AWAY, FAR_AWAY));
                    // It stands still, or Windows closes it: the window itself is recorded from
                    // now on.
                    let _ = ShowWindow(stage, SW_HIDE);
                    assert!(next("without a preview", 6500).0 > least);
                    assert!(FindWindowW(black_window(), None).is_err());
                }
            }
            assert!(!ours.0.stop.load(Ordering::Acquire));
            drop(lively);
            let (closed, mut last) = (Instant::now(), None);
            while !ours.0.stop.load(Ordering::Acquire) {
                assert!(closed.elapsed() < Duration::from_secs(1), "it goes on");
                last = collect(&ours.0, &ours.1, Duration::from_millis(5))
                    .1
                    .or(last);
            }
            println!("{way:?} closed: over after {:?}", closed.elapsed());
            last = collect(&ours.0, &ours.1, Duration::from_millis(200))
                .1
                .or(last);
            assert!(last.is_none_or(|last| lit(&last.data)), "it ends in black");
            drop(share);
        }
    }

    /// Whatever looks black by its preview may only not be shown there, and one that draws
    /// itself black may not be able to:
    /// `cargo test -p voice --lib -- --ignored --nocapture a_black_window`.
    #[test]
    #[ignore = "opens a window off every screen"]
    fn a_black_window_is_left_to_windows() {
        let (opened, handle) = sync_channel(1);
        let done = Arc::new(AtomicBool::new(false));
        let theirs = done.clone();
        let black = std::thread::spawn(move || {
            physical_pixels();
            // SAFETY: a window of this test's own, on this thread.
            unsafe {
                let (ex, class) = (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, black_window());
                let at = FAR_AWAY;
                let window = CreateWindowExW(
                    ex, class, None, WS_POPUP, at, at, 400, 300, None, None, None, None,
                )
                .unwrap();
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                opened.send(window.0 as usize).unwrap();
                let mut message = MSG::default();
                while !theirs.load(Ordering::Acquire) {
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&message);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = DestroyWindow(window);
            }
        });
        let window = HWND(handle.recv().unwrap() as *mut _);
        for (way, reason) in [
            (Way::Preview, "it is black"),
            (Way::Drawn, "it draws nothing"),
        ] {
            let (ours, asked) = (flags(30), Instant::now());
            let share = start(window, ours.0.clone(), way, &AtomicBool::new(false));
            assert_eq!(share.map(|_| ()), Err(reason));
            println!("{way:?}: left after {:?}", asked.elapsed());
            // Nobody has seen anything of it, and the encoder's place is free.
            assert!(ours.1.try_recv().is_err());
            assert!(!ours.0.pending.load(Ordering::Acquire));
            assert!(!ours.0.stop.load(Ordering::Acquire));
        }
        assert_eq!(IN_VAIN.load(Ordering::Relaxed), 0);
        done.store(true, Ordering::Release);
        black.join().unwrap();
    }

    /// The desktop copied, against Windows Graphics Capture, on this PC's main screen:
    /// `cargo test -p voice --lib -- --ignored --nocapture a_copied_screen`.
    #[test]
    #[ignore = "looks at the main screen"]
    fn a_copied_screen_is_the_screen() {
        let (monitor, going) = (Monitor::primary().unwrap(), AtomicBool::new(false));
        let theirs = flags(30);
        let control = start_item(monitor, theirs.0.clone(), &going)
            .map_err(|refused| refused.reason("no answer"))
            .unwrap();
        let graphics = collect(&theirs.0, &theirs.1, Duration::from_millis(400))
            .1
            .expect("no picture");
        let still = flags(30);
        let asked = Instant::now();
        assert!(screen_still(monitor, still.0));
        let took = asked.elapsed();
        let still = still.1.try_recv().unwrap();
        control.stop();
        println!(
            "one picture in {took:?}: {:.2} % other pixels",
            differing(&still, &graphics)
        );
        assert!(differing(&still, &graphics) < 5.0);
        let ours = flags(30);
        let share = start_screen(monitor, ours.0.clone(), &going).unwrap();
        let (count, picture, first) = collect(&ours.0, &ours.1, Duration::from_millis(1500));
        println!("{count} pictures in 1.5 s, the first after {first:?}");
        assert!(picture.is_some());
        let stopping = Instant::now();
        drop(share);
        assert!(stopping.elapsed() < Duration::from_millis(500));
    }

    /// What a window that hangs does to whoever asks it for a picture:
    /// `cargo test -p voice --lib -- --ignored --nocapture a_window_that_hangs`.
    #[test]
    #[ignore = "opens a window off every screen"]
    fn a_window_that_hangs_holds_nobody_up() {
        let (opened, handle) = sync_channel(1);
        let hanging = std::thread::spawn(move || {
            let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            // SAFETY: a plain window of the system's STATIC class, this thread's own, off every
            // screen. It answers nothing while the thread sleeps.
            unsafe {
                let window = CreateWindowExW(
                    ex,
                    w!("STATIC"),
                    w!("hangs"),
                    WS_OVERLAPPEDWINDOW,
                    -20_000,
                    -20_000,
                    400,
                    300,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                opened.send(window.0 as usize).unwrap();
                std::thread::sleep(Duration::from_secs(10));
                let _ = DestroyWindow(window);
            }
        });
        let window = HWND(handle.recv().unwrap() as *mut _);
        for way in [Way::Preview, Way::Drawn] {
            let ours = flags(30);
            let asked = Instant::now();
            let share = start(window, ours.0.clone(), way, &AtomicBool::new(false));
            println!(
                "{way:?}: {:?} after {:?}",
                share.as_ref().map(|_| ()),
                asked.elapsed()
            );
            // Its place at the encoder is free for whatever comes next.
            let _ = collect(&ours.0, &ours.1, Duration::from_millis(50));
            assert!(!ours.0.pending.load(Ordering::Acquire));
            let stopping = Instant::now();
            drop(share);
            println!("stopped in {:?}", stopping.elapsed());
            assert!(stopping.elapsed() < END_WAIT + Duration::from_millis(500));
        }
        hanging.join().unwrap();
        // Closed by now.
        assert_eq!(look(window), Place::Gone);
    }
}
