// Adapted from Serein (https://github.com/ViceVerse-cz/Serein) at commit a0e72cc,
// file `crates/discord-voice/src/screen/capture_windows.rs`.
// Copyright (c) 2026 Serein contributors. Licensed under MIT OR Apache-2.0; RustCord's
// modifications are under the same terms. See crates/voice/NOTICE.md.
//
// RustCord changes: RustCord's source list (cloaked and desktop windows skipped), frame
// buffers recycled from the encoder, one-frame thumbnails, a failed system-audio loopback
// no longer ends the share, the pointer is drawn by the share instead of by Windows, whole
// screens go through Desktop Duplication on Windows 10, or where Windows Graphics Capture has
// stopped answering (duplication_windows.rs), windows are recorded there by their preview, or
// draw themselves (borderless_windows.rs), and a game whose exclusive fullscreen froze the
// picture is made capturable (fullscreen_windows.rs).
//! Windows Graphics Capture of one monitor or window (via `windows-capture`).
use super::{AudioChunk, NativeSource, RawFrame, Settings, SourceId};
use std::sync::{
    Arc, Mutex, OnceLock, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{Receiver, SyncSender},
};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows_capture::{
    capture::{CaptureControl, Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::{GraphicsCaptureApi, InternalCaptureControl},
    monitor::Monitor,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings as NativeSettings,
    },
    window::Window,
};
// windows-capture's own `windows` (a later version than the crate's), whose
// Direct3D 11 objects its frames come in.
use windows_capture_d3d::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_STAGING,
    ID3D11Texture2D,
};

#[path = "audio_windows.rs"]
mod audio;
#[path = "borderless_windows.rs"]
mod borderless;
#[path = "cursor_windows.rs"]
mod cursor;
#[path = "duplication_windows.rs"]
mod duplication;
#[path = "follow_windows.rs"]
mod follow;
#[path = "fullscreen_windows.rs"]
mod fullscreen;

pub use audio::{note_what_started_this, runs_above, tell_successor};
pub(crate) use audio::{playing as playing_apps, OneApp};
pub(crate) use cursor::Pointer;
pub(crate) use follow::Followed;
pub(crate) use fullscreen::Watch;

const MAX_SOURCES: usize = 64;
const MAX_NAME_BYTES: usize = 256;
const MAX_SOURCE_WIDTH: u32 = 7680;
const MAX_SOURCE_HEIGHT: u32 = 4320;
const MAX_FRAME_WIDTH: u32 = 3840;
const MAX_FRAME_HEIGHT: u32 = 2160;
const MAX_RAW_BYTES: usize = MAX_FRAME_WIDTH as usize * MAX_FRAME_HEIGHT as usize * 4;
/// With what lies beside a window in the picture it draws of itself.
const MAX_SOURCE_BYTES: usize = MAX_SOURCE_WIDTH as usize * MAX_SOURCE_HEIGHT as usize * 4;

fn bounded_name(mut name: String) -> String {
    if name.len() > MAX_NAME_BYTES {
        let mut end = MAX_NAME_BYTES;
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        name.truncate(end);
        name.shrink_to_fit();
    }
    name
}

fn monitor_id(monitor: &Monitor) -> u64 {
    u64::try_from(monitor.as_raw_hmonitor() as usize).unwrap_or(0)
}

fn window_id(window: &Window) -> u64 {
    u64::try_from(window.as_raw_hwnd() as usize).unwrap_or(0)
}

/// Suspended Store apps and other cloaked windows are "visible" but never drawn.
#[allow(unsafe_code)]
fn cloaked(window: &Window) -> bool {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    let mut cloaked = 0u32;
    // SAFETY: DWM writes at most `size_of::<u32>()` bytes into the local it is given; an
    // invalid (already destroyed) window handle only returns an error.
    let result = unsafe {
        DwmGetWindowAttribute(
            HWND(window.as_raw_hwnd()),
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    };
    result.is_ok() && cloaked != 0
}

/// The window's size, or for a minimized one the size it comes back at: a minimized window
/// measures 160x28, and a fullscreen game picked from RustCord is minimized by the switch
/// to RustCord, so a share sized from that would stay 160x28 once the game is back (#409).
fn window_size(window: &Window) -> Option<(u32, u32)> {
    if minimized(window) {
        return restored_size(window);
    }
    let (Ok(width), Ok(height)) = (window.width(), window.height()) else {
        return None;
    };
    u32::try_from(width).ok().zip(u32::try_from(height).ok())
}

#[allow(unsafe_code)]
fn minimized(window: &Window) -> bool {
    // SAFETY: a destroyed window's handle only makes the call return false.
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(HWND(window.as_raw_hwnd())) }
        .as_bool()
}

/// A minimized window's restored size: its normal placement, or the work area of its
/// monitor when it comes back maximized.
#[allow(unsafe_code)]
fn restored_size(window: &Window) -> Option<(u32, u32)> {
    use windows::Win32::{
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        UI::WindowsAndMessaging::{GetWindowPlacement, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED},
    };
    let hwnd = HWND(window.as_raw_hwnd());
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: `placement` is a correctly sized WINDOWPLACEMENT; a stale handle only fails.
    unsafe { GetWindowPlacement(hwnd, &mut placement) }.ok()?;
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let normal = dimensions(placement.rcNormalPosition);
    // SAFETY: the monitor query writes only to the sized local MONITORINFO.
    if !unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) }
        .as_bool()
    {
        return normal;
    }
    restored_dimensions(
        normal,
        placement.flags.contains(WPF_RESTORETOMAXIMIZED),
        dimensions(info.rcMonitor),
        dimensions(info.rcWork),
    )
}

fn restored_dimensions(
    normal: Option<(u32, u32)>,
    maximised: bool,
    monitor: Option<(u32, u32)>,
    work: Option<(u32, u32)>,
) -> Option<(u32, u32)> {
    // Placement has no exclusive-mode flag. Recognise the full monitor, including
    // the temporary extra row used to unfreeze capture, before estimating from work.
    if let (Some((w, h)), Some((width, height))) = (normal, monitor)
        && w == width && (h == height || h.checked_sub(1) == Some(height))
    {
        return monitor;
    }
    if maximised { work.or(normal) } else { normal }
}

fn dimensions(rect: windows::Win32::Foundation::RECT) -> Option<(u32, u32)> {
    let width = rect.right.checked_sub(rect.left)?;
    let height = rect.bottom.checked_sub(rect.top)?;
    (width > 0 && height > 0).then_some((width as u32, height as u32))
}

