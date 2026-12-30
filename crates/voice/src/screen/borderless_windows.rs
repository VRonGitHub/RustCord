// RustCord's own (MIT OR Apache-2.0, like the rest of this crate). See crates/voice/NOTICE.md.
//! One window without Windows Graphics Capture. On Windows 10 that draws a yellow border around
//! a shared window, and nothing turns it off (#208). On Windows 11 this is for when it has
//! stopped answering (#750), or doesn't take the window.
//!
//! Chrome and Discord go about it the same way. While the window lies on one screen with
//! nothing over it, its part of that screen's picture is cut out (duplication_windows.rs):
//! that is cheap, and shows what the screen shows, a game as well. Otherwise the window is
//! asked to draw itself (`PrintWindow`): that costs more, but whatever lies over the window is
//! never shared. A window that draws nothing then is left to Windows Graphics Capture, until
//! nothing lies over it any more.
//!
//! A whole screen can be copied from the desktop in the same manner, where the graphics card is
//! too old for either of Windows' captures (#727).
#![allow(unsafe_code)]

use super::{Flags, Handler, cloaked, duplication, frame_bytes, start_item, within};
use std::{
    ops::ControlFlow,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{COLORREF, HWND, RECT},
    Graphics::{
        Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BitBlt, COMPLEXREGION,
            CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush,
            GetCurrentObject, GetDC, GetMonitorInfoW, GetObjectW, GetWindowDC, GetWindowRgnBox,
            HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
            OBJ_BITMAP, ReleaseDC, SRCCOPY, SelectObject,
        },
    },
    Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
        WindowsAndMessaging::{
            FindWindowExW, GA_ROOTOWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClassNameW,
            GetLayeredWindowAttributes, GetWindowDisplayAffinity, GetWindowLongPtrW, GetWindowRect,
            GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible,
            LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, LWA_COLORKEY, WDA_EXCLUDEFROMCAPTURE,
            WS_CAPTION, WS_EX_LAYERED,
        },
    },
};
use windows_capture::{capture::CaptureControl, monitor::Monitor, window::Window};

/// How long the window must have lain still with nothing over it before it is cut out of the
/// screen's picture: Windows lets what closes fade out, and grows what opens.
const SETTLED: Duration = Duration::from_millis(400);
/// The longest pause between two looks at a window that shows nothing new.
const PAUSE: Duration = Duration::from_millis(100);
/// How long a window may draw nothing before Windows Graphics Capture stands in.
const NOTHING_FOR: Duration = Duration::from_secs(2);
/// How long the first picture may take.
const FIRST_WAIT: Duration = Duration::from_secs(1);
/// How long a screen that couldn't be duplicated is left alone.
const SCREEN_AGAIN: Duration = Duration::from_secs(10);
/// How long a screen stays open while the window draws itself, for when it can be cut out again.
const SCREEN_KEPT: Duration = Duration::from_secs(5);
/// How long the share waits for its thread to end.
const END_WAIT: Duration = Duration::from_secs(2);
/// `PrintWindow` also for what Direct3D draws (Windows 8.1 and later).
const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
/// More windows than any desktop has: a list that changes while it is walked still ends.
const MOST_WINDOWS: usize = 10_000;
/// Nothing can be read in an overlap this small (in pixels). Some programs keep a window of
/// 16 by 16 invisible pixels on the screen.
const SPECK: i64 = 16 * 16;
const DRAWS_NOTHING: &str = "the window draws nothing";

/// A window being shared on a thread of its own; dropping it ends the thread.
pub(super) struct Borderless {
    quit: Arc<AtomicBool>,
    /// Closed once the thread has ended.
    ended: Receiver<()>,
}

impl Drop for Borderless {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Release);
        // Then its screen is free for the next share. (A window that hangs can keep the thread
        // for as long as it is asked to draw: it is left behind, and ends after that.)
        let _ = self.ended.recv_timeout(END_WAIT);
    }
}

/// Shares `window` into `flags`' frames, or says why that can't be done. `graphics`: whether
/// Windows Graphics Capture may stand in for the window.
pub(super) fn start(
    window: HWND,
    flags: Flags,
    graphics: bool,
) -> Result<Borderless, &'static str> {
    // (As a number: the handle only names the window, and the thread must be sendable.)
    let window = window.0 as usize;
    on_a_thread(move |quit, opened| {
        Share::new(HWND(window as *mut _), flags, quit, graphics).run(&opened)
    })
}

/// Shares a whole screen into `flags`' frames, copied from the desktop.
pub(super) fn start_screen(monitor: Monitor, flags: Flags) -> Result<Borderless, &'static str> {
    let monitor = monitor.as_raw_hmonitor() as usize;
    on_a_thread(move |quit, opened| copy_screen(HMONITOR(monitor as *mut _), flags, &quit, &opened))
}