/// Monitors first, then visible titled windows, as Windows enumerates them.
pub(crate) fn sources() -> Result<Vec<NativeSource>, &'static str> {
    let mut sources = Vec::with_capacity(16);
    for monitor in Monitor::enumerate().map_err(|_| "Displays could not be enumerated")? {
        let (Ok(width), Ok(height)) = (monitor.width(), monitor.height()) else {
            continue;
        };
        if width == 0 || height == 0 || width > MAX_SOURCE_WIDTH || height > MAX_SOURCE_HEIGHT {
            continue;
        }
        let name = monitor
            .name()
            .or_else(|_| monitor.device_string())
            .unwrap_or_else(|_| "Display".to_owned());
        sources.push(NativeSource {
            id: SourceId::Display(monitor_id(&monitor)),
            name: bounded_name(name),
        });
        if sources.len() == MAX_SOURCES {
            return Ok(sources);
        }
    }

    for window in Window::enumerate().map_err(|_| "Windows could not be enumerated")? {
        let Ok(title) = window.title() else {
            continue;
        };
        let Some((width, height)) = window_size(&window) else {
            continue;
        };
        if title.trim().is_empty()
            // The desktop itself (Explorer's shell window) is not an application window.
            || title == "Program Manager"
            || width == 0
            || height == 0
            || width > MAX_SOURCE_WIDTH
            || height > MAX_SOURCE_HEIGHT
            || cloaked(&window)
        {
            continue;
        }
        sources.push(NativeSource {
            id: SourceId::Window(window_id(&window)),
            name: bounded_name(title),
        });
        if sources.len() == MAX_SOURCES {
            break;
        }
    }
    Ok(sources)
}

/// The current native size of a source, or why it cannot be shared.
pub(crate) fn source_size(id: SourceId) -> Result<(u32, u32), &'static str> {
    let size = match id {
        SourceId::Display(id) => {
            let monitor = find_monitor(id)?;
            monitor.width().ok().zip(monitor.height().ok())
        }
        SourceId::Window(id) => window_size(&find_window(id)?),
        SourceId::Camera(_) | SourceId::Portal | SourceId::X11Desktop => None,
    };
    size.filter(|&(width, height)| width > 0 && height > 0)
        .ok_or("Selected source dimensions are unavailable")
}

/// Whether the source is a minimized window, which Windows sends no frames for until it is
/// restored.
#[allow(unsafe_code)]
pub(crate) fn source_minimized(id: SourceId) -> bool {
    let SourceId::Window(id) = id else { return false };
    let Ok(handle) = usize::try_from(id) else { return false };
    // SAFETY: IsIconic returns false for a destroyed HWND. Query just this
    // handle, without enumerating the desktop while waiting for the first frame.
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(HWND(handle as *mut _)) }.as_bool()
}

fn find_monitor(id: u64) -> Result<Monitor, &'static str> {
    Monitor::enumerate()
        .map_err(|_| "Displays could not be enumerated")?
        .into_iter()
        .find(|monitor| monitor_id(monitor) == id)
        .ok_or("Selected display is no longer available")
}

fn find_window(id: u64) -> Result<Window, &'static str> {
    Window::enumerate()
        .map_err(|_| "Windows could not be enumerated")?
        .into_iter()
        .find(|window| window_id(window) == id)
        .ok_or("Selected window is no longer available")
}

#[derive(Clone)]
struct Flags {
    frames: SyncSender<RawFrame>,
    /// Buffers the encoder no longer needs, reused instead of allocating per frame.
    recycle: Option<Arc<Mutex<Receiver<Vec<u8>>>>>,
    stop: Arc<AtomicBool>,
    /// Set for a session that is given up: it opens too late to be used, or its share goes on
    /// another way. Each has its own ([`start_item`]).
    given_up: Arc<AtomicBool>,
    pending: Arc<AtomicBool>,
    next_frame: Instant,
    interval: Duration,
    /// Thumbnails stop after their first frame.
    once: bool,
    /// When the shared picture last changed (not for thumbnails).
    freshness: Option<Arc<fullscreen::Freshness>>,
    /// For a session that records a window's preview instead of the window.
    preview: Option<borderless::Previewed>,
}

impl Flags {
    /// How long until `due` can be true, for whoever takes the pictures instead of being
    /// handed them.
    fn due_in(&self) -> Duration {
        if self.pending.load(Ordering::Acquire) {
            return Duration::from_millis(1);
        }
        self.next_frame.saturating_duration_since(Instant::now() + Duration::from_millis(2))
    }

    /// Whether a picture that just arrived should go out: the frame rate allows it and the
    /// encoder took the last one. A `true` holds the encoder's slot until `deliver`.
    fn due(&mut self) -> bool {
        let now = Instant::now();
        if now + Duration::from_millis(2) < self.next_frame
            || self.pending.swap(true, Ordering::AcqRel)
        {
            return false;
        }
        self.next_frame = (self.next_frame + self.interval).max(now + self.interval / 2);
        true
    }

    /// Hands on a BGRA picture whose rows lie `stride` bytes apart. An error ends the capture.
    fn deliver(
        &mut self,
        source: &[u8],
        stride: usize,
        width: u32,
        height: u32,
    ) -> Result<(), &'static str> {
        let delivered = self.copy_out(source, stride, width, height);
        if delivered.is_err() {
            self.stop.store(true, Ordering::Release);
        }
        delivered
    }

    fn copy_out(
        &mut self,
        source: &[u8],
        stride: usize,
        width: u32,
        height: u32,
    ) -> Result<(), &'static str> {
        let (row_bytes, data_len) = frame_bytes(width, height)?;
        // (What lies between the rows needn't be there after the last one.)
        let source_len = stride
            .checked_mul(height as usize - 1)
            .and_then(|before| before.checked_add(row_bytes))
            .ok_or("Captured frame stride is invalid")?;
        if stride < row_bytes || source_len > MAX_SOURCE_BYTES {
            return Err("Captured frame stride exceeds the 4K limit");
        }
        if source.len() < source_len {
            return Err("Captured frame buffer is incomplete");
        }
        let mut data = self
            .recycle
            .as_ref()
            .and_then(|recycle| recycle.try_lock().ok()?.try_recv().ok())
            .unwrap_or_default();
        data.clear();
        data.reserve_exact(data_len);
        for row in source[..source_len].chunks(stride) {
            data.extend_from_slice(&row[..row_bytes]);
        }
        // (The pointer isn't in it yet: one moving over a frozen game is no new picture.)
        if let Some(freshness) = &self.freshness {
            freshness.record(&data, width, height);
        }
        let frame = RawFrame {
            width,
            height,
            stride: row_bytes,
            data,
        };
        let frame = match &self.preview {
            Some(preview) => preview.first_look(frame, &self.pending),
            None => Some(frame),
        };
        if let Some(frame) = frame {
            self.pass_on(frame);
        }
        Ok(())
    }

    /// Passes on a picture that holds the encoder's slot. (Not one of a session that was given
    /// up while it was read.)
    fn pass_on(&self, frame: RawFrame) {
        if self.given_up.load(Ordering::Acquire) || self.frames.try_send(frame).is_err() {
            self.pending.store(false, Ordering::Release);
        }
    }
}

/// How many of a frame's rows go out: all of them, but for one or two rows past the 4K
/// limit. A 4K game's window is one row past it while fullscreen.rs keeps it a pixel taller,
/// and that row is off its screen.
fn rows_within_limit(width: u32, height: u32) -> u32 {
    let row_bytes = width as usize * 4;
    if row_bytes == 0 {
        return height;
    }
    let fit = u32::try_from(MAX_RAW_BYTES / row_bytes).unwrap_or(u32::MAX);
    if height > fit && height - fit <= 2 {
        fit
    } else {
        height
    }
}

/// A frame's row length and size in bytes, within the 4K limit.
fn frame_bytes(width: u32, height: u32) -> Result<(usize, usize), &'static str> {
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or("Captured frame dimensions are invalid")?;
    let data_len = row_bytes
        .checked_mul(height as usize)
        .ok_or("Captured frame dimensions are invalid")?;
    // 4K's pixels in any shape: a screen turned to portrait is taller than 2160.
    if width == 0 || height == 0 || data_len > MAX_RAW_BYTES {
        return Err("Captured frame exceeds the 4K limit");
    }
    Ok((row_bytes, data_len))
}

struct Handler {
    flags: Flags,
    /// The processor-readable copy of the frames, kept while they keep their size and
    /// format: `Frame::buffer` makes one the size of the frame for every frame (8 MB at
    /// 1080p, 33 MB at 4K) and drops it, and Direct3D 11 frees what is dropped only
    /// later (#276). The Desktop Duplication path keeps one the same way.
    staging: Option<Staging>,
}

struct Staging {
    texture: ID3D11Texture2D,
    width: u32,
    height: u32,
    format: i32,
}

impl Handler {
    /// Copies the frame into the staging texture and hands on its first `rows` rows.
    #[allow(unsafe_code)] // Direct3D 11 calls on the frame's own device and context.
    fn read(&mut self, frame: &Frame, rows: u32) -> Result<(), &'static str> {
        const UNREADABLE: &str = "Captured frame could not be read";
        let (width, height) = (frame.width(), frame.height());
        let rows = rows.min(height);
        let format = frame.desc().Format.0;
        let reusable = self.staging.as_ref().is_some_and(|staging| {
            (staging.width, staging.height, staging.format) == (width, height, format)
        });
        if !reusable {
            self.staging = None;
            let mut desc = *frame.desc();
            desc.MipLevels = 1;
            desc.ArraySize = 1;
            desc.SampleDesc.Count = 1;
            desc.SampleDesc.Quality = 0;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            let mut texture = None;
            // SAFETY: a plain staging texture description, for the frame's own device.
            unsafe { frame.device().CreateTexture2D(&desc, None, Some(&mut texture)) }
                .map_err(|_| UNREADABLE)?;
            let texture = texture.ok_or(UNREADABLE)?;
            self.staging = Some(Staging {
                texture,
                width,
                height,
                format,
            });
        }
        let staging = &self.staging.as_ref().ok_or(UNREADABLE)?.texture;
        let context = frame.device_context();
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures are the frame's device's, of the same size and format, and
        // the staging one isn't mapped (each Map below has its Unmap).
        unsafe {
            context.CopyResource(staging, frame.as_raw_texture());
            context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .map_err(|_| UNREADABLE)?;
        let stride = mapped.RowPitch as usize;
        let delivered = if mapped.pData.is_null() {
            Err(UNREADABLE)
        } else {
            // SAFETY: Map gives `RowPitch` readable bytes for each of the texture's rows,
            // until the Unmap below.
            let source = unsafe {
                std::slice::from_raw_parts(mapped.pData.cast::<u8>(), stride * rows as usize)
            };
            self.flags.deliver(source, stride, width, rows)
        };
        // SAFETY: mapped above. Then the work is sent on (Direct3D 11 frees what was
        // released only when its context is flushed).
        unsafe {
            context.Unmap(staging, 0);
            context.Flush();
        }
        delivered
    }
}

impl GraphicsCaptureApiHandler for Handler {
    type Flags = Flags;
    type Error = &'static str;

    fn new(context: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self {
            flags: context.flags,
            staging: None,
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        control: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        if self.flags.stop.load(Ordering::Acquire) || self.flags.given_up.load(Ordering::Acquire) {
            control.stop();
            return Ok(());
        }
        if let Some(freshness) = &self.flags.freshness {
            freshness.arrived();
        }
        if self.flags.preview.as_ref().is_some_and(|preview| !preview.shows_it()) || !self.flags.due() {
            return Ok(());
        }
        let width = frame.width();
        let rows = rows_within_limit(width, frame.height());
        if let Err(error) = frame_bytes(width, rows) {
            self.flags.stop.store(true, Ordering::Release);
            control.stop();
            return Err(error);
        }
        if let Err(error) = self.read(frame, rows) {
            self.flags.stop.store(true, Ordering::Release);
            return Err(error);
        }
        if self.flags.once {
            control.stop();
        }
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        if let Some(preview) = &self.flags.preview {
            preview.close();
        } else if !self.flags.given_up.load(Ordering::Acquire) {
            self.flags.stop.store(true, Ordering::Release);
        }
        Ok(())
    }
}

pub(crate) struct Capture {
    started: Option<Started>,
    audio: Option<audio::Audio>,
    /// Until the share takes it: what unfreezes a game in exclusive fullscreen.
    watch: Option<Watch>,
    /// Until the share takes it: the pointer to draw into the pictures.
    pointer: Option<Pointer>,
}

/// Windows Graphics Capture recording a source.
struct Recording {
    control: CaptureControl<Handler, &'static str>,
    given_up: Arc<AtomicBool>,
}

impl Recording {
    fn stop(self) {
        let _ = self.control.stop();
    }

    /// Stops it, and the share goes on another way.
    fn give_up(self) {
        // (So that its end isn't taken for the share's.)
        self.given_up.store(true, Ordering::Release);
        self.stop();
    }
}

/// A running capture, in one of three ways.
enum Started {
    Graphics(Recording),
    Duplication(duplication::Duplication),
    Borderless(borderless::Borderless),
}

impl Started {
    /// Whether Windows draws the pointer into the pictures. RustCord asks it not to: it is
    /// missing from games that present through independent flip. Windows versions before that
    /// setting always draw it, and a second pointer would cancel out the inverting text cursor.
    fn has_pointer(&self) -> bool {
        matches!(self, Started::Graphics(_))
            && !GraphicsCaptureApi::is_cursor_settings_supported().unwrap_or(false)
    }