/// Told once whether there is a first picture.
type Opened = SyncSender<Result<(), &'static str>>;

fn on_a_thread(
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
    let share = Borderless { quit, ended };
    match outcome.recv_timeout(FIRST_WAIT * 3) {
        Ok(opened) => opened.map(|()| share),
        Err(_) => Err("Windows isn't responding"),
    }
}

/// One picture of a window into `flags`' frames, as it draws itself. Whether it did.
pub(super) fn still(window: HWND, mut flags: Flags) -> bool {
    let window = window.0 as usize;
    let work = move || {
        physical_pixels();
        let window = HWND(window as *mut _);
        let Place::Shown { frame, .. } = look(window) else {
            return false;
        };
        let mut paper = Paper::default();
        paper
            .draw(window, frame)
            .is_some_and(|picture| flags.due() && picture.hand_on(&mut flags).is_ok())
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
            .is_some_and(|picture| flags.due() && picture.hand_on(&mut flags).is_ok())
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
        if !flags.due() {
            continue;
        }
        let asked = Instant::now();
        let new = paper
            .copy(area)
            .is_some_and(|picture| pace.is_new(&picture) && picture.hand_on(&mut flags).is_ok());
        if new && !begun {
            begun = true;
            let _ = opened.send(Ok(()));
        } else if !begun && began.elapsed() >= FIRST_WAIT {
            let _ = opened.send(Err("the desktop can't be copied"));
            return;
        }
        pace.rest(asked, new, &flags);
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

    /// Whether this is another picture than the last.
    fn is_new(&mut self, picture: &Picture) -> bool {
        let looks = picture.looks();
        self.looks.replace(looks) != Some(looks)
    }

    /// After a picture asked for at `asked`: as often as the share wants them, less and less
    /// often while nothing changes. Asking takes half of the time at most.
    fn rest(&mut self, asked: Instant, new: bool, flags: &Flags) {
        self.pause = if new {
            flags.interval
        } else {
            // (The encoder's place is free for the next one.)
            flags.pending.store(false, Ordering::Release);
            (self.pause * 2).clamp(flags.interval, PAUSE.max(flags.interval))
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
    /// It is minimized: nothing of it is drawn.
    Hidden,
    Shown {
        /// Without the shadow Windows draws around it, as Windows Graphics Capture has it.
        frame: RECT,
        /// Where to cut it out, if it lies on one screen with nothing over it.
        clear: Option<Spot>,
    },
}

/// A part of a screen, in that screen's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    screen: HMONITOR,
    area: RECT,
}

/// How the window's next picture is made.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// The window is closed.
    Gone,
    /// There is none.
    Hidden,
    /// Cut out of the screen's.
    Cut(Spot),
    /// The window, which has this frame, draws it.
    Drawn(RECT),
}

/// Decides that from one look at the window to the next.
#[derive(Default)]
struct Eye {
    frame: Option<RECT>,
    /// When it last moved, changed its size, or had something over it.
    unsettled: Option<Instant>,
}

impl Eye {
    fn judge(&mut self, place: Place, now: Instant) -> Way {
        let Place::Shown { frame, clear } = place else {
            self.unsettled = Some(now);
            return if place == Place::Gone {
                Way::Gone
            } else {
                Way::Hidden
            };
        };
        let moved = self
            .frame
            .replace(frame)
            .is_some_and(|before| before != frame);
        if moved || clear.is_none() {
            self.unsettled = Some(now);
        }
        match clear {
            Some(spot)
                if self
                    .unsettled
                    .is_none_or(|at| now.duration_since(at) >= SETTLED) =>
            {
                Way::Cut(spot)
            }
            _ => Way::Drawn(frame),
        }
    }
}

/// What the thread keeps while a window is shared.
struct Share {
    window: HWND,
    flags: Flags,
    quit: Arc<AtomicBool>,
    eye: Eye,
    /// The screen it is cut out of, and when it last was.
    screen: Option<(HMONITOR, duplication::Screen, Instant)>,
    /// Not to be opened again before then.
    no_screen: Option<Instant>,
    /// Whether it is being cut out: the next picture is awaited from the screen then.
    cutting: bool,
    /// Whether the screen's next picture counts even if nothing changed in the window's part.
    whole: bool,
    paper: Paper,
    /// For what it draws itself.
    pace: Pace,
    /// Since when it draws nothing.
    nothing: Option<Instant>,
    /// Whether Windows Graphics Capture may stand in, and its session while it does.
    graphics: bool,
    stand_in: Option<StandIn>,
    /// Whether there was a picture, or can't be one yet.
    begun: bool,
}

struct StandIn {
    control: CaptureControl<Handler, &'static str>,
    given_up: Arc<AtomicBool>,
}

impl StandIn {
    fn stop(self) {
        // (So that its end isn't taken for the share's.)
        self.given_up.store(true, Ordering::Release);
        let _ = self.control.stop();
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        if let Some(stand_in) = self.stand_in.take() {
            stand_in.stop();
        }
    }
}

impl Share {
    fn new(window: HWND, flags: Flags, quit: Arc<AtomicBool>, graphics: bool) -> Self {
        Self {
            window,
            flags,
            quit,
            eye: Eye::default(),
            screen: None,
            no_screen: None,
            cutting: false,
            whole: true,
            paper: Paper::default(),
            pace: Pace::default(),
            nothing: None,
            graphics,
            stand_in: None,
            begun: false,
        }
    }

    fn over(&self) -> bool {
        self.quit.load(Ordering::Acquire) || self.flags.stop.load(Ordering::Acquire)
    }

    /// Shares the window until it is over, and says whether the beginning went well.
    fn run(mut self, opened: &Opened) {
        let asked = Instant::now();
        // (Another way takes over then, and its session is for that to open.)
        let graphics = std::mem::take(&mut self.graphics);
        while !self.begun {
            if self.over() || asked.elapsed() >= FIRST_WAIT || self.step().is_break() {
                let _ = opened.send(Err(DRAWS_NOTHING));
                return;
            }
        }
        self.graphics = graphics;
        let _ = opened.send(Ok(()));
        while !self.over() {
            if self.step().is_break() {
                self.flags.stop.store(true, Ordering::Release);
                return;
            }
        }
    }

    /// Makes the next picture, or waits a moment for it. The window being closed ends the share.
    fn step(&mut self) -> ControlFlow<()> {
        // Nothing is taken from the screen before it is due: if it were left out, and nothing
        // changed after it, viewers would never see it.
        let wait = if self.stand_in.is_some() {
            self.pace.wait()
        } else {
            self.pace.wait().max(self.flags.due_in())
        };
        if !wait.is_zero() {
            std::thread::sleep(wait.min(PAUSE));
            return ControlFlow::Continue(());
        }
        if self.cutting {
            self.cut()
        } else {
            self.draw()
        }
    }

    fn look(&mut self) -> Way {
        self.eye.judge(look(self.window), Instant::now())
    }

    /// Looks again in a while.
    fn wait_a_while(&mut self) -> ControlFlow<()> {
        self.pace.until = Some(Instant::now() + PAUSE);
        ControlFlow::Continue(())
    }

    /// Goes on cutting the window out of its screen's pictures, for as long as that is possible.
    fn cut(&mut self) -> ControlFlow<()> {
        self.cutting = false;
        let Some((on, mut screen, at)) = self.screen.take() else {
            return ControlFlow::Continue(());
        };
        match self.cut_from(on, &mut screen) {
            Ok(Way::Gone) => return ControlFlow::Break(()),
            Ok(way) => {
                self.cutting = matches!(way, Way::Cut(spot) if spot.screen == on);
                self.screen = Some((on, screen, if self.cutting { Instant::now() } else { at }));
            }
            Err(error) => {
                if let duplication::Error::Failed(reason) = error {
                    log::info!("Go Live: the window draws itself from here on ({reason})");
                }
                self.no_screen = Some(Instant::now() + SCREEN_AGAIN);
            }
        }
        ControlFlow::Continue(())
    }

    /// Hands on the window's part of the screen's next picture, if it is new.
    fn cut_from(
        &mut self,
        on: HMONITOR,
        screen: &mut duplication::Screen,
    ) -> Result<Way, duplication::Error> {
        let taken = screen.take()?;
        // Only now, with the picture there: what lay over the window when it was made still does.
        let way = self.look();
        if let (Way::Cut(spot), Some(taken)) = (way, taken)
            && spot.screen == on
            && (self.whole || taken.changed(&spot.area))
            && self.flags.due()
        {
            if let Err(error) = taken.hand_on(&mut self.flags, Some(spot.area)) {
                self.flags.pending.store(false, Ordering::Release);
                return Err(error);
            }
            (self.whole, self.begun) = (false, true);
        }
        Ok(way)
    }

    /// Has the window draw itself, and hands that on if it is something new.
    fn draw(&mut self) -> ControlFlow<()> {
        let frame = match self.look() {
            Way::Gone => return ControlFlow::Break(()),
            Way::Hidden => {
                self.begun = true;
                return self.wait_a_while();
            }
            // (Its first picture is one it draws, if it does: the screen's can take a moment.)
            Way::Cut(spot) if (self.begun || self.nothing.is_some()) && self.open(spot.screen) => {
                (self.cutting, self.whole) = (true, true);
                (self.paper, self.pace, self.nothing) = (Paper::default(), Pace::default(), None);
                if let Some(stand_in) = self.stand_in.take() {
                    stand_in.stop();
                }
                return ControlFlow::Continue(());
            }
            Way::Cut(Spot { .. }) => match self.eye.frame {
                Some(frame) => frame,
                None => return ControlFlow::Continue(()),
            },
            Way::Drawn(frame) => frame,
        };
        if self
            .screen
            .as_ref()
            .is_some_and(|(_, _, at)| at.elapsed() >= SCREEN_KEPT)
        {
            self.screen = None;
        }
        if self.stand_in.is_some() {
            return self.wait_a_while();
        }
        if !self.flags.due() {
            return ControlFlow::Continue(());
        }
        let asked = Instant::now();
        let new = match self.paper.draw(self.window, frame) {
            Some(picture) => {
                self.nothing = None;
                let new = self.pace.is_new(&picture);
                if new && picture.hand_on(&mut self.flags).is_err() {
                    return ControlFlow::Break(());
                }
                self.begun = true;
                new
            }
            None => {
                let since = *self.nothing.get_or_insert(asked);
                if self.graphics && since.elapsed() >= NOTHING_FOR {
                    self.flags.pending.store(false, Ordering::Release);
                    self.let_graphics_stand_in();
                    return ControlFlow::Continue(());
                }
                false
            }
        };
        self.pace.rest(asked, new, &self.flags);
        ControlFlow::Continue(())
    }

    /// Whether the screen's pictures can be had. One it has already stays open.
    fn open(&mut self, on: HMONITOR) -> bool {
        if self.screen.as_ref().is_some_and(|(open, ..)| *open == on) {
            return true;
        }
        self.screen = None;
        if self.no_screen.is_some_and(|until| Instant::now() < until) {
            return false;
        }
        match duplication::Screen::open(on) {
            Ok(screen) if !screen.is_turned() => {
                self.screen = Some((on, screen, Instant::now()));
                true
            }
            other => {
                if let Err(duplication::Error::Failed(reason)) = other {
                    log::info!(
                        "Go Live: the window draws itself, as its screen can't be duplicated ({reason})"
                    );
                }
                self.no_screen = Some(Instant::now() + SCREEN_AGAIN);
                false
            }
        }
    }

    /// Windows Graphics Capture for as long as the window draws nothing and is covered, border
    /// and all. If it doesn't take the window either, viewers keep the last picture.
    fn let_graphics_stand_in(&mut self) {
        self.graphics = false;
        let given_up = Arc::new(AtomicBool::new(false));
        let flags = Flags {
            given_up: given_up.clone(),
            ..self.flags.clone()
        };
        match start_item(Window::from_raw_hwnd(self.window.0), flags, &self.quit) {
            Ok(control) => {
                log::info!(
                    "Go Live: the window draws nothing, so Windows Graphics Capture shares it for now"
                );
                self.stand_in = Some(StandIn { control, given_up });
                self.graphics = true;
            }
            Err(refused) => {
                log::warn!(
                    "Go Live: the covered window can't be shared ({})",
                    refused.reason("no answer")
                );
            }
        }
        (self.pace, self.nothing) = (Pace::default(), None);
    }
}

/// Where the window is now.
fn look(window: HWND) -> Place {
    // SAFETY: a handle that is no window's any more only makes these return false.
    unsafe {
        if !IsWindow(Some(window)).as_bool() {
            return Place::Gone;
        }
        if IsIconic(window).as_bool() || !IsWindowVisible(window).as_bool() {
            return Place::Hidden;
        }
    }
    let Some(frame) =
        frame_of(window).filter(|frame| frame.right > frame.left && frame.bottom > frame.top)
    else {
        return Place::Hidden;
    };
    let clear = spot_of(&frame)
        .filter(|_| solid(window) && !is_cloaked(window) && !covered(window, &frame));
    Place::Shown { frame, clear }
}

/// The window's place on the desktop, without its shadow.
fn frame_of(window: HWND) -> Option<RECT> {
    let mut frame = RECT::default();
    // SAFETY: both calls write a RECT into the local of that size.
    unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut frame).cast(),
            size_of::<RECT>() as u32,
        )
        .or_else(|_| GetWindowRect(window, &mut frame))
    }
    .ok()?;
    Some(frame)
}