    fn stop(self) {
        match self {
            Started::Graphics(recording) => recording.stop(),
            // Dropping it ends its thread.
            Started::Duplication(duplication) => drop(duplication),
            Started::Borderless(window) => drop(window),
        }
    }
}

/// What one capture session needs besides its settings.
pub(crate) struct Outputs {
    pub frames: SyncSender<RawFrame>,
    pub recycle: Receiver<Vec<u8>>,
    pub audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    /// Set by capture when the source closes or fails.
    pub stop: Arc<AtomicBool>,
    /// Secure stream media (gates system audio).
    pub ready: Arc<AtomicBool>,
    pub audio_epoch: Arc<AtomicU64>,
    /// Told when there is a picture and no sound for it, or not the one meant.
    pub sound: Arc<crate::stats::SoundNotices>,
    /// A frame the encoder has not taken yet; capture skips frames meanwhile.
    pub pending: Arc<AtomicBool>,
    /// The worker's cancellation: a stopped share gives up a pending consent wait.
    pub cancel: Arc<AtomicBool>,
}

impl Capture {
    pub(crate) fn start(settings: Settings, outputs: Outputs) -> Result<Self, &'static str> {
        if settings.width == 0
            || settings.height == 0
            || settings.width > MAX_FRAME_WIDTH
            || settings.height > MAX_FRAME_HEIGHT
            || settings.fps == 0
        {
            return Err("Invalid screen capture settings");
        }
        let Outputs {
            frames,
            recycle,
            audio,
            stop,
            ready,
            audio_epoch,
            sound,
            pending,
            cancel,
        } = outputs;
        let freshness = Arc::new(fullscreen::Freshness::new());
        let flags = Flags {
            frames,
            recycle: Some(Arc::new(Mutex::new(recycle))),
            stop,
            given_up: Arc::default(),
            pending,
            next_frame: Instant::now(),
            interval: Duration::from_secs_f64(1.0 / f64::from(settings.fps)),
            once: false,
            freshness: Some(freshness.clone()),
            preview: None,
        };
        let mut shared = audio::Shared::Screen;
        let (started, target) = match settings.source {
            SourceId::Display(id) => {
                let monitor = find_monitor(id)?;
                let target = monitor.pointer_target();
                (start_display(monitor, flags, &cancel)?, target)
            }
            SourceId::Window(id) => {
                let window = find_window(id)?;
                let target = window.pointer_target();
                shared = audio::Shared::Window(audio::app_of(HWND(window.as_raw_hwnd())));
                (start_window(window, flags, &cancel)?, target)
            }
            SourceId::Camera(_) => return Err("A camera is not a screen source"),
            SourceId::Portal | SourceId::X11Desktop => {
                return Err("That source can't be shared on Windows");
            }
        };
        // System audio is best effort: without it (older Windows, no output device) the
        // video share continues and the transport sends no soundshare packets.
        let audio = audio.and_then(|send| {
            audio::Audio::start(send, ready, audio_epoch, shared, sound.clone())
                .inspect_err(|error| {
                    log::warn!("Go Live: sharing without system audio ({error})");
                    sound.silent();
                })
                .ok()
        });
        let pointer = (settings.cursor && !started.has_pointer()).then(|| Pointer::new(target));
        Ok(Capture {
            started: Some(started),
            audio,
            watch: Some(Watch::new(target, freshness)),
            pointer,
        })
    }

    /// Whether Windows Graphics Capture brings its pictures (not Desktop Duplication).
    pub(crate) fn by_graphics_capture(&self) -> bool {
        matches!(self.started, Some(Started::Graphics(_)))
    }

    /// What unfreezes a game in exclusive fullscreen, for the share to run (once).
    pub(crate) fn take_watch(&mut self) -> Option<Watch> {
        self.watch.take()
    }

    /// The pointer, for the share to draw into the pictures; `None` if it is in them already or
    /// not wanted.
    pub(crate) fn take_pointer(&mut self) -> Option<Pointer> {
        self.pointer.take()
    }
}

trait Item:
    TryInto<windows_capture::settings::GraphicsCaptureItemType> + Send + Copy + 'static
{
    fn dimensions(&self) -> Option<(u32, u32)>;
    /// Converts the source once, so Windows can answer with its permission decision.
    fn probe(&self) -> Result<(), &'static str>;
    /// Whether Windows takes it.
    fn taken(&self) -> bool {
        TryInto::<windows_capture::settings::GraphicsCaptureItemType>::try_into(*self).is_ok()
    }
    fn pointer_target(&self) -> cursor::Target;
}

impl Item for Monitor {
    fn dimensions(&self) -> Option<(u32, u32)> {
        self.width().ok().zip(self.height().ok())
    }
    fn probe(&self) -> Result<(), &'static str> {
        <Monitor as TryInto<windows_capture::settings::GraphicsCaptureItemType>>::try_into(*self)
            .map(|_| ())
            .map_err(|error| capture_refusal(error.code().0 as u32, "Screen capture could not be started"))
    }
    fn pointer_target(&self) -> cursor::Target {
        cursor::Target::Display(windows::Win32::Graphics::Gdi::HMONITOR(self.as_raw_hmonitor()))
    }
}

impl Item for Window {
    fn dimensions(&self) -> Option<(u32, u32)> {
        window_size(self)
    }
    fn probe(&self) -> Result<(), &'static str> {
        <Window as TryInto<windows_capture::settings::GraphicsCaptureItemType>>::try_into(*self)
            .map(|_| ())
            .map_err(|error| capture_refusal(error.code().0 as u32, NOT_THIS_WINDOW))
    }
    fn pointer_target(&self) -> cursor::Target {
        cursor::Target::Window(windows::Win32::Foundation::HWND(self.as_raw_hwnd()))
    }
}

/// A whole screen. On Windows 10 it goes through Desktop Duplication, as Windows Graphics
/// Capture draws a border around it there that nothing turns off; Windows Graphics Capture
/// takes over where Desktop Duplication can't be used. On Windows 11 it is the other way
/// round: Desktop Duplication takes over where Windows Graphics Capture doesn't answer.
fn start_display(monitor: Monitor, flags: Flags, cancel: &AtomicBool) -> Result<Started, &'static str> {
    if draws_border() {
        match duplicate(monitor, flags.clone(), cancel) {
            Ok(started) => return Ok(started),
            Err(reason) => log::info!("Go Live: Desktop Duplication unavailable ({reason}), using Windows Graphics Capture"),
        }
    }
    let refused = match start_item(monitor, flags.clone(), cancel) {
        Ok(started) => return Ok(Started::Graphics(started)),
        Err(Refused::Because(reason)) if !draws_border() || cancel.load(Ordering::Acquire) => return Err(reason),
        Err(refused) => refused.reason(STUCK),
    };
    // (On Windows 10 what is left is for graphics cards too old for either, #727.)
    let otherwise = if draws_border() {
        borderless::start_screen(monitor, flags, cancel).map(Started::Borderless)
    } else {
        duplicate(monitor, flags, cancel)
    };
    otherwise.map_err(|reason| {
        log::warn!("Go Live: the screen can't be shared any other way either ({reason})");
        refused
    })
}