fn is_cloaked(window: HWND) -> bool {
    cloaked(&Window::from_raw_hwnd(window.0))
}

/// The one screen the frame lies on, and where there.
fn spot_of(frame: &RECT) -> Option<Spot> {
    // SAFETY: reads the RECT it is given.
    let screen = unsafe { MonitorFromRect(frame, MONITOR_DEFAULTTONULL) };
    Some(Spot {
        screen,
        area: area_on(frame, &area_of(screen)?)?,
    })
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

/// Where the frame lies on this screen, if it does with all of it. A row or two past its edge
/// don't count: fullscreen_windows.rs makes a frozen game that much taller.
fn area_on(frame: &RECT, screen: &RECT) -> Option<RECT> {
    let inside = shared_part(frame, screen)?;
    let outside = [
        inside.left - frame.left,
        inside.top - frame.top,
        frame.right - inside.right,
        frame.bottom - inside.bottom,
    ];
    outside.iter().all(|&side| side <= 2).then_some(RECT {
        left: inside.left - screen.left,
        top: inside.top - screen.top,
        right: inside.right - screen.left,
        bottom: inside.bottom - screen.top,
    })
}

/// What two rectangles have in common.
fn shared_part(a: &RECT, b: &RECT) -> Option<RECT> {
    let part = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    (part.right > part.left && part.bottom > part.top).then_some(part)
}

/// Whether nothing shows through the window: neither around a shape of its own nor through
/// half-transparent pixels.
fn solid(window: HWND) -> bool {
    let mut region = RECT::default();
    // SAFETY: writes a RECT into the local.
    if unsafe { GetWindowRgnBox(window, &mut region) } == COMPLEXREGION {
        return false;
    }
    match opacity(window) {
        Opacity::Opaque => true,
        Opacity::Even(alpha) => alpha == u8::MAX,
        Opacity::ItsOwn => false,
    }
}

/// How a window lets shine through what is behind it.
enum Opacity {
    Opaque,
    /// The same for all of it.
    Even(u8),
    /// Pixel by pixel, which Windows doesn't tell more about.
    ItsOwn,
}

fn opacity(window: HWND) -> Opacity {
    // SAFETY: the pointers are locals of the types the call writes.
    unsafe {
        if GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_LAYERED.0 == 0 {
            return Opacity::Opaque;
        }
        let (mut key, mut alpha, mut flags) = (COLORREF(0), 0, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
        match GetLayeredWindowAttributes(window, Some(&mut key), Some(&mut alpha), Some(&mut flags))
        {
            Ok(()) if flags.contains(LWA_COLORKEY) => Opacity::ItsOwn,
            Ok(()) if flags.contains(LWA_ALPHA) => Opacity::Even(alpha),
            Ok(()) => Opacity::Opaque,
            Err(_) => Opacity::ItsOwn,
        }
    }
}

/// Whether anything lies over the window's frame that isn't part of the window. Every window
/// there is gets asked, from the top down: `EnumWindows` and `GetWindow` leave out Windows'
/// own, such as its notifications and the Start menu.
fn covered(window: HWND, frame: &RECT) -> bool {
    // (One that closes in the middle of the walk breaks it off.)
    for _ in 0..3 {
        let mut above = None;
        for _ in 0..MOST_WINDOWS {
            // SAFETY: a stale handle only makes the call fail.
            let Ok(next) = (unsafe { FindWindowExW(None, above, None, None) }) else {
                break;
            };
            if next == window {
                return false;
            }
            if lies_over(next, window, frame) {
                return true;
            }
            above = Some(next);
        }
    }
    true
}

/// Whether `other`, which is further up, hides some of the window or shows in front of it.
fn lies_over(other: HWND, window: HWND, frame: &RECT) -> bool {
    // SAFETY: stale handles only make these return false.
    let shown = unsafe { IsWindowVisible(other).as_bool() && !IsIconic(other).as_bool() };
    let overlap = || {
        let part = frame_of(other).and_then(|other| shared_part(&other, frame));
        part.map_or(0, |part| {
            i64::from(part.right - part.left) * i64::from(part.bottom - part.top)
        })
    };
    // (Some overlays keep an invisible window over everything while they have nothing to show.)
    shown
        && overlap() > SPECK
        && !is_cloaked(other)
        && !matches!(opacity(other), Opacity::Even(0))
        && !left_out(other)
        && !part_of(other, window)
}

/// Whether the application keeps this window out of every capture: it isn't in the screen's
/// picture then.
fn left_out(window: HWND) -> bool {
    let mut affinity = 0;
    // SAFETY: writes a u32 into the local.
    unsafe { GetWindowDisplayAffinity(window, &mut affinity) }.is_ok()
        && affinity == WDA_EXCLUDEFROMCAPTURE.0
}

/// Whether this is a menu, a list or a tooltip of the shared window. (Its dialogs aren't part of
/// it: Windows Graphics Capture leaves them out as well.)
fn part_of(other: HWND, window: HWND) -> bool {
    // SAFETY: stale handles only make these return zeros.
    unsafe {
        if GetWindowLongPtrW(other, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0 {
            return false;
        }
        if GetAncestor(other, GA_ROOTOWNER) == GetAncestor(window, GA_ROOTOWNER) {
            return true;
        }
        // (Menus have no owner.)
        let mut class = [0; 8];
        let length = usize::try_from(GetClassNameW(other, &mut class)).unwrap_or(0);
        let menu = String::from_utf16_lossy(&class[..length]) == "#32768";
        menu && GetWindowThreadProcessId(other, None) == GetWindowThreadProcessId(window, None)
    }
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
    /// Has the window draw itself. `None` if it doesn't, or only black.
    fn draw(&mut self, window: HWND, frame: RECT) -> Option<Picture<'_>> {
        let mut outer = RECT::default();
        // SAFETY: writes a RECT into the local.
        unsafe { GetWindowRect(window, &mut outer) }.ok()?;
        // It isn't asked while it hangs: the answer could take just as long.
        // SAFETY: a stale handle only makes the call return false.
        if unsafe { IsHungAppWindow(window) }.as_bool() {
            return None;
        }
        let size = (outer.right - outer.left, outer.bottom - outer.top);
        let part = drawn_part(&frame, &outer, surface_size(window).unwrap_or(size))?;
        let (width, height) = (part.width, part.height);
        frame_bytes(width, height).ok()?;
        let sheet = self.sheet(size)?;
        // SAFETY: the sheet's device context has its bitmap selected, which is as large as the
        // window. Whatever the window draws is there once the calls so far are through.
        unsafe {
            PrintWindow(window, sheet.dc, PW_RENDERFULLCONTENT)
                .ok()
                .ok()?;
            let _ = GdiFlush();
        }
        sheet.picture(&part).filter(Picture::is_lit)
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
        sheet.picture(&part).filter(Picture::is_lit)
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
}

impl Sheet {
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

/// `outer`: the window with its shadow, which is what it draws; `surface`: how large that is.
fn drawn_part(frame: &RECT, outer: &RECT, surface: (i32, i32)) -> Option<Part> {
    let inside = shared_part(frame, outer)?;
    let size = (outer.right - outer.left, outer.bottom - outer.top);
    // A picture larger than the window isn't one that Windows enlarges.
    let surface = if surface.0 < size.0 && surface.1 < size.1 {
        surface
    } else {
        size
    };
    let scale = |at: i32, part: i32, whole: i32| i64::from(at) * i64::from(part) / i64::from(whole);
    let (left, right) = (
        scale(inside.left - outer.left, surface.0, size.0),
        scale(inside.right - outer.left, surface.0, size.0),
    );
    let (top, bottom) = (
        scale(inside.top - outer.top, surface.1, size.1),
        scale(inside.bottom - outer.top, surface.1, size.1),
    );
    let part = Part {
        left: u32::try_from(left).ok()?,
        top: u32::try_from(top).ok()?,
        width: u32::try_from(right - left).ok()?,
        height: u32::try_from(bottom - top).ok()?,
    };
    (part.width > 0 && part.height > 0).then_some(part)
}

impl Picture<'_> {
    fn hand_on(&self, flags: &mut Flags) -> Result<(), &'static str> {
        flags.deliver(self.pixels, self.stride, self.width, self.height)
    }

    fn rows(&self) -> impl Iterator<Item = &[u8]> {
        self.pixels
            .chunks(self.stride)
            .map(|row| &row[..self.width as usize * 4])
    }

    /// Whether anything in it isn't black.
    fn is_lit(&self) -> bool {
        self.rows().any(|row| {
            row.as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[..3] != [0; 3])
        })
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
    use crate::screen::RawFrame;

    fn rect(left: i32, top: i32, width: i32, height: i32) -> RECT {
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    #[test]
    fn a_window_is_cut_out_only_once_it_has_settled() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let frame = rect(100, 100, 800, 600);
        let spot = Spot {
            screen: HMONITOR::default(),
            area: frame,
        };
        let clear = Place::Shown {
            frame,
            clear: Some(spot),
        };
        let covered = Place::Shown { frame, clear: None };
        let mut eye = Eye::default();
        // Nothing was seen over it: it can start at once.
        assert_eq!(eye.judge(clear, start), Way::Cut(spot));
        // A notification comes and goes; Windows lets it fade out.
        assert_eq!(eye.judge(covered, after(1000)), Way::Drawn(frame));
        assert_eq!(eye.judge(clear, after(1016)), Way::Drawn(frame));
        assert_eq!(eye.judge(clear, after(1399)), Way::Drawn(frame));
        assert_eq!(eye.judge(clear, after(1400)), Way::Cut(spot));
        // It is moved, or grows to the whole screen.
        let elsewhere = rect(0, 0, 1920, 1080);
        let there = Spot {
            area: elsewhere,
            ..spot
        };
        let moved = Place::Shown {
            frame: elsewhere,
            clear: Some(there),
        };
        assert_eq!(eye.judge(moved, after(2000)), Way::Drawn(elsewhere));
        assert_eq!(eye.judge(moved, after(2400)), Way::Cut(there));
        // It comes back from the taskbar.
        assert_eq!(eye.judge(Place::Hidden, after(3000)), Way::Hidden);
        assert_eq!(eye.judge(moved, after(3050)), Way::Drawn(elsewhere));
        assert_eq!(eye.judge(moved, after(3500)), Way::Cut(there));
        assert_eq!(eye.judge(Place::Gone, after(4000)), Way::Gone);
    }

    #[test]
    fn only_a_window_on_one_screen_is_cut_out() {
        let screen = rect(-1920, 40, 1920, 1080);
        assert_eq!(
            area_on(&rect(-1900, 60, 800, 600), &screen),
            Some(rect(20, 20, 800, 600))
        );
        assert_eq!(area_on(&screen, &screen), Some(rect(0, 0, 1920, 1080)));
        // Made a pixel taller by fullscreen_windows.rs.
        assert_eq!(
            area_on(&rect(-1920, 40, 1920, 1081), &screen),
            Some(rect(0, 0, 1920, 1080))
        );
        // Half on the next one, or off the edge.
        assert_eq!(area_on(&rect(-400, 60, 800, 600), &screen), None);
        assert_eq!(area_on(&rect(-1900, 900, 800, 600), &screen), None);
        assert_eq!(area_on(&rect(10, 60, 800, 600), &screen), None);
    }

    #[test]
    fn what_a_window_draws_is_its_frame_without_the_shadow() {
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
        };
        (flags, received)
    }

    #[test]
    fn a_part_of_a_larger_picture_is_handed_on() {
        let pixels: Vec<u8> = (0..80).collect();
        let (mut flags, received) = flags(30);
        assert!(flags.due());
        picture(&pixels).hand_on(&mut flags).unwrap();
        let frame = received.try_recv().unwrap();
        assert_eq!((frame.width, frame.height, frame.stride), (3, 3, 12));
        let expected: Vec<u8> = [4..16, 24..36, 44..56].into_iter().flatten().collect();
        assert_eq!(frame.data, expected);
        // The next one waits for the encoder, and then for its time.
        assert_eq!(flags.due_in(), Duration::from_millis(1));
        flags.pending.store(false, Ordering::Release);
        assert!(flags.due_in() > Duration::from_millis(5));
    }

    #[test]
    fn what_shows_nothing_new_is_asked_less_often() {
        let (flags, _received) = flags(60);
        let mut pace = Pace::default();
        assert_eq!(pace.wait(), Duration::ZERO);
        pace.rest(Instant::now(), true, &flags);
        assert_eq!(pace.pause, flags.interval);
        for _ in 0..9 {
            flags.pending.store(true, Ordering::Release);
            pace.rest(Instant::now(), false, &flags);
            assert!(
                !flags.pending.load(Ordering::Acquire),
                "the encoder's place stays taken"
            );
        }
        assert_eq!(pace.pause, PAUSE);
        pace.rest(Instant::now(), true, &flags);
        assert_eq!(pace.pause, flags.interval);
        // Something slow gets as much time off as it took.
        pace.rest(Instant::now() - Duration::from_millis(200), true, &flags);
        assert!(pace.wait() > Duration::from_millis(150));
    }

    /// How many of a hundred pixels differ.
    fn differing(a: &RawFrame, b: &RawFrame) -> f64 {
        assert_eq!((a.width, a.height), (b.width, b.height));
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

    /// The windows on this PC's desktop, each shared this way and by Windows Graphics Capture.
    /// Nothing is shown but a window that is nearly invisible. (Two pictures of a window that
    /// moves differ a little.)
    /// `cargo test -p voice --lib -- --ignored --nocapture windows_are_shared_alone`.
    #[test]
    #[ignore = "looks at the windows on the desktop"]
    fn windows_are_shared_alone() {
        physical_pixels();
        let mut tried = (0, 0);
        for window in Window::enumerate().unwrap() {
            let handle = HWND(window.as_raw_hwnd());
            let Place::Shown { frame, clear } = look(handle) else {
                continue;
            };
            if is_cloaked(handle)
                || window.title().unwrap_or_default().is_empty()
                || frame.right - frame.left < 200
            {
                continue;
            }
            let ours = flags(30);
            let share = match start(handle, ours.0.clone(), false) {
                Ok(share) => share,
                Err(reason) => {
                    println!("{:?} {frame:?}: {reason}", window.process_name());
                    continue;
                }
            };
            let (count, picture, first) = collect(&ours.0, &ours.1, Duration::from_millis(1200));
            drop(share);
            let theirs = flags(30);
            let control = start_item(window, theirs.0.clone(), &AtomicBool::new(false));
            let graphics = control
                .is_ok()
                .then(|| collect(&theirs.0, &theirs.1, Duration::from_millis(500)).1)
                .flatten();
            if let Ok(control) = control {
                let _ = control.stop();
            }
            let picture = picture.expect("no picture");
            let difference = graphics
                .as_ref()
                .filter(|other| (other.width, other.height) == (picture.width, picture.height));
            println!(
                "{:?}: {}x{}, {}, {count} pictures in 1.2 s, the first after {first:?}; {}",
                window.process_name().unwrap_or_default(),
                picture.width,
                picture.height,
                if clear.is_some() { "in the open" } else { "covered" },
                difference.map_or("another size by Windows Graphics Capture".into(), |other| {
                    let clear = other.data.as_chunks::<4>().0.iter().filter(|pixel| pixel[3] < u8::MAX).count();
                    let clear = clear as f64 * 100.0 / f64::from(other.width * other.height);
                    let other = differing(&picture, other);
                    format!("{other:.2} % other pixels than by Windows Graphics Capture ({clear:.2} % see-through)")
                }),
            );
            let Some(spot) = clear else {
                tried.1 += 1;
                continue;
            };
            tried.0 += 1;
            // Something over it: it isn't cut out of the screen any more. (1 of 255 visible.)
            let cover = Cover::over(&frame);
            for (alpha, covers) in [(1, true), (0, false), (1, true)] {
                cover.make(alpha);
                assert_eq!(covered(handle, &frame), covers, "alpha {alpha}");
            }
            drop(cover);
            assert_eq!(
                look(handle),
                Place::Shown {
                    frame,
                    clear: Some(spot)
                }
            );
        }
        println!("{} windows in the open, {} covered", tried.0, tried.1);
        assert!(tried.0 > 0, "no window in the open to try this with");
    }

    /// A small window over another: next to invisible, and the mouse goes through it.
    struct Cover(HWND);

    impl Cover {
        fn over(frame: &RECT) -> Self {
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, SW_SHOWNOACTIVATE, ShowWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
                WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
            };
            let ex = WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_NOACTIVATE
                | WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST;
            let class = windows::core::w!("STATIC");
            // SAFETY: a plain window of the system's STATIC class, this test's own.
            unsafe {
                let window = CreateWindowExW(
                    ex,
                    class,
                    None,
                    WS_POPUP,
                    frame.left + 50,
                    frame.top + 50,
                    60,
                    60,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                let cover = Self(window);
                cover.make(0);
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                cover
            }
        }

        fn make(&self, alpha: u8) {
            // SAFETY: the window above.
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::SetLayeredWindowAttributes(
                    self.0,
                    COLORREF(0),
                    alpha,
                    LWA_ALPHA,
                )
                .unwrap();
            }
        }
    }

    impl Drop for Cover {
        fn drop(&mut self) {
            // SAFETY: the window above, destroyed once.
            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0) };
        }
    }

    /// The desktop copied, against Windows Graphics Capture, on this PC's main screen:
    /// `cargo test -p voice --lib -- --ignored --nocapture a_copied_screen`.
    #[test]
    #[ignore = "looks at the main screen"]
    fn a_copied_screen_is_the_screen() {
        let monitor = Monitor::primary().unwrap();
        let theirs = flags(30);
        let control = start_item(monitor, theirs.0.clone(), &AtomicBool::new(false))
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
        let _ = control.stop();
        println!(
            "one picture in {took:?}: {:.2} % other pixels",
            differing(&still, &graphics)
        );
        assert!(differing(&still, &graphics) < 5.0);
        let ours = flags(30);
        let share = start_screen(monitor, ours.0.clone()).unwrap();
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
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_SHOWNOACTIVATE, ShowWindow, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW,
        };
        let (opened, handle) = sync_channel(1);
        let hanging = std::thread::spawn(move || {
            let (class, ex) = (
                windows::core::w!("STATIC"),
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            );
            // SAFETY: a plain window of the system's STATIC class, this thread's own, off every
            // screen. It answers nothing while the thread sleeps.
            unsafe {
                let window = CreateWindowExW(
                    ex,
                    class,
                    windows::core::w!("hangs"),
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
                std::thread::sleep(Duration::from_secs(4));
                let _ = DestroyWindow(window);
            }
        });
        let window = HWND(handle.recv().unwrap() as *mut _);
        let ours = flags(30);
        let asked = Instant::now();
        let share = start(window, ours.0.clone(), false);
        println!(
            "{:?} after {:?}",
            share.as_ref().map(|_| ()),
            asked.elapsed()
        );
        let stopping = Instant::now();
        drop(share);
        println!("stopped in {:?}", stopping.elapsed());
        assert!(stopping.elapsed() < END_WAIT + Duration::from_millis(500));
        hanging.join().unwrap();
        // Closed by now.
        assert_eq!(look(window), Place::Gone);
    }
}