/// A single window. On Windows 10 by its preview, for the border Windows Graphics Capture draws
/// there as well, and on Windows 11 if it doesn't take the window itself. Where it can't be used
/// or doesn't answer, the window draws itself. (Never the whole screen in the window's place: that
/// would show more than was picked.)
fn start_window(window: Window, flags: Flags, cancel: &AtomicBool) -> Result<Started, &'static str> {
    use borderless::Way;
    let without = |way| {
        borderless::start(HWND(window.as_raw_hwnd()), flags.clone(), way, cancel)
            .map(Started::Borderless)
            .inspect_err(|reason| log::info!("Go Live: the window can't be shared that way ({way:?}: {reason})"))
    };
    let preview_first = draws_border();
    if preview_first && let Ok(started) = without(Way::Preview) {
        return Ok(started);
    }
    let refused = match start_item(window, flags.clone(), cancel) {
        Ok(started) => return Ok(Started::Graphics(started)),
        Err(refused) => refused,
    };
    let otherwise = match refused {
        // (What the privacy settings forbid stays forbidden.)
        Refused::Because(reason) if reason == DENIED || cancel.load(Ordering::Acquire) => Err(reason),
        Refused::Because(NOT_THIS_WINDOW) if !preview_first => without(Way::Preview).or_else(|_| without(Way::Drawn)),
        // (Anything else, on a graphics card too old for it for example, #727.)
        Refused::Because(_) | Refused::NoAnswer => without(Way::Drawn),
    };
    otherwise.map_err(|_| refused.reason(STUCK_WINDOW))
}

/// Whether Windows Graphics Capture draws a border that nothing turns off: on Windows 10.
fn draws_border() -> bool {
    stay_loaded();
    !GraphicsCaptureApi::is_border_settings_supported().unwrap_or(false)
}

/// Keeps Windows Graphics Capture loaded from its first use on. The `windows` crate remembers
/// where it is, and Windows unloads it once no thread uses it any more: the next use then
/// crashed. (RustCord's own window keeps it loaded, too.) It also lets every thread use it.
#[allow(unsafe_code)]
fn stay_loaded() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: Counts one more user of the multithreaded apartment, which there is from then on.
    ONCE.call_once(|| {
        let _ = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() };
    });
}

/// A whole screen through Desktop Duplication. It may have to wait: a share that is just ending
/// still holds the screen for a moment.
fn duplicate(monitor: Monitor, flags: Flags, cancel: &AtomicBool) -> Result<Started, &'static str> {
    let Some((width, height)) = monitor.dimensions() else {
        return Err("Selected source dimensions are unavailable");
    };
    if width == 0 || height == 0 || width > MAX_SOURCE_WIDTH || height > MAX_SOURCE_HEIGHT {
        return Err("Selected source exceeds the capture limit");
    }
    let screen = windows::Win32::Graphics::Gdi::HMONITOR(monitor.as_raw_hmonitor());
    let asked = Instant::now();
    loop {
        match duplication::start(screen, flags.clone()) {
            Ok(duplication) => return Ok(Started::Duplication(duplication)),
            Err(duplication::Error::Lost | duplication::Error::Held)
                if asked.elapsed() < SCREEN_WAIT && !cancel.load(Ordering::Acquire) =>
            {
                std::thread::sleep(CONSENT_POLL);
            }
            Err(error) => return Err(error.reason()),
        }
    }
}

/// How long Windows Graphics Capture gets to open a session; a working one takes well under a
/// second. Its service can get stuck (#750): opening a session then never returns, in any
/// application, and a share would stay black for whoever watches it, without an error.
pub(crate) const ANSWER_WAIT: Duration = Duration::from_secs(4);
/// How long a preview's window may take to be listed by Alt + Tab. Windows 10 records no other
/// windows, and lists a new one only a moment after it is shown.
const LISTED_WAIT: Duration = Duration::from_secs(2);
/// For how long it isn't asked again after that: each unanswered try leaves a thread behind in
/// Windows' call.
const STUCK_KEPT: Duration = Duration::from_secs(30);
/// How long a share waits for its screen to be free for Desktop Duplication.
const SCREEN_WAIT: Duration = Duration::from_secs(2);
const STUCK: &str = "Windows' screen capture isn't responding. Restart your PC and try again.";
const STUCK_WINDOW: &str =
    "Windows' screen capture isn't responding. Share your whole screen instead, or restart your PC.";

/// When Windows Graphics Capture last gave no answer.
static NO_ANSWER: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether it gave none a moment ago.
fn stuck() -> bool {
    NO_ANSWER.lock().unwrap_or_else(PoisonError::into_inner).is_some_and(|at| at.elapsed() < STUCK_KEPT)
}

/// Windows Graphics Capture doesn't answer, or opened a session that brings nothing.
pub(crate) fn no_answer() {
    log::warn!("Go Live: Windows Graphics Capture isn't responding on this PC");
    *NO_ANSWER.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
}

/// For a source it was capturing until a moment ago, it is worth asking.
pub(crate) fn ask_again() {
    *NO_ANSWER.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Why a session didn't open.
enum Refused {
    /// Windows says no, or the source can't be captured.
    Because(&'static str),
    /// Windows doesn't answer (see [`ANSWER_WAIT`]).
    NoAnswer,
}

impl Refused {
    fn reason(self, no_answer: &'static str) -> &'static str {
        match self {
            Refused::Because(reason) => reason,
            Refused::NoAnswer => no_answer,
        }
    }
}

impl From<&'static str> for Refused {
    fn from(reason: &'static str) -> Self {
        Refused::Because(reason)
    }
}

/// What `work`, on a thread of its own, returns within `limit`. If it takes longer (or `cancel`
/// is set meanwhile) it is left behind, and what it returns after all goes to `late`.
fn within<T: Send + 'static>(
    limit: Duration,
    cancel: &AtomicBool,
    work: impl FnOnce() -> T + Send + 'static,
    late: impl FnOnce(T) + Send + 'static,
) -> Option<T> {
    let (done, finished) = std::sync::mpsc::sync_channel(0);
    std::thread::Builder::new()
        .name("rustcord-capture-open".into())
        .spawn(move || {
            if let Err(unwanted) = done.send(work()) {
                late(unwanted.0);
            }
        })
        .ok()?;
    let asked = Instant::now();
    while asked.elapsed() < limit && !cancel.load(Ordering::Acquire) {
        match finished.recv_timeout(CONSENT_POLL) {
            Ok(value) => return Some(value),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}

fn start_item<T: Item>(
    item: T,
    flags: Flags,
    cancel: &AtomicBool,
) -> Result<Recording, Refused> {
    if cancel.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    let Some((width, height)) = item.dimensions() else {
        return Err("Selected source dimensions are unavailable".into());
    };
    if width == 0 || height == 0 || width > MAX_SOURCE_WIDTH || height > MAX_SOURCE_HEIGHT {
        return Err("Selected source exceeds the capture limit".into());
    }
    if stuck() {
        return Err(Refused::NoAnswer);
    }
    stay_loaded();
    // Windows 11 keeps a per-application consent; asking shows its prompt once and lists the app
    // in Settings. The answer isn't final (see `request_access`): the item and session below are.
    request_access(cancel)?;
    // (See `Started::has_pointer`.)
    let cursor = if GraphicsCaptureApi::is_cursor_settings_supported().unwrap_or(false) {
        CursorCaptureSettings::WithoutCursor
    } else {
        CursorCaptureSettings::Default
    };
    // An unset interval lets Windows batch pointer-only updates away from the frame rate.
    let minimum_update =
        if GraphicsCaptureApi::is_minimum_update_interval_supported().unwrap_or(false) {
            MinimumUpdateIntervalSettings::Custom(Duration::from_millis(1))
        } else {
            MinimumUpdateIntervalSettings::Default
        };
    // (Its own: if this one is given up, what shares the source instead goes on.)
    let given_up = Arc::new(AtomicBool::new(false));
    let flags = Flags { given_up: given_up.clone(), ..flags };
    let may_be_listed_late = flags.preview.is_some();
    let native = NativeSettings::new(
        item,
        cursor,
        if draws_border() {
            DrawBorderSettings::Default
        } else {
            DrawBorderSettings::WithoutBorder
        },
        SecondaryWindowSettings::Default,
        minimum_update,
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        flags,
    );
    let unwanted = given_up.clone();
    let open = move || {
        let asked = Instant::now();
        let waits = || asked.elapsed() < LISTED_WAIT && !unwanted.load(Ordering::Acquire);
        while may_be_listed_late && waits() && !item.taken() {
            std::thread::sleep(CONSENT_POLL);
        }
        if unwanted.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        // The item conversion can still refuse the source (a protected window, for example).
        item.probe()?;
        Handler::start_free_threaded(native).map_err(|error| start_failure(&error))
    };
    let opened = within(ANSWER_WAIT, cancel, open, |late| {
        if let Ok(control) = late {
            let _ = control.stop();
        }
    });
    match opened {
        Some(Ok(control)) => Ok(Recording { control, given_up }),
        Some(Err(reason)) => Err(reason.into()),
        None => {
            given_up.store(true, Ordering::Release);
            if cancel.load(Ordering::Acquire) {
                return Err(CANCELLED.into());
            }
            no_answer();
            Err(Refused::NoAnswer)
        }
    }
}

/// One still of a source: its first captured frame, within half a second. On Windows 10 neither
/// of Windows' captures is started for it: one would draw its border around every source in the
/// list, the other holds the screen a share may be about to start with.
pub(crate) fn thumbnail(id: SourceId) -> Option<RawFrame> {
    // (Waiting for one would only hold up the others.)
    if source_minimized(id) {
        return None;
    }
    let (send, frames) = std::sync::mpsc::sync_channel(1);
    let stop = Arc::new(AtomicBool::new(false));
    let flags = Flags {
        frames: send,
        recycle: None,
        stop: stop.clone(),
        given_up: Arc::default(),
        pending: Arc::new(AtomicBool::new(false)),
        next_frame: Instant::now(),
        interval: Duration::from_millis(1),
        once: true,
        freshness: None,
        preview: None,
    };
    if draws_border() {
        let drawn = match id {
            SourceId::Display(id) => borderless::screen_still(find_monitor(id).ok()?, flags),
            SourceId::Window(id) => borderless::still(HWND(find_window(id).ok()?.as_raw_hwnd()), flags),
            _ => false,
        };
        return frames.try_recv().ok().filter(|_| drawn);
    }
    let cancel = AtomicBool::new(false);
    let started = match id {
        SourceId::Display(id) => start_display(find_monitor(id).ok()?, flags, &cancel),
        SourceId::Window(id) => start_item(find_window(id).ok()?, flags, &cancel)
            .map(Started::Graphics)
            .map_err(|refused| refused.reason(STUCK_WINDOW)),
        SourceId::Camera(_) | SourceId::Portal | SourceId::X11Desktop => return None,
    }
    .ok()?;
    let frame = frames.recv_timeout(Duration::from_millis(500)).ok();
    stop.store(true, Ordering::Release);
    started.stop();
    frame
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.audio.take();
        if let Some(started) = self.started.take() {
            started.stop();
        }
    }
}

/// `E_ACCESSDENIED`; Windows 11's "Screenshots and screen recording" privacy setting returns it.
const ACCESS_DENIED: u32 = 0x8007_0005;
/// Windows 11 blocks programmatic capture for applications the owner has not allowed.
const DENIED: &str = "Windows blocked screen capture for this app; allow it in Settings, Privacy & security, Screenshots and screen recording";
const CANCELLED: &str = "Screen sharing was cancelled";
/// How often a pending consent wait checks whether the share was cancelled.
const CONSENT_POLL: Duration = Duration::from_millis(50);
/// How long someone has to answer Windows' prompt before the capture is tried anyway.
const CONSENT_WAIT: Duration = Duration::from_secs(30);

/// Asks Windows for the programmatic capture consent, and for leaving out the border it draws
/// around what is captured, once per process.
///
/// The calls show the system prompts where Windows has them and list the app on two Settings
/// pages ("Screenshots and screen recording", and "Screenshot borders": without an entry there,
/// Windows may draw the border whatever the capture asks for); the wait stays cancellable so a
/// share stopped while a prompt is open releases the worker at once. Its answer is only advice:
/// an unpackaged executable can be told it is denied (by its own switch or the whole PC's) while
/// Windows still lets it capture, and Discord shares without asking at all. So a share only
/// stops when the capture item or session itself is refused, and that refusal still names the
/// setting.
fn request_access(stop: &AtomicBool) -> Result<(), &'static str> {
    use windows::Graphics::Capture::{GraphicsCaptureAccess, GraphicsCaptureAccessKind};
    use windows_future::AsyncStatus;
    static ASKED: OnceLock<()> = OnceLock::new();
    if ASKED.get().is_some() {
        return Ok(());
    }
    let ask = || {
        let asked = Instant::now();
        for kind in [GraphicsCaptureAccessKind::Programmatic, GraphicsCaptureAccessKind::Borderless] {
            // Builds without the consent API report their decision through the capture item instead.
            let Ok(operation) = GraphicsCaptureAccess::RequestAccessAsync(kind) else { return };
            while operation.Status() == Ok(AsyncStatus::Started) && asked.elapsed() < CONSENT_WAIT {
                std::thread::sleep(CONSENT_POLL);
            }
        }
    };
    within(CONSENT_WAIT, stop, ask, |()| {});
    if stop.load(Ordering::Acquire) {
        return Err(CANCELLED);
    }
    let _ = ASKED.set(());
    Ok(())
}

/// Windows hands out no picture of some windows (a few games' among them), whatever the
/// privacy settings say.
const NOT_THIS_WINDOW: &str =
    "Windows doesn't let this window be shared. Share your whole screen instead.";

/// The item conversion is the first place Windows reports the privacy decision; any other
/// refusal is `otherwise`, with Windows' own code in the log.
fn capture_refusal(code: u32, otherwise: &'static str) -> &'static str {
    log::warn!("Go Live: Windows refused the source (0x{code:08x})");
    if code == ACCESS_DENIED {
        DENIED
    } else {
        otherwise
    }
}

fn start_failure(
    error: &windows_capture::capture::GraphicsCaptureApiError<&'static str>,
) -> &'static str {
    use windows_capture::{capture::GraphicsCaptureApiError as Error, graphics_capture_api};
    match error {
        Error::GraphicsCaptureApiError(graphics_capture_api::Error::WindowsError(windows))
            if windows.code().0 as u32 == ACCESS_DENIED =>
        {
            DENIED
        }
        Error::DirectXError(_) => "The graphics driver could not start screen capture",
        Error::FailedToInitWinRT
        | Error::FailedToCreateDispatcherQueueController
        | Error::FailedToShutdownDispatcherQueue
        | Error::FailedToSetDispatcherQueueCompletedHandler
        | Error::FailedToRunMessageLoop
        | Error::FailedToStartCaptureThread
        | Error::FailedToJoinThread => "Windows could not start its screen-capture service",
        Error::ItemConvertFailed => "The selected screen or window cannot be captured",
        Error::GraphicsCaptureApiError(graphics_capture_api::Error::Unsupported) => {
            "Windows Graphics Capture is unavailable on this Windows build"
        }
        Error::GraphicsCaptureApiError(_) => "Windows refused to start screen capture",
        Error::NewHandlerError(_) | Error::FrameHandlerError(_) => {
            "Screen capture could not be started"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_that_never_returns_is_given_up() {
        let going = AtomicBool::new(false);
        assert_eq!(within(Duration::from_secs(5), &going, || 7, |_| ()), Some(7));
        // It returns after all, much later: what it opened is closed again.
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (closed, late) = std::sync::mpsc::channel();
        let asked = Instant::now();
        let work = move || {
            let _ = held.recv();
            9
        };
        assert_eq!(within(Duration::from_millis(100), &going, work, move |n| closed.send(n).unwrap()), None);
        assert!(asked.elapsed() < Duration::from_secs(5));
        release.send(()).unwrap();
        assert_eq!(late.recv_timeout(Duration::from_secs(5)), Ok(9));
        // A share stopped meanwhile doesn't wait.
        let asked = Instant::now();
        let slow = || std::thread::sleep(Duration::from_millis(600));
        assert_eq!(within(Duration::from_secs(5), &AtomicBool::new(true), slow, |()| ()), None);
        assert!(asked.elapsed() < Duration::from_millis(500));
    }

    /// A source that Windows never answers about.
    #[derive(Clone, Copy)]
    struct Stuck;

    impl TryFrom<Stuck> for windows_capture::settings::GraphicsCaptureItemType {
        type Error = &'static str;
        fn try_from(_: Stuck) -> Result<Self, Self::Error> {
            Err("nobody gets this far")
        }
    }

    impl Item for Stuck {
        fn dimensions(&self) -> Option<(u32, u32)> {
            Some((640, 480))
        }
        fn probe(&self) -> Result<(), &'static str> {
            std::thread::sleep(ANSWER_WAIT * 2);
            Err("too late")
        }
        fn pointer_target(&self) -> cursor::Target {
            cursor::Target::Window(HWND::default())
        }
    }

    /// Windows' capture service stuck (#750), on this PC's main screen and a window there:
    /// `cargo test -p voice --lib -- --ignored --nocapture stuck_service`.
    #[test]
    #[ignore]
    fn a_stuck_service_still_shares_screens_and_windows() {
        let (monitor, going) = (Monitor::primary().unwrap(), AtomicBool::new(false));
        let (flags, received, stop) = test_flags(false, 30);
        let refused = start_item(Stuck, flags.clone(), &going).map(|_| ());
        assert!(matches!(refused, Err(Refused::NoAnswer)));
        // (Giving that one up says nothing about what shares the source instead.)
        let asked = Instant::now();
        let started = start_display(monitor, flags.clone(), &going).unwrap();
        assert!(matches!(started, Started::Duplication(_)));
        let picture = received.recv_timeout(Duration::from_secs(2)).expect("no picture");
        println!("{}x{} after {:?}", picture.width, picture.height, asked.elapsed());
        assert!(picture.data.as_chunks::<4>().0.iter().any(|p| p[..3] != [0, 0, 0]), "a black picture");
        started.stop();
        assert!(!stop.load(Ordering::Acquire));
        flags.pending.store(false, Ordering::Release);
        let shared = |window: &Window| {
            let wide = window_size(window).is_some_and(|(width, _)| width > 300);
            wide && !cloaked(window) && !minimized(window) && window.title().is_ok_and(|title| !title.is_empty())
        };
        let window = Window::enumerate().unwrap().into_iter().find(shared).expect("no window to share");
        let refused = start_item(window, flags.clone(), &going).map(|_| ()).map_err(|r| r.reason(STUCK_WINDOW));
        assert_eq!(refused, Err(STUCK_WINDOW));
        let asked = Instant::now();
        let started = start_window(window, flags, &going).unwrap();
        assert!(matches!(started, Started::Borderless(_)));
        let picture = received.recv_timeout(Duration::from_secs(2)).expect("no picture of the window");
        println!("a window, {}x{} after {:?}", picture.width, picture.height, asked.elapsed());
        started.stop();
        assert!(!stop.load(Ordering::Acquire));
        *NO_ANSWER.lock().unwrap() = None;
    }

    fn test_flags(
        once: bool,
        fps: u32,
    ) -> (Flags, Receiver<RawFrame>, Arc<AtomicBool>) {
        let (frames, received) = std::sync::mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let flags = Flags {
            frames,
            recycle: None,
            stop: stop.clone(),
            given_up: Arc::default(),
            pending: Arc::new(AtomicBool::new(false)),
            next_frame: Instant::now(),
            interval: Duration::from_secs(1) / fps,
            once,
            freshness: None,
            preview: None,
        };
        (flags, received, stop)
    }

    /// Desktop Duplication (Windows 10's way for a whole screen) against Windows Graphics
    /// Capture, on this PC's main screen (on Windows 10, Windows draws its capture border
    /// around it for a moment):
    /// `cargo test -p voice --lib -- --ignored --nocapture desktop_duplication`.
    #[test]
    #[ignore]
    fn desktop_duplication_matches_graphics_capture() {
        let monitor = Monitor::primary().unwrap();
        let screen = windows::Win32::Graphics::Gdi::HMONITOR(monitor.as_raw_hmonitor());

        // Both ways at once, compared frame by frame: whatever moves on the screen (a video, a
        // clock) differs between two pictures taken apart, so the closest pair counts.
        let differing = |a: &RawFrame, b: &RawFrame| {
            let n = (a.data.as_chunks::<4>().0.iter())
                .zip(b.data.as_chunks::<4>().0)
                .filter(|(x, y)| x[..3].iter().zip(&y[..3]).any(|(p, q)| p.abs_diff(*q) > 8))
                .count();
            n as f64 / f64::from(a.width * a.height)
        };
        let (flags, duplicated, _) = test_flags(false, 10);
        let duplicated_pending = flags.pending.clone();
        let started = Instant::now();
        let duplication = duplication::start(screen, flags).map_err(|error| error.reason()).unwrap();
        let (flags, captured, _) = test_flags(false, 10);
        let captured_pending = flags.pending.clone();
        let control = start_item(monitor, flags, &AtomicBool::new(false)).map_err(|r| r.reason(STUCK)).unwrap();
        let mut last_duplicated: Option<RawFrame> = None;
        let mut last_captured: Option<RawFrame> = None;
        let mut closest = f64::MAX;
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            let mut new = false;
            if let Ok(frame) = duplicated.recv_timeout(Duration::from_millis(5)) {
                if last_duplicated.is_none() {
                    println!("first duplicated picture after {:?}", started.elapsed());
                }
                last_duplicated = Some(frame);
                duplicated_pending.store(false, Ordering::Release);
                new = true;
            }
            if let Ok(frame) = captured.try_recv() {
                last_captured = Some(frame);
                captured_pending.store(false, Ordering::Release);
                new = true;
            }
            if let (true, Some(a), Some(b)) = (new, &last_duplicated, &last_captured) {
                assert_eq!((a.width, a.height), (b.width, b.height));
                closest = closest.min(differing(a, b));
            }
        }
        drop(duplication);
        control.stop();
        let picture = last_duplicated.expect("no duplicated picture");
        let size = (monitor.width().unwrap(), monitor.height().unwrap());
        assert_eq!((picture.width, picture.height), size);
        let lit = picture.data.as_chunks::<4>().0.iter().any(|p| p[..3] != [0, 0, 0]);
        assert!(lit, "a black picture");
        println!(
            "{}x{}: closest pair differs in {:.3}% of pixels",
            picture.width,
            picture.height,
            closest * 100.0
        );
        assert!(closest < 0.02, "the pictures differ in {:.1}% of pixels", closest * 100.0);

        // A thumbnail: one picture, then the thread ends by itself.
        let (flags, received, _) = test_flags(true, 30);
        let duplication = duplication::start(screen, flags).map_err(|error| error.reason()).unwrap();
        assert!(received.recv_timeout(Duration::from_millis(500)).is_ok());
        let ending = Instant::now();
        drop(duplication);
        assert!(ending.elapsed() < Duration::from_millis(200));

        // A screen that can't be duplicated is shared by Windows Graphics Capture instead.
        let (flags, received, _) = test_flags(true, 30);
        let gone = windows::Win32::Graphics::Gdi::HMONITOR(std::ptr::dangling_mut());
        assert_eq!(duplication::start(gone, flags.clone()).map(|_| ()).map_err(|error| error.reason()), Err("the screen is gone"));
        let control = start_item(monitor, flags, &AtomicBool::new(false)).map_err(|r| r.reason(STUCK)).unwrap();
        assert!(received.recv_timeout(Duration::from_secs(1)).is_ok());
        control.stop();

        // A running share: pictures keep coming at the frame rate while the screen changes,
        // and stopping is quick.
        let (flags, received, stop) = test_flags(false, 30);
        let pending = flags.pending.clone();
        let duplication = duplication::start(screen, flags).map_err(|error| error.reason()).unwrap();
        let mut count = 0;
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if received.recv_timeout(Duration::from_millis(50)).is_ok() {
                count += 1;
                pending.store(false, Ordering::Release);
            }
        }
        let stopping = Instant::now();
        drop(duplication);
        println!("{count} pictures in 2 s; stopped in {:?}", stopping.elapsed());
        assert!(count >= 1);
        assert!(stopping.elapsed() < Duration::from_millis(500));
        assert!(!stop.load(Ordering::Acquire), "the share ended by itself");
    }

    #[test]
    fn restored_size_respects_fullscreen_workaround() {
        let full = Some((1920, 1080));
        let work = Some((1920, 1040));
        let normal = Some((800, 600));
        assert_eq!(restored_dimensions(normal, false, full, work), normal);
        assert_eq!(restored_dimensions(normal, true, full, work), work);
        assert_eq!(restored_dimensions(full, true, full, work), full);
        assert_eq!(restored_dimensions(Some((1920, 1081)), false, full, work), full);
    }

    #[test]
    fn restored_dimensions_reject_invalid_rectangles() {
        use windows::Win32::Foundation::RECT;
        let mut rect = RECT { left: -1920, top: -20, right: 0, bottom: 1060 };
        assert_eq!(dimensions(rect), Some((1920, 1080)));
        rect.left = i32::MIN;
        assert_eq!(dimensions(rect), None);
        rect.left = 0;
        assert_eq!(dimensions(rect), None);
    }

    /// A minimized window is shared at the size it comes back at, not at its 160x28 icon.
    #[test]
    #[allow(unsafe_code)]
    #[ignore = "opens a desktop window"]
    fn a_minimized_window_keeps_its_restored_size() {
        use windows::Win32::{
            Graphics::Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
            },
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, SW_SHOWMAXIMIZED, SW_SHOWMINNOACTIVE, ShowWindow,
                WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
            },
        };
        // SAFETY: a plain window of the system's STATIC class, owned by this test's thread
        // and destroyed at its end.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                windows::core::w!("STATIC"),
                windows::core::w!("RustCord minimized window test"),
                WS_OVERLAPPEDWINDOW,
                100,
                100,
                800,
                600,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let window = Window::from_raw_hwnd(hwnd.0);
        // SAFETY: the window above, still alive.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
        }
        assert!(minimized(&window));
        assert_ne!(
            window.width().unwrap(),
            800,
            "Windows measures the minimized window's icon"
        );
        assert_eq!(window_size(&window), Some((800, 600)));

        // Maximized, then minimized: it comes back filling its monitor's work area.
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the window above; `info` is a correctly sized MONITORINFO.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWMAXIMIZED);
            let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
            assert!(
                GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info)
                    .as_bool()
            );
        }
        let work = info.rcWork;
        let expected = (
            (work.right - work.left) as u32,
            (work.bottom - work.top) as u32,
        );
        assert_eq!(window_size(&window), Some(expected));
        // SAFETY: the window above, destroyed once.
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn source_names_end_on_utf8_boundaries() {
        let name = bounded_name(format!("{}é", "a".repeat(MAX_NAME_BYTES - 1)));
        assert_eq!(name.len(), MAX_NAME_BYTES - 1);
    }

    #[test]
    fn a_4k_game_made_a_pixel_taller_loses_only_that_row() {
        assert_eq!(rows_within_limit(3840, 2161), 2160);
        assert_eq!(rows_within_limit(2160, 3841), 3840);
        assert_eq!(rows_within_limit(2560, 1081), 1081);
        // Far past the limit stays too big, and ends the share as before.
        assert_eq!(rows_within_limit(3840, 2200), 2200);
        assert!(frame_bytes(3840, rows_within_limit(3840, 2200)).is_err());
        assert_eq!(rows_within_limit(0, 10), 10);
    }
}
