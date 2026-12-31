// Adapted from Serein (https://github.com/ViceVerse-cz/Serein) at commit a0e72cc,
// files `crates/discord-voice/src/screen.rs` and `crates/client-core/src/screen.rs`
// (`Settings`).
// Copyright (c) 2026 Serein contributors. Licensed under MIT OR Apache-2.0; RustCord's
// modifications are under the same terms. See crates/voice/NOTICE.md.
//
// RustCord changes: screen capture on Windows, Linux and macOS (others report that sharing is
// unsupported; Linux capture is in `screen/*_linux.rs`, adapted from a later Serein; macOS
// capture is RustCord's own, `screen/capture_macos.rs`); cameras on Windows, Linux and,
// experimentally, macOS;
// RustCord's quality presets and Discord-like bitrates; a
// downscaled (1280 wide), demand-driven preview instead of a full-size one; raw frame
// buffers recycled between capture and encoder; 5 s keyframe interval; statistics.
// Pacing, keyframe handling, bitrate adaptation and the encoder fallback follow Serein.
//! Explicitly selected, memory-only screen capture and H.264 encoding for Go Live.
use crate::{stats::Counters, video_receive::VideoSink, video_send::Limits};
#[cfg(any(target_os = "windows", target_os = "macos"))]
use crate::{stats::Engine, video_receive::Publisher};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[path = "screen/adapt.rs"]
mod adapt;
#[cfg(target_os = "linux")]
#[path = "screen/audio_linux.rs"]
mod audio_linux;
#[cfg(target_os = "windows")]
#[path = "screen/camera_windows.rs"]
pub(crate) mod camera;
#[cfg(target_os = "macos")]
#[path = "screen/camera_macos.rs"]
pub(crate) mod camera;
#[cfg(target_os = "linux")]
#[path = "screen/camera_linux.rs"]
pub(crate) mod camera;
#[cfg(target_os = "windows")]
#[path = "screen/camera_dshow_windows.rs"]
mod camera_dshow;
#[cfg(target_os = "windows")]
#[path = "screen/capture_windows.rs"]
mod capture;
#[cfg(any(target_os = "windows", test))]
#[path = "screen/whole_output_windows.rs"]
pub(crate) mod whole_output_windows;
#[cfg(target_os = "macos")]
#[path = "screen/capture_macos.rs"]
mod capture;
#[cfg_attr(not(any(test, target_os = "windows", target_os = "macos")), allow(dead_code))]
#[path = "screen/convert.rs"]
mod convert;
#[cfg(any(target_os = "windows", target_os = "linux"))]
#[path = "screen/device_sound.rs"]
mod device_sound;
#[path = "screen/follow_key.rs"]
mod follow_key;
#[cfg(target_os = "linux")]
#[path = "screen/gstreamer_linux.rs"]
mod gstreamer;
#[cfg(target_os = "windows")]
#[path = "video_encode_windows.rs"]
mod hardware;
#[cfg(target_os = "macos")]
#[path = "video_encode_macos.rs"]
mod hardware;
#[cfg(target_os = "macos")]
#[path = "screen/kit_macos.rs"]
mod kit;
#[cfg(target_os = "linux")]
#[path = "screen/linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
#[path = "screen/portal_linux.rs"]
mod portal;
#[cfg(target_os = "linux")]
#[path = "screen/pulse_linux.rs"]
mod pulse;
#[cfg_attr(not(any(test, target_os = "windows", target_os = "macos")), allow(dead_code))]
#[path = "screen/rows.rs"]
mod rows;

#[cfg(target_os = "windows")]
pub use capture::{note_what_started_this, runs_above, tell_successor};
/// The desktop's own choice of screen or window, approved before going live (Linux's
/// screen-sharing portal, macOS' chooser).
#[cfg(target_os = "macos")]
pub(crate) use capture::{Pick, lists_sources, window_process};
#[cfg(target_os = "linux")]
pub(crate) use linux::Pick;
/// Elsewhere nothing picks outside RustCord.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Pick {}

pub(crate) const MAX_RAW_BYTES: usize = 3840 * 2160 * 4;
pub(crate) const MAX_ENCODED_BYTES: usize = 2 * 1024 * 1024;
/// Widest local preview handed to the application: sharp on a large tile, yet a quarter of
/// a 1440p frame's pixels.
pub(crate) const PREVIEW_WIDTH: usize = 1280;
/// Seconds between periodic keyframes. Viewers that lose a picture or join late ask for
/// one (PLI); the periodic ones only bound recovery if such a request gets lost. Each IDR
/// costs many predicted frames' worth of bits, so they are kept rare (Serein used 2 s,
/// Discord's own apps send none unasked).
pub(crate) const KEYFRAME_SECONDS: u32 = 10;
/// The preview refreshes at most this often, and only while the application reads it.
#[cfg(any(target_os = "windows", target_os = "macos"))]
const PREVIEW_INTERVAL: std::time::Duration = std::time::Duration::from_millis(66);
/// Longest system-audio chunk accepted from the OS: 100 ms of 48 kHz stereo.
pub(crate) const MAX_AUDIO_SAMPLES: usize = 4800 * 2;
pub(crate) const MAX_SHARE_WIDTH: u32 = 3840;
pub(crate) const MAX_SHARE_HEIGHT: u32 = 2160;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceId {
    Display(u64),
    Window(u64),
    /// RustCord: a webcam (see `screen/camera_windows.rs`, `screen/camera_macos.rs` and
    /// `screen/camera_linux.rs`).
    Camera(u64),
    /// The desktop asks which screen or window: Linux's screen-sharing portal, whose picture
    /// is sized after that pick ([`Settings::fitted_to`]), or macOS' chooser.
    Portal,
    /// Every monitor of a native X11 session, captured without a portal.
    X11Desktop,
}
impl SourceId {
    pub fn encode(self) -> String {
        match self {
            Self::Display(id) => format!("display:{id}"),
            Self::Window(id) => format!("window:{id}"),
            Self::Camera(id) => format!("camera:{id}"),
            Self::Portal => "portal".into(),
            Self::X11Desktop => "x11-desktop".into(),
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "portal" => return Some(Self::Portal),
            "x11-desktop" => return Some(Self::X11Desktop),
            _ => {}
        }
        let (kind, id) = text.split_once(':')?;
        let id = id.parse().ok().filter(|id| *id != 0)?;
        match kind {
            "display" => Some(Self::Display(id)),
            "window" => Some(Self::Window(id)),
            "camera" => Some(Self::Camera(id)),
            _ => None,
        }
    }
}

/// A camera's id from the system's stable name for it (FNV-1a; never zero, which is "no
/// source").
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) fn camera_id(link: &str) -> u64 {
    link.bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
        .max(1)
}

/// One shareable monitor or window as the platform reports it.
#[cfg_attr(not(any(target_os = "windows", target_os = "macos", target_os = "linux")), allow(dead_code))]
pub(crate) struct NativeSource {
    pub id: SourceId,
    pub name: String,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Settings {
    pub source: SourceId,
    /// Encoded picture size; the source is scaled (letterboxed) into it.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The source's own size: what a camera is opened at.
    #[cfg_attr(not(any(target_os = "windows", target_os = "macos", target_os = "linux")), allow(dead_code))]
    pub native: (u32, u32),
    /// A Go Live stream, whose sound can be turned on while it runs; not the call's camera.
    pub share: bool,
    pub cursor: bool,
    /// Share system audio with the screen; call microphone settings are independent.
    pub audio: bool,
    /// The window is a game's: when the game replaces it, its new one is shared
    /// ([`crate::ScreenSource::game`]).
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub follow: bool,
}
impl Settings {
    /// The encoded size for a source and a quality: at most `max_height` tall (0 keeps the
    /// source height), the source's aspect ratio, even dimensions, never above 4K.
    pub fn new(
        source: SourceId,
        (source_width, source_height): (u32, u32),
        quality: crate::StreamQuality,
        audio: bool,
    ) -> Result<Self, &'static str> {
        if source_width < 2 || source_height < 2 {
            return Err("Selected source dimensions are unavailable");
        }
        let (sw, sh) = (u64::from(source_width), u64::from(source_height));
        let mut height = if quality.max_height == 0 {
            sh
        } else {
            sh.min(u64::from(quality.max_height.max(2)))
        };
        let mut width = (sw * height + sh / 2) / sh;
        // Fit inside 3840x2160 (an ultrawide or 5K source at "source" quality).
        if width > u64::from(MAX_SHARE_WIDTH) {
            height = height * u64::from(MAX_SHARE_WIDTH) / width;
            width = u64::from(MAX_SHARE_WIDTH);
        }
        if height > u64::from(MAX_SHARE_HEIGHT) {
            width = width * u64::from(MAX_SHARE_HEIGHT) / height;
            height = u64::from(MAX_SHARE_HEIGHT);
        }
        let even = |value: u64| u32::try_from(value & !1).unwrap_or(0).max(2);
        let settings = Self {
            source,
            width: even(width),
            height: even(height),
            fps: match quality.fps {
                0..=9 => 5,
                10..=22 => 15,
                23..=45 => 30,
                _ => 60,
            },
            native: (source_width, source_height),
            share: !matches!(source, SourceId::Camera(_)),
            cursor: true,
            audio,
            follow: false,
        };
        if !settings.valid() {
            return Err("Screen sharing is unavailable for these settings");
        }
        Ok(settings)
    }

    /// Settings chosen before the source was known (a portal pick) narrowed to the source's
    /// `width`x`height`: a source inside the current size keeps its own (even) size, a larger
    /// one is scaled down onto one edge at its own aspect ratio. Never upscaled, and never
    /// larger than the current size, which the stream already announced to Discord.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn fitted_to(self, width: u32, height: u32) -> Self {
        /// OpenH264, the software fallback, refuses shorter edges.
        const MIN_EDGE: u64 = 16;
        if width == 0 || height == 0 {
            return self;
        }
        let (bound_width, bound_height) = (u64::from(self.width), u64::from(self.height));
        let (width, height) = (u64::from(width), u64::from(height));
        let (fitted_width, fitted_height) = if width <= bound_width && height <= bound_height {
            (width, height)
        } else {
            // The scaled edge rounds to the nearest even pixel.
            let scaled =
                |edge: u64, to: u64, from: u64| ((edge * to + from) / (2 * from) * 2).max(MIN_EDGE);
            if width * bound_height >= height * bound_width {
                (bound_width, scaled(height, bound_width, width))
            } else {
                (scaled(width, bound_height, height), bound_height)
            }
        };
        let even = |value: u64| u32::try_from(value & !1).unwrap_or(0);
        let fitted = Self {
            width: even(fitted_width),
            height: even(fitted_height),
            ..self
        };
        if fitted.valid() { fitted } else { self }
    }

    pub fn valid(self) -> bool {
        !matches!(
            self.source,
            SourceId::Display(0) | SourceId::Window(0) | SourceId::Camera(0)
        ) && self.width >= 2
            && self.height >= 2
            && self.width <= MAX_SHARE_WIDTH
            && self.height <= MAX_SHARE_HEIGHT
            && self.width.is_multiple_of(2)
            && self.height.is_multiple_of(2)
            && matches!(self.fps, 5 | 15 | 30 | 60 | 90 | 120)
    }

    /// The most a stream sends, as in Discord's own apps: 3.5 Mbit/s up to 720p at 30 fps
    /// and 9 Mbit/s above. A camera's 2.5 Mbit/s at 720p grow with its size and frame rate.
    pub fn bit_rate(self) -> u32 {
        let pixels = u64::from(self.width) * u64::from(self.height);
        if self.share {
            return if pixels > 1280 * 720 || self.fps > 30 { 9_000_000 } else { 3_500_000 };
        }
        let still = if pixels > 1280 * 720 { 4_000_000 } else { 2_500_000 };
        if self.fps > 30 { still * 3 / 2 } else { still }
    }
    pub(crate) fn limits(self) -> Limits {
        self.limits_for(None)
    }
    /// What to send while the largest of the viewers' pictures has `shown` pixels: as in
    /// Discord's own apps, a smaller one gets by with less, down to 0.02 bits per pixel.
    pub(crate) fn limits_for(self, shown: Option<f64>) -> Limits {
        let minimum = if self.share { 250_000 } else { MIN_BIT_RATE };
        let most = self.bit_rate();
        let pixels = f64::from(self.width) * f64::from(self.height);
        let least = (0.02 * pixels * f64::from(self.fps)).min(f64::from(most));
        let maximum = shown.map_or(most, |shown| (f64::from(most) * (shown / pixels).min(1.0)).max(least) as u32);
        let maximum = maximum.max(minimum);
        Limits { minimum, start: (maximum / 2).clamp(minimum, 2_000_000), maximum }
    }
}
/// The frame rate of the quality for text.
const TEXT_FPS: u32 = 5;
/// No encoder is asked for less.
pub(crate) const MIN_BIT_RATE: u32 = 150_000;
/// While there is no camera, nothing is sent.
pub(crate) const NO_CAMERA: Limits = Limits { minimum: MIN_BIT_RATE, start: MIN_BIT_RATE, maximum: MIN_BIT_RATE };

#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))] // Windows and macOS capture.
pub(crate) struct RawFrame {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub data: Vec<u8>,
}

/// A captured picture on its way to the encoder.
#[cfg(target_os = "windows")]
pub(crate) type Shot = RawFrame;
#[cfg(target_os = "macos")]
pub(crate) enum Shot {
    /// A camera's.
    Pixels(RawFrame),
    /// A screen's or window's, where macOS keeps it.
    Surface(capture::Surface),
}

/// What the encode loop does with a captured picture.
#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
trait Picture: Sized {
    fn size(&self) -> (usize, usize);
    fn validate(&self) -> Result<(), &'static str>;
    /// The picture as RGBA in a size from [`preview_size`].
    fn preview(&self, width: usize, height: usize, out: &mut [u8]) -> Result<(), &'static str>;
    /// Its memory, to capture the next picture into.
    fn into_memory(self) -> Option<Vec<u8>>;
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn encode_hardware(
        &self,
        encoder: &mut hardware::Encoder,
        size: (usize, usize),
        force_keyframe: bool,
    ) -> Result<(Vec<u8>, bool), &'static str>;
    /// `i420` is only reused from one picture to the next.
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn encode_software(
        &self,
        encoder: &mut openh264::encoder::Encoder,
        i420: &mut Vec<u8>,
        size: (usize, usize),
        force_keyframe: bool,
    ) -> Result<(Vec<u8>, bool), &'static str>;
}

impl Picture for RawFrame {
    fn size(&self) -> (usize, usize) {
        (self.width as usize, self.height as usize)
    }
    fn validate(&self) -> Result<(), &'static str> {
        validate_frame(self).map(|_| ())
    }
    fn preview(&self, width: usize, height: usize, out: &mut [u8]) -> Result<(), &'static str> {
        convert::bgra_to_rgba(self, width, height, out)
    }
    fn into_memory(self) -> Option<Vec<u8>> {
        Some(self.data)
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn encode_hardware(
        &self,
        encoder: &mut hardware::Encoder,
        (width, height): (usize, usize),
        force_keyframe: bool,
    ) -> Result<(Vec<u8>, bool), &'static str> {
        encoder.encode_with(width * height * 3 / 2, force_keyframe, |picture| {
            convert::bgra_to_yuv420(self, width, height, convert::Chroma::Interleaved, picture)
        })
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn encode_software(
        &self,
        encoder: &mut openh264::encoder::Encoder,
        i420: &mut Vec<u8>,
        size: (usize, usize),
        force_keyframe: bool,
    ) -> Result<(Vec<u8>, bool), &'static str> {
        encode_bgra(encoder, i420, self, size, force_keyframe)
    }
}

#[cfg(target_os = "macos")]
impl Picture for Shot {
    fn size(&self) -> (usize, usize) {
        match self {
            Self::Pixels(frame) => frame.size(),
            Self::Surface(surface) => surface.size(),
        }
    }
    fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Pixels(frame) => frame.validate(),
            // In the size and format that were asked for.
            Self::Surface(_) => Ok(()),
        }
    }
    fn preview(&self, width: usize, height: usize, out: &mut [u8]) -> Result<(), &'static str> {
        match self {
            Self::Pixels(frame) => frame.preview(width, height, out),
            Self::Surface(surface) => surface.rgba(width, height, out),
        }
    }
    fn into_memory(self) -> Option<Vec<u8>> {
        match self {
            Self::Pixels(frame) => frame.into_memory(),
            Self::Surface(_) => None,
        }
    }
    fn encode_hardware(
        &self,
        encoder: &mut hardware::Encoder,
        size: (usize, usize),
        force_keyframe: bool,
    ) -> Result<(Vec<u8>, bool), &'static str> {
        match self {
            Self::Pixels(frame) => frame.encode_hardware(encoder, size, force_keyframe),
            Self::Surface(surface) => encoder.encode(surface.image(), force_keyframe),
        }
    }
    fn encode_software(
        &self,
        encoder: &mut openh264::encoder::Encoder,
        i420: &mut Vec<u8>,
        size: (usize, usize),
        force_keyframe: bool,
    ) -> Result<(Vec<u8>, bool), &'static str> {
        match self {
            Self::Pixels(frame) => frame.encode_software(encoder, i420, size, force_keyframe),
            Self::Surface(surface) => {
                surface.read(|planes| encode_nv12(encoder, i420, planes, size, force_keyframe))
            }
        }
    }
}

/// What a hardware encoder has to deliver.
#[cfg(any(target_os = "windows", target_os = "macos"))]
#[derive(Clone, Copy)]
pub(crate) struct HardwareConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bit_rate: u32,
    /// Largest encoded access unit the transport accepts.
    pub max_bytes: usize,
    /// Pictures between periodic keyframes (GOP length).
    pub keyframe_interval: u32,
}
/// One encoded picture exceeded `HardwareConfig::max_bytes`; the encoder itself is fine.
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub(crate) const OVERSIZED: &str = "Encoded screen frame exceeds the sharing limit";
/// The graphics card didn't get a picture done in time; it may just be busy with a game.
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub(crate) const LATE: &str = "The hardware encoder is busy";

pub(crate) struct EncodedFrame {
    pub data: Vec<u8>,
    pub timestamp: u32,
    /// When `timestamp` was, on this computer's clock.
    pub captured: std::time::Instant,
    pub keyframe: bool,
}

#[derive(Debug)]
pub(crate) struct AudioChunk {
    pub samples: Vec<f32>,
    /// Capture generation; old buffers must not cross an encryption transition.
    pub epoch: u64,
}

/// The transport's side of one share.
pub(crate) struct Video {
    pub settings: Settings,
    pub frames: tokio::sync::mpsc::Receiver<EncodedFrame>,
    pub ready: Arc<AtomicBool>,
    pub keyframe: Arc<AtomicBool>,
    /// Transport feedback target in bits per second, bounded by the selected quality.
    pub bitrate: Arc<AtomicU32>,
    /// Interleaved 48 kHz stereo system audio, present only when the share requested it.
    pub audio: Option<tokio::sync::mpsc::Receiver<AudioChunk>>,
    pub audio_epoch: Arc<AtomicU64>,
    /// Why capture ended, set before `frames` closes.
    pub failure: Arc<std::sync::OnceLock<&'static str>>,
    /// The share's statistics, also written by the capture/encode worker.
    pub stats: Arc<Counters>,
}

/// Monitors first, then windows. On Linux, the desktop's own picker (and on a native X11
/// session also its monitors); on macOS its chooser, where RustCord may not record the screen.
pub(crate) fn sources() -> Result<Vec<NativeSource>, &'static str> {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    return capture::sources();
    #[cfg(target_os = "linux")]
    return Ok(linux::sources());
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    Err(UNSUPPORTED)
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
const UNSUPPORTED: &str = "Screen sharing is available on Windows, Linux and macOS only";

/// The other applications playing sound now, by name (Linux and Windows; elsewhere empty).
pub(crate) fn audio_apps() -> Vec<String> {
    #[cfg(target_os = "linux")]
    return audio_linux::playing();
    #[cfg(target_os = "windows")]
    return capture::playing_apps();
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    Vec::new()
}

/// Share only these applications' sound (`None`: every other application). Linux only; a
/// running share follows at once.
pub(crate) fn set_audio_apps(apps: Option<Vec<String>>) {
    #[cfg(target_os = "linux")]
    audio_linux::set_choice(apps);
    #[cfg(not(target_os = "linux"))]
    let _ = apps;
}

/// The applications chosen with [`set_audio_apps`].
pub(crate) fn chosen_audio_apps() -> Option<Vec<String>> {
    #[cfg(target_os = "linux")]
    return audio_linux::choice();
    #[cfg(not(target_os = "linux"))]
    None
}

/// One application's live playback for the MicSoundboard plugin (Linux and Windows). Dropping it
/// stops the capture.
pub(crate) struct AppAudioWorker {
    #[cfg(target_os = "linux")]
    inner: audio_linux::Worker,
    #[cfg(target_os = "windows")]
    _inner: capture::OneApp,
}
impl AppAudioWorker {
    /// Why the capture ended, once it has (and only once).
    pub(crate) fn result(&mut self) -> Option<Result<(), &'static str>> {
        #[cfg(target_os = "linux")]
        return self.inner.result();
        #[cfg(not(target_os = "linux"))]
        None
    }
}

/// Start capturing only the application named `app` (as [`audio_apps`] lists it), streaming
/// 48 kHz stereo chunks to `send`. Linux and Windows; elsewhere an error.
pub(crate) fn start_app_audio(
    app: &str,
    send: tokio::sync::mpsc::Sender<AudioChunk>,
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
) -> Result<AppAudioWorker, &'static str> {
    #[cfg(target_os = "linux")]
    {
        audio_linux::available()?;
        let inner = audio_linux::Worker::start_selected(send, stop, ready, epoch, vec![app.to_string()])?;
        Ok(AppAudioWorker { inner })
    }
    #[cfg(target_os = "windows")]
    return capture::OneApp::start(app, send, stop, ready, epoch).map(|_inner| AppAudioWorker { _inner });
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (app, send, stop, ready, epoch);
        Err("Application audio capture is available on Windows and Linux only")
    }
}

/// One still of a source, at most `max_width` wide, as RGBA.
pub(crate) fn thumbnail(id: SourceId, max_width: usize) -> Option<(usize, usize, Vec<u8>)> {
    #[cfg(target_os = "windows")]
    {
        // A fresh thread gives WinRT its own apartment whatever the caller's thread uses.
        let frame = std::thread::Builder::new()
            .name("rustcord-thumbnail".into())
            .spawn(move || capture::thumbnail(id))
            .ok()?
            .join()
            .ok()??;
        let (width, height) = preview_size(frame.width as usize, frame.height as usize, max_width);
        let mut rgba = vec![0; width * height * 4];
        convert::bgra_to_rgba(&frame, width, height, &mut rgba).ok()?;
        Some((width, height, rgba))
    }
    #[cfg(target_os = "macos")]
    return capture::thumbnail(id, max_width);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (id, max_width);
        None
    }
}

/// The source's current native size. What Linux's portal picked says it only once it is
/// captured: its size is the largest share, which the quality narrows and the pick narrows
/// again ([`Settings::fitted_to`]).
pub(crate) fn source_size(id: SourceId) -> Result<(u32, u32), &'static str> {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    return capture::source_size(id);
    #[cfg(target_os = "linux")]
    return linux::source_size(id);
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = id;
        Err(UNSUPPORTED)
    }
}

/// The size to share a source at, before the quality narrows it. A capture card or camera is
/// opened no larger than the quality needs (every picture is converted at that size), but not
/// smaller either while it has a larger one: some cards have a single size.
pub(crate) fn share_size(
    id: SourceId,
    pick: Option<&Pick>,
    quality: crate::StreamQuality,
) -> Result<(u32, u32), &'static str> {
    #[cfg(target_os = "macos")]
    if let (SourceId::Portal, Some(pick)) = (id, pick) {
        return Ok(pick.size());
    }
    #[cfg(not(target_os = "macos"))]
    let _ = pick;
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if let SourceId::Camera(camera) = id {
        let (want, larger) = device_sizes(quality.max_height);
        let size = camera::size(camera, want)?;
        return if size.1 < want.1 && larger != want { camera::size(camera, larger) } else { Ok(size) };
    }
    let _ = quality;
    source_size(id)
}

/// The size to ask a capture device for at a quality's height (0: as large as it has), and
/// the one to ask for next when all it has at that is smaller.
#[cfg_attr(not(any(target_os = "windows", target_os = "macos", target_os = "linux")), allow(dead_code))]
fn device_sizes(max_height: u32) -> ((u32, u32), (u32, u32)) {
    const LARGEST: (u32, u32) = (MAX_SHARE_WIDTH, MAX_SHARE_HEIGHT);
    match max_height {
        0 => (LARGEST, LARGEST),
        1..=720 => ((1280, 720), (1920, 1080)),
        721..=1080 => ((1920, 1080), LARGEST),
        _ => ((2560, 1440), LARGEST),
    }
}

/// A new source or quality for a running share (with the desktop's pick when it asks for the
/// new source), and where its outcome goes.
type Change = (
    Settings,
    Option<Pick>,
    std::sync::mpsc::SyncSender<Result<(), &'static str>>,
);

/// The capture/encode worker of one share. Dropping it stops capture.
pub(crate) struct Worker {
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    changes: std::sync::mpsc::Sender<Change>,
}

impl Worker {
    /// Start capturing. A portal source captures `pick`, or asks the desktop when there is
    /// none. Previews go to `preview` (whose wake tells the application), one each time
    /// `preview_wanted` is set, at most every 66 ms. `followed` is given the window a share
    /// goes on in, once its game has replaced the one that was picked (else 0).
    pub fn start(
        settings: Settings,
        pick: Option<Pick>,
        preview: VideoSink,
        preview_wanted: Arc<AtomicBool>,
        followed: Arc<AtomicU64>,
    ) -> Result<(Self, Video), &'static str> {
        let supported = cfg!(any(target_os = "windows", target_os = "macos", target_os = "linux"));
        if !settings.valid() || !supported {
            return Err("Screen sharing is unavailable for these settings or this platform");
        }
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let audio_epoch = Arc::new(AtomicU64::new(0));
        let keyframe = Arc::new(AtomicBool::new(true));
        let bitrate = Arc::new(AtomicU32::new(settings.limits().start));
        let failure = Arc::new(std::sync::OnceLock::new());
        let stats = preview.stats.clone();
        stats.set_size(settings.width as usize, settings.height as usize);
        // A few frames of slack absorbs send jitter without forcing keyframes on every hiccup.
        let (send, frames) = tokio::sync::mpsc::channel(3);
        // A share can turn its sound on later (`change`), so its queue is there from the
        // start; the call's camera has none.
        let (audio_send, audio) = if settings.share {
            let (send, receive) = tokio::sync::mpsc::channel(4);
            (Some(send), Some(receive))
        } else {
            (None, None)
        };
        let (changes, changed) = std::sync::mpsc::channel();
        let shared = Shared {
            settings,
            pick,
            stop: stop.clone(),
            ready: ready.clone(),
            keyframe: keyframe.clone(),
            bitrate: bitrate.clone(),
            audio_epoch: audio_epoch.clone(),
            preview,
            preview_wanted,
            followed,
        };
        let worker_failure = failure.clone();
        std::thread::Builder::new()
            .name("rustcord-screen".into())
            .spawn(move || {
                // The MFT event poll and capture pacing sleep 1 ms at a time.
                let _resolution = crate::timer::Resolution::acquire();
                // Ahead of a game that keeps every core busy (#43).
                let _priority = crate::timer::Realtime::capture("screen encoding");
                let result = encode_loop(&shared, &send, audio_send, &changed);
                shared.ready.store(false, Ordering::Release);
                if let Err(reason) = result {
                    let _ = worker_failure.set(reason);
                    // No picture will wake the application any more: this tells it to look.
                    (shared.preview.wake)();
                }
                // Closing the frame queue tells the transport capture ended.
                drop(send);
            })
            .map_err(|_| "Could not start screen capture worker")?;
        Ok((
            Self {
                stop,
                ready: ready.clone(),
                changes,
            },
            Video {
                settings,
                frames,
                ready,
                keyframe,
                bitrate,
                audio,
                audio_epoch,
                failure,
                stats,
            },
        ))
    }

    /// Share `settings` instead (another source, quality or system audio) without ending the
    /// share: the capture thread stops the old capture first, starts the new one, and goes
    /// back to the old one when that fails. The outcome arrives on the returned channel, which
    /// closes instead when the share has ended. A portal source needs the desktop's `pick`
    /// (made beforehand: the share never asks the desktop again while it runs).
    pub fn change(
        &self,
        settings: Settings,
        pick: Option<Pick>,
    ) -> std::sync::mpsc::Receiver<Result<(), &'static str>> {
        let (reply, outcome) = std::sync::mpsc::sync_channel(1);
        if settings.valid() {
            let _ = self.changes.send((settings, pick, reply));
        } else {
            let _ = reply.send(Err("Screen sharing is unavailable for these settings"));
        }
        outcome
    }

    pub fn stop(&self) {
        self.ready.store(false, Ordering::Release);
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The worker thread's view of the share.
#[cfg_attr(
    not(any(target_os = "windows", target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
struct Shared {
    settings: Settings,
    /// Linux and macOS: what the desktop's own picker chose.
    pick: Option<Pick>,
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    keyframe: Arc<AtomicBool>,
    bitrate: Arc<AtomicU32>,
    audio_epoch: Arc<AtomicU64>,
    preview: VideoSink,
    preview_wanted: Arc<AtomicBool>,
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    followed: Arc<AtomicU64>,
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn encode_loop(
    _shared: &Shared,
    _send: &tokio::sync::mpsc::Sender<EncodedFrame>,
    _audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    _changes: &std::sync::mpsc::Receiver<Change>,
) -> Result<(), &'static str> {
    Err(UNSUPPORTED)
}

/// Linux captures, scales and (on the GPU where it can) encodes in one GStreamer pipeline.
#[cfg(target_os = "linux")]
fn encode_loop(
    shared: &Shared,
    send: &tokio::sync::mpsc::Sender<EncodedFrame>,
    audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    changes: &std::sync::mpsc::Receiver<Change>,
) -> Result<(), &'static str> {
    linux::run(shared, send, audio, changes)
}

/// One running capture and the queues between it and the encoder.
#[cfg(any(target_os = "windows", target_os = "macos"))]
struct Capturing {
    frames: std::sync::mpsc::Receiver<Shot>,
    recycle: std::sync::mpsc::SyncSender<Vec<u8>>,
    /// Set by the capture when its source closes or fails, and on drop to stop it.
    stopped: Arc<AtomicBool>,
    /// A picture the encoder has not taken yet; the capture skips pictures meanwhile.
    pending: Arc<AtomicBool>,
    /// Windows: unfreezes a game whose exclusive fullscreen froze the picture.
    #[cfg(target_os = "windows")]
    fullscreen: Option<capture::Watch>,
    /// Windows: the mouse pointer, which isn't in the pictures yet.
    #[cfg(target_os = "windows")]
    pointer: Option<capture::Pointer>,
    /// Windows: when Windows Graphics Capture opened it, if that is what brings the pictures.
    #[cfg(target_os = "windows")]
    graphics: Option<std::time::Instant>,
    /// macOS: a picture that waits, newer than those in `frames`.
    #[cfg(target_os = "macos")]
    held: capture::Held,
    /// macOS: the shared window, which can close without the capture ending.
    #[cfg(target_os = "macos")]
    window: Option<capture::Window>,
    /// macOS: someone ended the capture in the menu bar.
    #[cfg(target_os = "macos")]
    refused: Arc<AtomicBool>,
    /// Dropping it ends the capture.
    _source: Box<dyn std::any::Any>,
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl Capturing {
    /// `pick`: what the desktop's own picker chose, for a source that came from it.
    fn start(
        settings: Settings,
        pick: Option<&Pick>,
        shared: &Shared,
        audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    ) -> Result<Self, &'static str> {
        shared.preview.stats.sound.anew();
        let (frames_send, frames) = std::sync::mpsc::sync_channel(1);
        let (recycle, recycled) = std::sync::mpsc::sync_channel::<Vec<u8>>(2);
        let stopped = Arc::new(AtomicBool::new(false));
        let pending = Arc::new(AtomicBool::new(false));
        #[cfg(target_os = "windows")]
        let _ = pick;
        #[cfg(target_os = "windows")]
        let (mut fullscreen, mut pointer, mut graphics) = (None, None, None);
        #[cfg(target_os = "macos")]
        let held: capture::Held = Arc::new(std::sync::Mutex::new(capture::Waiting::new(settings.fps)));
        #[cfg(target_os = "macos")]
        let (refused, mut window) = (Arc::default(), None);
        let source: Box<dyn std::any::Any> = match settings.source {
            SourceId::Camera(id) => {
                let camera = camera::Camera::start(
                    id,
                    settings.native,
                    settings.fps,
                    camera::Outputs {
                        frames: frames_send,
                        recycle: recycled,
                        stop: stopped.clone(),
                        pending: pending.clone(),
                        cancel: shared.stop.clone(),
                    },
                )?;
                // A capture card's own sound goes with its picture, where it has any.
                #[cfg(target_os = "windows")]
                let camera = {
                    let sound = audio.filter(|_| settings.audio).and_then(|send| {
                        device_sound::DeviceSound::start(id, send, shared.ready.clone(), shared.audio_epoch.clone())
                            .inspect_err(|error| log::info!("go live: sharing the device without sound: {error}"))
                            .ok()
                    });
                    (camera, sound)
                };
                #[cfg(not(target_os = "windows"))]
                let _ = audio;
                Box::new(camera)
            }
            #[cfg(target_os = "windows")]
            _ => {
                let mut capture = capture::Capture::start(
                    settings,
                    capture::Outputs {
                        frames: frames_send,
                        recycle: recycled,
                        audio: audio.filter(|_| settings.audio),
                        stop: stopped.clone(),
                        ready: shared.ready.clone(),
                        audio_epoch: shared.audio_epoch.clone(),
                        sound: shared.preview.stats.sound.clone(),
                        pending: pending.clone(),
                        cancel: shared.stop.clone(),
                    },
                )?;
                fullscreen = capture.take_watch();
                pointer = capture.take_pointer();
                graphics = capture.by_graphics_capture().then(std::time::Instant::now);
                Box::new(capture)
            }
            #[cfg(target_os = "macos")]
            _ => {
                let mut capture = capture::Capture::start(
                    settings,
                    pick,
                    capture::Outputs {
                        frames: frames_send,
                        held: held.clone(),
                        audio: audio.filter(|_| settings.audio),
                        stop: stopped.clone(),
                        refused: Arc::clone(&refused),
                        ready: shared.ready.clone(),
                        audio_epoch: shared.audio_epoch.clone(),
                        sound: shared.preview.stats.sound.clone(),
                    },
                )?;
                window = capture.take_window();
                Box::new(capture)
            }
        };
        Ok(Self {
            frames,
            recycle,
            stopped,
            pending,
            #[cfg(target_os = "windows")]
            fullscreen,
            #[cfg(target_os = "windows")]
            pointer,
            #[cfg(target_os = "windows")]
            graphics,
            #[cfg(target_os = "macos")]
            held,
            #[cfg(target_os = "macos")]
            window,
            #[cfg(target_os = "macos")]
            refused,
            _source: source,
        })
    }

    /// The newest picture, waiting for one.
    fn next(
        &self,
        wait: std::time::Duration,
    ) -> Result<Shot, std::sync::mpsc::RecvTimeoutError> {
        #[cfg(target_os = "macos")]
        let wait = capture::lock(&self.held).wait(wait, std::time::Instant::now());
        let next = self.frames.recv_timeout(wait);
        #[cfg(target_os = "macos")]
        {
            let mut held = capture::lock(&self.held);
            if let Some(newest) = held.take(next.is_ok(), std::time::Instant::now()) {
                while self.frames.try_recv().is_ok() {}
                return Ok(newest);
            }
        }
        next
    }

    /// Whether the pointer has to be drawn into the pictures.
    fn draws_pointer(&self) -> bool {
        #[cfg(target_os = "windows")]
        return self.pointer.is_some();
        #[cfg(not(target_os = "windows"))]
        return false;
    }

    /// Draws the pointer into a new picture, or moves it on in the one that is still there.
    /// Whether that made it a different picture.
    fn point(&mut self, picture: &mut Option<Shot>, fresh: bool) -> bool {
        #[cfg(target_os = "windows")]
        if let (Some(pointer), Some(picture)) = (&mut self.pointer, picture) {
            if fresh {
                pointer.draw(picture);
            } else {
                return pointer.follow(picture);
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = picture;
        fresh
    }

    /// Whether it has ended by itself: its source closed or failed.
    fn ended(&mut self) -> bool {
        let stopped = self.stopped.load(Ordering::Acquire);
        #[cfg(target_os = "macos")]
        if let Some(window) = &mut self.window {
            window.look(stopped);
            return stopped || window.closed;
        }
        stopped
    }

    /// Whether Windows opened a capture of a whole screen that brings nothing. A screen has a
    /// picture at once, so Windows Graphics Capture isn't working: the next start goes without.
    #[cfg(target_os = "windows")]
    fn brings_nothing(&self, source: SourceId) -> bool {
        let screen = matches!(source, SourceId::Display(_));
        let nothing = screen && self.graphics.is_some_and(|opened| opened.elapsed() >= capture::ANSWER_WAIT);
        if nothing {
            capture::no_answer();
        }
        nothing
    }
    #[cfg(target_os = "macos")]
    fn brings_nothing(&self, _: SourceId) -> bool {
        false
    }

    /// Whether there are no pictures to expect now: a game picked from RustCord is minimized
    /// until the switch back to it.
    fn hidden(&self, source: SourceId) -> bool {
        #[cfg(target_os = "windows")]
        return capture::source_minimized(source);
        #[cfg(target_os = "macos")]
        {
            let _ = source;
            self.window.as_ref().is_some_and(|window| !window.shown)
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl Drop for Capturing {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

/// Takes a screen or window up again when its capture ends by itself: a game going
/// fullscreen changes the screen's mode, or closes its window and opens another (#578); macOS
/// ends captures when its screens change.
#[cfg(any(target_os = "windows", target_os = "macos"))]
struct Resume {
    #[cfg(target_os = "windows")]
    window: Option<capture::Followed>,
    /// Whether a new window of the application may take its place.
    #[cfg(target_os = "windows")]
    follow: bool,
    /// The latest times it was taken up again.
    times: Vec<std::time::Instant>,
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl Resume {
    /// How long to look for it, and how often.
    const PATIENCE: std::time::Duration = std::time::Duration::from_secs(6);
    /// How long to look for a game's next window: its launcher comes back some seconds after a match.
    #[cfg(target_os = "windows")]
    const PATIENCE_GAME: std::time::Duration = std::time::Duration::from_secs(15);
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(200);
    /// A capture that keeps ending is given up after this many in a minute.
    const MOST: usize = 5;

    #[cfg(target_os = "windows")]
    fn new(settings: Settings) -> Self {
        Self {
            window: match settings.source {
                SourceId::Window(id) => capture::Followed::new(id),
                _ => None,
            },
            follow: settings.follow,
            times: Vec::new(),
        }
    }
    #[cfg(target_os = "macos")]
    fn new(_: Settings) -> Self {
        Self { times: Vec::new() }
    }

    #[cfg(target_os = "windows")]
    fn tick(&mut self) {
        if let Some(window) = &mut self.window {
            window.tick();
        }
    }

    fn patience(&self) -> std::time::Duration {
        #[cfg(target_os = "windows")]
        if self.follow && self.window.as_ref().is_some_and(capture::Followed::is_game) {
            return Self::PATIENCE_GAME;
        }
        Self::PATIENCE
    }

    /// What to capture now, if it is there.
    fn source(&self, settings: Settings) -> Option<SourceId> {
        match settings.source {
            #[cfg(target_os = "windows")]
            SourceId::Window(_) => self
                .window
                .as_ref()
                .and_then(|window| window.window(self.follow))
                .map(SourceId::Window),
            source => Some(source),
        }
    }

    /// The capture that carries on, or `None` when the share is `over` meanwhile.
    fn again(
        &mut self,
        settings: &mut Settings,
        pick: Option<&Pick>,
        shared: &Shared,
        audio: &Option<tokio::sync::mpsc::Sender<AudioChunk>>,
        over: impl Fn() -> bool,
    ) -> Result<Option<Capturing>, &'static str> {
        let lost = std::time::Instant::now();
        self.times
            .retain(|at| lost.duration_since(*at) < std::time::Duration::from_secs(60));
        if self.times.len() >= Self::MOST {
            return Err(ENDED);
        }
        self.times.push(lost);
        while lost.elapsed() < self.patience() {
            if over() {
                return Ok(None);
            }
            if let Some(source) = self.source(*settings) {
                let next = Settings { source, ..*settings };
                if let Ok(capture) = Capturing::start(next, pick, shared, audio.clone()) {
                    log::info!(
                        "Go Live: the capture ended by itself; {} after {} ms",
                        if source == settings.source { "taken up again" } else { "following the application's new window" },
                        lost.elapsed().as_millis()
                    );
                    #[cfg(target_os = "windows")]
                    if source != settings.source
                        && let SourceId::Window(id) = source
                    {
                        self.window = capture::Followed::new(id);
                        shared.followed.store(id, Ordering::Release);
                    }
                    *settings = next;
                    return Ok(Some(capture));
                }
            }
            std::thread::sleep(Self::PAUSE);
        }
        Err(ENDED)
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
const ENDED: &str = "The selected screen or window stopped sharing";

/// Windows already paces screen pictures before GPU readback, and macOS' capture does the
/// same. A slow readback followed by a fast one can deliver two on-time pictures close
/// together. Only cameras and repeats of the last picture for a keyframe request need pacing
/// here.
#[cfg(any(test, target_os = "windows", target_os = "macos"))]
fn encode_due(
    settings: Settings,
    fresh: bool,
    now: std::time::Instant,
    next: &mut std::time::Instant,
) -> bool {
    use std::time::Duration;
    let interval = Duration::from_secs_f64(1.0 / f64::from(settings.fps));
    let camera = matches!(settings.source, SourceId::Camera(_));
    if fresh && !camera {
        *next = now + interval;
    } else {
        if now + Duration::from_millis(2) < *next {
            return false;
        }
        // (A camera's late picture is followed by one that is on time; a repeat by the next
        // repeat, which would only crowd out the screen's own pictures.)
        let least = if camera { interval / 2 } else { interval };
        *next = (*next + interval).max(now + least);
    }
    true
}

/// When the picture that is already there goes out again, though no new one has come: because
/// the pointer moved over it, or because the transport was behind when it was new. A screen that
/// keeps changing brings its next picture, with all of that in it, within about an interval.
#[cfg(any(test, target_os = "windows", target_os = "macos"))]
fn repeat_due(
    settings: Settings,
    fresh_at: std::time::Instant,
    next: std::time::Instant,
) -> std::time::Instant {
    let interval = std::time::Duration::from_secs_f64(1.0 / f64::from(settings.fps));
    next.max(fresh_at + interval * 3 / 2)
}

/// How long to wait for a new picture before looking after the one that is there (see
/// [`repeat_due`]).
#[cfg(any(test, target_os = "windows", target_os = "macos"))]
fn repeat_wait(settings: Settings, due: std::time::Instant, now: std::time::Instant) -> std::time::Duration {
    use std::time::Duration;
    let interval = Duration::from_secs_f64(1.0 / f64::from(settings.fps));
    match due.checked_duration_since(now) {
        Some(left) if left >= Duration::from_millis(1) => left,
        _ => interval,
    }
    .min(IDLE_WAIT)
}

/// How long to wait for a new picture while nothing else is to be done.
#[cfg(any(test, target_os = "windows", target_os = "macos"))]
const IDLE_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// Keep the last picture (including its pointer) pending if it arrives inside the
/// preview interval. A receive timeout can then publish it once if the desktop goes still.
#[cfg(any(target_os = "windows", target_os = "macos"))]
#[derive(Default)]
struct PreviewPacer {
    last: Option<std::time::Instant>,
    pending: bool,
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl PreviewPacer {
    fn due(&mut self, fresh: bool, now: std::time::Instant, wanted: &AtomicBool) -> bool {
        self.pending |= fresh;
        if !self.pending
            || self.last.is_some_and(|at| now.duration_since(at) < PREVIEW_INTERVAL)
            || !wanted.swap(false, Ordering::AcqRel)
        {
            return false;
        }
        self.pending = false;
        self.last = Some(now);
        true
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn encode_loop(
    shared: &Shared,
    send: &tokio::sync::mpsc::Sender<EncodedFrame>,
    audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    changes: &std::sync::mpsc::Receiver<Change>,
) -> Result<(), &'static str> {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    let Shared {
        stop,
        ready,
        keyframe,
        bitrate,
        audio_epoch,
        preview,
        preview_wanted,
        ..
    } = shared;
    let mut settings = shared.settings;
    if stop.load(Ordering::Acquire) || send.is_closed() {
        return Ok(());
    }
    let mut pick = shared.pick.clone();
    // RTP timestamps count from the start of this share, across changes of what it shows.
    let origin = Instant::now();
    let mut capture = Capturing::start(settings, pick.as_ref(), shared, audio.clone())?;
    let mut resume = Resume::new(settings);
    let mut encoding: Option<ScreenEncoder> = None;
    let mut shrink = adapt::Shrink::new(Instant::now());
    let mut settle = adapt::Settle::default();
    let mut first_frame_deadline = Some(Instant::now() + Duration::from_secs(15));
    let mut next_frame = Instant::now();
    let mut latest_frame: Option<Shot> = None;
    let mut fresh_at = Instant::now();
    // Whether viewers haven't been sent the latest picture as it is now.
    let mut unsent = false;
    let mut publisher = Publisher::new(preview.clone());
    let mut preview_pacer = PreviewPacer::default();

    while !stop.load(Ordering::Acquire) && !send.is_closed() {
        let mut switched = false;
        if let Ok((next, next_pick, reply)) = changes.try_recv() {
            #[cfg(target_os = "windows")]
            let answered = capture.graphics.is_some();
            // The old capture ends before the new one starts: Windows 10 duplicates a screen
            // for one capture at a time.
            drop(capture);
            let started = Capturing::start(next, next_pick.as_ref(), shared, audio.clone());
            if started.is_ok() {
                shared.followed.store(0, Ordering::Release);
            }
            let _ = reply.send(started.as_ref().map(|_| ()).map_err(|error| *error));
            capture = match started {
                Ok(started) => {
                    settings = next;
                    pick = next_pick;
                    started
                }
                // What was shared before carries on; if even that fails, the share ends.
                Err(_) => {
                    #[cfg(target_os = "windows")]
                    if answered {
                        capture::ask_again();
                    }
                    Capturing::start(settings, pick.as_ref(), shared, audio.clone())?
                }
            };
            switched = true;
            resume = Resume::new(settings);
        } else if capture.ended() || (first_frame_deadline.is_some() && capture.brings_nothing(settings.source)) {
            if matches!(settings.source, SourceId::Camera(_)) {
                return Err("The camera stopped; it may have been unplugged");
            }
            // Nor does a closed window come back.
            #[cfg(target_os = "macos")]
            if capture.refused.load(Ordering::Acquire)
                || capture.window.as_ref().is_some_and(|window| window.closed)
            {
                return Err(ENDED);
            }
            drop(capture);
            let over = || stop.load(Ordering::Acquire) || send.is_closed();
            match resume.again(&mut settings, pick.as_ref(), shared, &audio, over)? {
                Some(again) => capture = again,
                None => return Ok(()),
            }
            switched = true;
        }
        if switched {
            // A new size or rate needs a new encoder, which starts with a keyframe; system
            // audio from the old capture is left behind.
            audio_epoch.fetch_add(1, Ordering::AcqRel);
            encoding = None;
            shrink = adapt::Shrink::new(Instant::now());
            settle = adapt::Settle::default();
            keyframe.store(true, Ordering::Release);
            latest_frame = None;
            unsent = false;
            preview_pacer = PreviewPacer::default();
            first_frame_deadline = Some(Instant::now() + Duration::from_secs(15));
            next_frame = Instant::now();
        }
        let now = Instant::now();
        let repeat = if unsent || capture.draws_pointer() {
            Some(repeat_due(settings, fresh_at, next_frame))
        } else {
            settle.due(fresh_at, next_frame, now)
        };
        let wait = match repeat.filter(|_| latest_frame.is_some()) {
            Some(due) => repeat_wait(settings, due, now),
            None => IDLE_WAIT,
        };
        let frame = match capture.next(wait) {
            Ok(frame) => {
                capture.pending.store(false, Ordering::Release);
                Some(frame)
            }
            Err(_) if stop.load(Ordering::Acquire) || send.is_closed() => break,
            // The capture has just ended by itself: seen to above.
            Err(mpsc::RecvTimeoutError::Disconnected) if capture.stopped.load(Ordering::Acquire) => {
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout)
                if first_frame_deadline.is_none_or(|deadline| Instant::now() < deadline) =>
            {
                None
            }
            Err(mpsc::RecvTimeoutError::Timeout) if capture.hidden(settings.source) => {
                first_frame_deadline = Some(Instant::now() + Duration::from_secs(15));
                None
            }
            Err(_) => {
                return Err(
                    "No screen frames received; check the selected source and screen recording permission",
                );
            }
        };
        if stop.load(Ordering::Acquire) || send.is_closed() {
            break;
        }
        #[cfg(target_os = "windows")]
        {
            if let Some(watch) = &mut capture.fullscreen {
                watch.tick();
            }
            resume.tick();
        }
        let now = Instant::now();
        let fresh = frame.is_some();
        // (A new picture; or the last one, once it is due, with the pointer elsewhere.)
        let mut changed = fresh;
        if fresh {
            first_frame_deadline = None;
            fresh_at = now;
        } else if now + Duration::from_millis(2) >= repeat_due(settings, fresh_at, next_frame) {
            changed = capture.point(&mut latest_frame, false);
        }
        unsent |= changed;
        let again = settle
            .due(fresh_at, next_frame, now)
            .is_some_and(|due| now + Duration::from_millis(2) >= due);
        let previous = latest_frame.take();
        let encode = retain_screen_frame(
            &mut latest_frame,
            previous,
            frame,
            ready.load(Ordering::Acquire),
            keyframe.load(Ordering::Acquire) || unsent || again,
            &capture.recycle,
        )?;
        if fresh {
            capture.point(&mut latest_frame, true);
        }
        if preview_pacer.due(changed, now, preview_wanted) {
            let frame = latest_frame.as_ref().expect("pending preview frame");
            let (width, height) = frame.size();
            let (width, height) = preview_size(width, height, PREVIEW_WIDTH);
            let mut result = Ok(());
            publisher.publish(width, height, |out| {
                result = frame.preview(width, height, out);
            })?;
            result?;
        }
        // Local capture remains available while alone; only secure media is encoded or queued.
        if !ready.load(Ordering::Acquire) {
            encoding = None;
            keyframe.store(true, Ordering::Release);
            continue;
        }
        let target = bitrate
            .load(Ordering::Acquire)
            .clamp(MIN_BIT_RATE, settings.bit_rate());
        if shrink.tick(settings, target, now) {
            // The picture that is there goes out in its new size.
            encoding = None;
            keyframe.store(true, Ordering::Release);
            continue;
        }
        if !encode {
            continue;
        }
        if !encode_due(settings, fresh, now, &mut next_frame) {
            continue;
        }
        // Drop before encoding while the transport is behind, so the encoder never references
        // a picture the receiver did not get.
        if send.capacity() == 0 {
            // (It goes out later, unless a newer one comes before.)
            if changed {
                preview.stats.dropped(1);
            }
            continue;
        }
        if encoding.is_none() {
            let sent = shrink.apply(settings);
            log::info!("video: encoding {}x{} at {} fps", sent.width, sent.height, sent.fps);
            preview.stats.set_size(sent.width as usize, sent.height as usize);
            encoding = Some(ScreenEncoder::new(sent, target)?);
        }
        let encoder = encoding.as_mut().expect("secure screen encoder");
        if encoder.set_bitrate(target)? {
            keyframe.store(true, Ordering::Release);
        }
        // Retain one current source snapshot, never encoded media, for a viewer's keyframe
        // request on an unchanged desktop.
        let force_keyframe = keyframe.swap(false, Ordering::AcqRel);
        let new = std::mem::take(&mut unsent) || force_keyframe;
        let encoded = encoder.encode(
            latest_frame.as_ref().expect("latest screen frame"),
            force_keyframe,
        );
        if encoded.is_err() && shrink.give_up() {
            // Not every encoder scales the pictures it gets.
            encoding = None;
            unsent = true;
            keyframe.store(true, Ordering::Release);
            continue;
        }
        let (data, is_keyframe) = encoded?;
        preview.stats.set_engine(encoder.engine());
        settle.encoded(settings, target, new, data.len(), now);
        if new {
            shrink.encoded(data.len());
        } else {
            next_frame = next_frame.max(now + adapt::Settle::INTERVAL);
        }
        if force_keyframe && (data.is_empty() || !is_keyframe) {
            keyframe.store(true, Ordering::Release);
        }
        if data.is_empty() {
            // (Viewers still have to see what is new about it.)
            unsent |= new;
            preview.stats.dropped(1);
            continue;
        }
        if !ready.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
            continue;
        }
        let frame = EncodedFrame {
            data,
            // When the picture was taken, not when its encoding ended: how long that took
            // differs from picture to picture, and viewers pace them by this.
            timestamp: (now.duration_since(origin).as_micros() * 90 / 1000) as u32,
            captured: now,
            keyframe: is_keyframe,
        };
        if send.try_send(frame).is_err() {
            preview.stats.dropped(1);
            keyframe.store(true, Ordering::Release);
        }
    }
    Ok(())
}

/// Keep the newest captured picture (returning the replaced buffer to capture) and decide
/// whether to encode now: fresh pictures always, the retained one when it is `wanted` again
/// (for a keyframe request, or as it changed).
#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))] // Windows and macOS capture.
fn retain_screen_frame<P: Picture>(
    latest: &mut Option<P>,
    previous: Option<P>,
    frame: Option<P>,
    ready: bool,
    wanted: bool,
    recycle: &std::sync::mpsc::SyncSender<Vec<u8>>,
) -> Result<bool, &'static str> {
    let fresh = frame.is_some();
    match frame {
        Some(frame) => {
            if let Err(error) = frame.validate() {
                *latest = previous;
                return Err(error);
            }
            if let Some(memory) = previous.and_then(Picture::into_memory) {
                let _ = recycle.try_send(memory);
            }
            *latest = Some(frame);
        }
        None => *latest = previous,
    }
    Ok(ready && latest.is_some() && (fresh || wanted))
}

/// Screen encoder preferring the system's hardware H.264 encoder (Media Foundation,
/// VideoToolbox) and falling back to OpenH264 when it is unavailable or fails mid-stream.
#[cfg(any(target_os = "windows", target_os = "macos"))]
struct ScreenEncoder {
    software: Option<openh264::encoder::Encoder>,
    /// Reused I420 picture for OpenH264.
    i420: Vec<u8>,
    hardware: Option<hardware::Encoder>,
    settings: Settings,
    bitrate: u32,
    left_out: LeftOut,
}

/// How many pictures in a row the hardware encoder made that can't go out.
#[cfg(any(target_os = "windows", target_os = "macos"))]
#[derive(Default)]
struct LeftOut(u32);

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl LeftOut {
    /// After so many, some three seconds, the encoder is no good: it is always too slow, say.
    const MOST: u32 = 12;

    /// What goes out of what the encoder made of a picture. One over the transport limit, or one
    /// a busy graphics card doesn't get done in time, is left out: that is no broken encoder.
    /// Viewers can go on only from a keyframe then: any other picture refers to that one.
    fn judge(
        &mut self,
        encoded: Result<(Vec<u8>, bool), &'static str>,
    ) -> Result<(Vec<u8>, bool), &'static str> {
        let reason = match encoded {
            Ok((picture, keyframe)) if keyframe || self.0 == 0 => {
                self.0 = 0;
                return Ok((picture, keyframe));
            }
            Ok(_) => "The hardware encoder makes no keyframe",
            Err(reason @ (OVERSIZED | LATE)) => reason,
            Err(reason) => return Err(reason),
        };
        if self.0 == 0 {
            log::info!("video: a picture is left out ({reason})");
        }
        self.0 += 1;
        if self.0 < Self::MOST { Ok((Vec::new(), false)) } else { Err(reason) }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl ScreenEncoder {
    fn new(settings: Settings, bitrate: u32) -> Result<Self, &'static str> {
        let config = HardwareConfig {
            width: settings.width,
            height: settings.height,
            fps: settings.fps,
            bit_rate: bitrate,
            max_bytes: MAX_ENCODED_BYTES,
            keyframe_interval: settings.fps * KEYFRAME_SECONDS,
        };
        let hardware = crate::settings::video_hardware_acceleration()
            .then(|| hardware::Encoder::new(config))
            .and_then(|opened| opened.map_err(|reason| log::info!("video: {reason}")).ok());
        let software = if hardware.is_none() {
            Some(encoder(settings, bitrate)?)
        } else {
            None
        };
        Ok(Self {
            software,
            i420: Vec::new(),
            hardware,
            settings,
            bitrate,
            left_out: LeftOut::default(),
        })
    }

    fn set_bitrate(&mut self, bitrate: u32) -> Result<bool, &'static str> {
        if self.bitrate == bitrate {
            return Ok(false);
        }
        if self
            .hardware
            .as_mut()
            .is_some_and(|encoder| encoder.set_bitrate(bitrate).is_ok())
        {
            self.bitrate = bitrate;
            return Ok(false);
        }
        if self
            .software
            .as_mut()
            .is_some_and(|encoder| set_software_bitrate(encoder, self.bitrate, bitrate))
        {
            self.bitrate = bitrate;
            return Ok(false);
        }
        // Reopen encoders that refuse a live rate change at the target rate.
        // Release scarce hardware sessions before requesting their replacement.
        self.hardware = None;
        *self = Self::new(self.settings, bitrate)?;
        Ok(true)
    }

    fn engine(&self) -> Engine {
        if self.hardware.is_some() {
            hardware::ENGINE
        } else {
            Engine::OpenH264
        }
    }

    fn encode(
        &mut self,
        frame: &impl Picture,
        force_keyframe: bool,
    ) -> Result<(Vec<u8>, bool), &'static str> {
        let size = (self.settings.width as usize, self.settings.height as usize);
        let mut software_force = force_keyframe;
        if let Some(hardware) = self.hardware.as_mut() {
            let force_keyframe = force_keyframe || self.left_out.0 > 0;
            match self.left_out.judge(frame.encode_hardware(hardware, size, force_keyframe)) {
                Ok(encoded) => return Ok(encoded),
                Err(reason) => log::warn!("video: {reason}; encoding in software from here on"),
            }
            // The viewer must restart from a keyframe once the software encoder takes over.
            self.hardware = None;
            self.software = Some(encoder(self.settings, self.bitrate)?);
            software_force = true;
        }
        frame.encode_software(
            self.software.as_mut().expect("software screen encoder"),
            &mut self.i420,
            size,
            software_force,
        )
    }
}

/// Encode an NV12 picture that already has the encoder's size with OpenH264, which wants its
/// two colour planes apart.
#[cfg(any(test, target_os = "macos"))]
fn encode_nv12(
    encoder: &mut openh264::encoder::Encoder,
    colours: &mut Vec<u8>,
    planes: &crate::video_rgba::Planes<'_>,
    (width, height): (usize, usize),
    force_keyframe: bool,
) -> Result<(Vec<u8>, bool), &'static str> {
    const INVALID: &str = "Invalid screen encoder color planes";
    planes.validate()?;
    let crate::video_rgba::Chroma::Interleaved { uv, stride } = planes.chroma else {
        return Err(INVALID);
    };
    let luma = planes.y.get(..planes.y_stride * height).ok_or(INVALID)?;
    if (planes.width, planes.height) != (width, height)
        || !width.is_multiple_of(2)
        || !height.is_multiple_of(2)
    {
        return Err(INVALID);
    }
    colours.resize(width * height / 2, 0);
    let (u, v) = colours.split_at_mut(width * height / 4);
    for ((row, u), v) in uv
        .chunks(stride)
        .zip(u.chunks_exact_mut(width / 2))
        .zip(v.chunks_exact_mut(width / 2))
    {
        for ((pair, u), v) in row.as_chunks::<2>().0.iter().zip(u).zip(v) {
            [*u, *v] = *pair;
        }
    }
    encode_yuv(
        encoder,
        &openh264::formats::YUVSlices::new(
            (luma, u, v),
            (width, height),
            (planes.y_stride, width / 2, width / 2),
        ),
        force_keyframe,
    )
}

/// Scale `frame` into a reused I420 picture of `width` x `height` and encode it with
/// OpenH264.
#[cfg(any(target_os = "windows", target_os = "macos"))]
fn encode_bgra(
    encoder: &mut openh264::encoder::Encoder,
    i420: &mut Vec<u8>,
    frame: &RawFrame,
    (width, height): (usize, usize),
    force_keyframe: bool,
) -> Result<(Vec<u8>, bool), &'static str> {
    i420.resize(width * height * 3 / 2, 0);
    convert::bgra_to_yuv420(frame, width, height, convert::Chroma::Planar, i420)?;
    let (y, chroma) = i420.split_at(width * height);
    let (u, v) = chroma.split_at(width * height / 4);
    encode_yuv(
        encoder,
        &openh264::formats::YUVSlices::new(
            (y, u, v),
            (width, height),
            (width, width / 2, width / 2),
        ),
        force_keyframe,
    )
}

/// Let a running OpenH264 encoder aim for another rate; the pictures go on without a
/// keyframe. False if it can't, as before its first picture.
#[allow(unsafe_code)]
pub(crate) fn set_software_bitrate(
    encoder: &mut openh264::encoder::Encoder,
    current: u32,
    bitrate: u32,
) -> bool {
    use openh264_sys2::{
        ENCODER_OPTION, ENCODER_OPTION_BITRATE, ENCODER_OPTION_MAX_BITRATE, SBitrateInfo,
        SPATIAL_LAYER_0,
    };
    let mut set = |option: ENCODER_OPTION, rate: u32| {
        let mut info = SBitrateInfo {
            iLayer: SPATIAL_LAYER_0,
            iBitrate: rate as i32,
        };
        // SAFETY: the encoder is alive and used by this thread alone, and OpenH264 only reads
        // the `SBitrateInfo` both options take, during the call.
        unsafe { encoder.raw_api().set_option(option, (&raw mut info).cast()) == 0 }
    };
    // It refuses a rate above its maximum, and a maximum below its rate.
    let maximum = bitrate / 2 * 3;
    if bitrate > current {
        set(ENCODER_OPTION_MAX_BITRATE, maximum) && set(ENCODER_OPTION_BITRATE, bitrate)
    } else {
        set(ENCODER_OPTION_BITRATE, bitrate) && set(ENCODER_OPTION_MAX_BITRATE, maximum)
    }
}

#[cfg(test)]
pub(crate) fn i420_to_nv12(
    y: &[u8],
    u: &[u8],
    v: &[u8],
    output: &mut [u8],
) -> Result<(), &'static str> {
    if u.len() != v.len() || y.len() != u.len() * 4 || output.len() != y.len() + u.len() + v.len() {
        return Err("Invalid screen encoder color planes");
    }
    output[..y.len()].copy_from_slice(y);
    for (pair, (&u, &v)) in output[y.len()..]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(u.iter().zip(v))
    {
        pair.copy_from_slice(&[u, v]);
    }
    Ok(())
}

pub(crate) fn encoder(
    settings: Settings,
    bitrate: u32,
) -> Result<openh264::encoder::Encoder, &'static str> {
    use openh264::{
        OpenH264API,
        encoder::{
            BitRate, Complexity, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, QpRange,
            RateControlMode, UsageType,
        },
    };
    // Its mode for screens finds text that scrolled, but makes a keyframe of every picture that
    // changed all over and then sends several times the bitrate asked for, which is no good for
    // games and videos. So it is for the text quality alone.
    let text = settings.share && settings.fps == TEXT_FPS;
    let usage = if text {
        UsageType::ScreenContentRealTime
    } else {
        UsageType::CameraVideoRealTime
    };
    let config = EncoderConfig::new()
        .bitrate(BitRate::from_bps(
            bitrate.clamp(MIN_BIT_RATE, settings.bit_rate()),
        ))
        .max_frame_rate(FrameRate::from_hz(settings.fps as f32))
        .usage_type(usage)
        .scene_change_detect(text)
        // Rather a coarse picture for a moment than one the connection can't carry.
        .qp(QpRange::new(10, 51))
        .rate_control_mode(RateControlMode::Bitrate)
        .complexity(Complexity::Low)
        // RustCord: under a tight bitrate (Discord caps streams without Nitro near 4 Mbit/s)
        // OpenH264 kept the picture sharp by skipping frames, so 1080p60 fell to about 17 fps.
        // The frame rate asked for is kept; the picture is coarser instead.
        .skip_frames(false)
        .num_threads(encoder_threads())
        .intra_frame_period(IntraFramePeriod::from_num_frames(
            settings.fps * KEYFRAME_SECONDS,
        ));
    Encoder::with_api_config(OpenH264API::from_source(), config)
        .map_err(|_| "Screen video encoder is unavailable")
}

fn encoder_threads() -> u16 {
    std::thread::available_parallelism().map_or(2, |count| count.get().clamp(2, 8) as u16)
}

fn encode_yuv(
    encoder: &mut openh264::encoder::Encoder,
    yuv: &impl openh264::formats::YUVSource,
    force_keyframe: bool,
) -> Result<(Vec<u8>, bool), &'static str> {
    if force_keyframe {
        encoder.force_intra_frame();
    }
    let encoded = encoder
        .encode(yuv)
        .map_err(|_| "Screen video encoding failed")?;
    let is_keyframe = matches!(encoded.frame_type(), openh264::encoder::FrameType::IDR);
    let mut encoded_len = 0usize;
    for layer_index in 0..encoded.num_layers() {
        let layer = encoded
            .layer(layer_index)
            .ok_or("Screen video encoder returned an invalid layer")?;
        for nal_index in 0..layer.nal_count() {
            encoded_len = encoded_len
                .checked_add(
                    layer
                        .nal_unit(nal_index)
                        .ok_or("Screen video encoder returned an invalid NAL")?
                        .len(),
                )
                .filter(|length| *length <= MAX_ENCODED_BYTES)
                .ok_or("Encoded screen frame exceeds the sharing limit; choose a lower quality")?;
        }
    }
    let mut data = Vec::with_capacity(encoded_len);
    encoded.write_vec(&mut data);
    Ok((data, is_keyframe))
}

#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))] // Windows and macOS capture.
fn validate_frame(frame: &RawFrame) -> Result<(usize, usize), &'static str> {
    let row_bytes = (frame.width as usize)
        .checked_mul(4)
        .ok_or("Screen capture returned an unsupported frame size")?;
    let required = frame
        .stride
        .checked_mul(frame.height as usize)
        .ok_or("Screen capture returned an unsupported frame size")?;
    // A pixel budget, not 3840 wide by 2160 tall: a portrait or ultrawide screen fits it too.
    if frame.width == 0
        || frame.height == 0
        || frame.data.len() > MAX_RAW_BYTES
        || frame.stride < row_bytes
        || required > frame.data.len()
    {
        return Err("Screen capture returned an unsupported frame size");
    }

    Ok((row_bytes, required))
}

/// A preview size at most `max_width` wide with the source's aspect ratio.
pub(crate) fn preview_size(width: usize, height: usize, max_width: usize) -> (usize, usize) {
    let max_width = max_width.max(1);
    if width <= max_width {
        return (width.max(1), height.max(1));
    }
    (max_width, ((height * max_width + width / 2) / width).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quality(max_height: u32, fps: u32) -> crate::StreamQuality {
        crate::StreamQuality { max_height, fps }
    }

    #[test]
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn a_final_pointer_update_reaches_the_preview_once_on_idle() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let wanted = AtomicBool::new(true);
        let mut preview = PreviewPacer::default();
        assert!(preview.due(true, start, &wanted));
        wanted.store(true, Ordering::Release);
        assert!(!preview.due(true, start + Duration::from_millis(17), &wanted));
        assert!(preview.due(false, start + Duration::from_millis(117), &wanted));
        wanted.store(true, Ordering::Release);
        assert!(!preview.due(false, start + Duration::from_millis(217), &wanted));
        assert!(wanted.load(Ordering::Acquire));
    }

    #[test]
    fn jitter_after_capture_does_not_drop_paced_screen_frames() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        for source in [SourceId::Display(1), SourceId::Window(2)] {
            let settings = Settings::new(source, (1920, 1080), quality(720, 60), false).unwrap();
            let mut next = start;
            // Captured at 0, 17, 33 and 50 ms, with alternating 13 and 1 ms readback.
            for ms in [13, 18, 46, 51] {
                assert!(encode_due(settings, true, start + Duration::from_millis(ms), &mut next));
            }
            assert!(!encode_due(settings, false, start + Duration::from_millis(55), &mut next));
            assert!(encode_due(settings, false, start + Duration::from_millis(68), &mut next));
        }
        let camera = Settings::new(SourceId::Camera(1), (1280, 720), quality(720, 30), false).unwrap();
        let mut next = start;
        assert!(encode_due(camera, true, start, &mut next));
        assert!(!encode_due(camera, true, start + Duration::from_millis(10), &mut next));
    }

    /// The pictures sent of a screen, in milliseconds: new ones come at `fresh`, and the pointer
    /// moves over it all the time.
    fn sent_while_pointing(fps: u32, fresh: &[u64], until: u64) -> Vec<u64> {
        use std::time::{Duration, Instant};
        let settings = Settings::new(SourceId::Window(2), (1920, 1080), quality(720, fps), false).unwrap();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let (mut next, mut fresh_at, mut now) = (start, start, 0);
        let mut coming = fresh.iter().copied().peekable();
        let mut sent = Vec::new();
        while now < until {
            let due = repeat_due(settings, fresh_at, next);
            let wait = repeat_wait(settings, due, at(now));
            assert!(wait >= Duration::from_millis(1) && wait <= IDLE_WAIT);
            let timeout = now + wait.as_micros().div_ceil(1000) as u64;
            let new = coming.next_if(|ms| *ms <= timeout);
            now = new.unwrap_or(timeout).max(now);
            if new.is_some() {
                fresh_at = at(now);
            } else if at(now + 2) < repeat_due(settings, fresh_at, next) {
                continue;
            }
            if encode_due(settings, new.is_some(), at(now), &mut next) {
                sent.push(now);
            }
        }
        sent
    }

    #[test]
    fn a_pointer_moves_on_over_a_still_screen() {
        // One picture, then nothing: the pointer alone is sent at the stream's rate.
        let sent = sent_while_pointing(30, &[0], 1000);
        assert_eq!(sent[0], 0);
        assert!((27..=31).contains(&sent.len()), "{sent:?}");
        // (After the first it waits half a picture longer.)
        assert!(sent.windows(2).all(|pair| (33..=52).contains(&(pair[1] - pair[0]))), "{sent:?}");
        // Fewer, at five a second.
        let slow = sent_while_pointing(5, &[0], 2000);
        assert!((9..=11).contains(&slow.len()), "{slow:?}");
        // A game brings its own pictures: the pointer adds none, even when they are uneven.
        let game: Vec<u64> = (0..60).map(|i| i * 50 / 3 + [0, 4, 1, 6][i as usize % 4]).collect();
        assert_eq!(sent_while_pointing(60, &game, 980), game);
        // It goes on between the pictures of a slow screen, but not faster than the stream.
        let film: Vec<u64> = (0..25).map(|i| i * 40).collect();
        let both = sent_while_pointing(60, &film, 1000);
        assert!((45..=62).contains(&both.len()), "{both:?}");
    }

    #[test]
    fn quality_presets_keep_aspect_ratio_even_sizes_and_discord_bitrates() {
        let source = SourceId::Display(7);
        let hd = Settings::new(source, (1920, 1080), quality(720, 30), false).unwrap();
        assert_eq!((hd.width, hd.height, hd.fps), (1280, 720, 30));
        assert_eq!(hd.bit_rate(), 3_500_000);
        let full = Settings::new(source, (2560, 1440), quality(1080, 60), true).unwrap();
        assert_eq!((full.width, full.height, full.fps), (1920, 1080, 60));
        assert_eq!(full.bit_rate(), 9_000_000);
        let qhd = Settings::new(source, (2560, 1440), quality(1440, 60), false).unwrap();
        assert_eq!(
            (qhd.width, qhd.height, qhd.bit_rate()),
            (2560, 1440, 9_000_000)
        );
        let qhd30 = Settings::new(source, (3840, 2160), quality(1440, 30), false).unwrap();
        assert_eq!(
            (qhd30.width, qhd30.height, qhd30.bit_rate()),
            (2560, 1440, 9_000_000)
        );
        for (size, fps, expected) in [
            ((1920, 1080), 30, 9_000_000),
            ((1280, 720), 60, 9_000_000),
            ((1280, 720), 15, 3_500_000),
            ((1920, 1080), 5, 9_000_000),
            ((3840, 2160), 60, 9_000_000),
            ((640, 360), 30, 3_500_000),
        ] {
            let settings = Settings::new(source, size, quality(0, fps), false).unwrap();
            assert_eq!(settings.bit_rate(), expected, "{size:?}@{fps}");
        }
        let ultrawide = Settings::new(source, (3440, 1440), quality(720, 15), false).unwrap();
        assert_eq!(
            (ultrawide.width, ultrawide.height, ultrawide.fps),
            (1720, 720, 15)
        );
        // "Clearer text" without Nitro: Source at 5 fps.
        let text = Settings::new(source, (2560, 1440), quality(0, 5), false).unwrap();
        assert_eq!((text.width, text.height, text.fps), (2560, 1440, 5));
        // A small window is never upscaled; odd sizes become even.
        let window =
            Settings::new(SourceId::Window(9), (801, 601), quality(1080, 30), false).unwrap();
        assert_eq!((window.width, window.height), (800, 600));
        // "Source" keeps the native size, capped at 4K.
        let native = Settings::new(source, (5120, 2880), quality(0, 30), false).unwrap();
        assert_eq!((native.width, native.height), (3840, 2160));
        let super_wide = Settings::new(source, (7680, 2160), quality(0, 30), false).unwrap();
        assert_eq!((super_wide.width, super_wide.height), (3840, 1080));
        assert!(Settings::new(source, (1, 1), quality(720, 30), false).is_err());
        assert!(Settings::new(SourceId::Window(0), (1280, 720), quality(720, 30), false).is_err());
    }

    #[test]
    fn source_ids_round_trip_and_reject_garbage() {
        for id in [
            SourceId::Display(42),
            SourceId::Window(u64::MAX),
            SourceId::Portal,
            SourceId::X11Desktop,
        ] {
            assert_eq!(SourceId::parse(&id.encode()), Some(id));
        }
        for bad in [
            "",
            "display",
            "display:",
            "display:0",
            "window:x",
            "tab:3",
            "portal:1",
            "Portal",
        ] {
            assert_eq!(SourceId::parse(bad), None, "{bad}");
        }
    }

    /// A portal source is sized after the pick: inside the bound the quality chose (and the
    /// stream announced), at the picked source's aspect ratio, never upscaled.
    #[test]
    fn a_portal_pick_is_fitted_inside_the_announced_size() {
        let bound = |max_height| {
            Settings::new(
                SourceId::Portal,
                (3840, 2160),
                quality(max_height, 60),
                false,
            )
            .unwrap()
        };
        assert_eq!((bound(720).width, bound(720).height), (1280, 720));
        assert_eq!((bound(0).width, bound(0).height), (3840, 2160));
        let size = |settings: Settings| (settings.width, settings.height, settings.fps);
        // A larger monitor is scaled down onto the bound.
        assert_eq!(size(bound(1080).fitted_to(2560, 1440)), (1920, 1080, 60));
        // A smaller window keeps its own (even) size.
        assert_eq!(size(bound(1080).fitted_to(1001, 701)), (1000, 700, 60));
        // Ultrawide and portrait sources keep their shape inside the bound.
        assert_eq!(size(bound(1080).fitted_to(3440, 1440)), (1920, 804, 60));
        assert_eq!(size(bound(720).fitted_to(1440, 2560)), (406, 720, 60));
        // A sliver keeps an edge the encoder accepts; an unknown size changes nothing.
        assert_eq!(size(bound(720).fitted_to(4000, 2)), (1280, 16, 60));
        assert_eq!(size(bound(720).fitted_to(0, 1080)), (1280, 720, 60));
        assert!(bound(720).fitted_to(4000, 2).valid());
    }

    #[test]
    fn idle_screen_keyframe_uses_latest_snapshot_only_when_ready() {
        let frame = |value| RawFrame {
            width: 2,
            height: 2,
            stride: 8,
            data: vec![value; 16],
        };
        let (recycle, returned) = std::sync::mpsc::sync_channel(2);
        let mut latest = None;
        let step = |latest: &mut Option<RawFrame>, frame, ready, keyframe| {
            let previous = latest.take();
            retain_screen_frame(latest, previous, frame, ready, keyframe, &recycle)
        };
        assert!(!step(&mut latest, None, true, true).unwrap());
        assert!(step(&mut latest, Some(frame(1)), true, false).unwrap());
        assert!(!step(&mut latest, None, true, false).unwrap());
        assert!(step(&mut latest, None, true, true).unwrap());
        // A security pause keeps tracking the source without encoding. Its newest snapshot
        // can be freshly encoded after readiness, even if no further capture event arrives.
        assert!(!step(&mut latest, Some(frame(2)), false, true).unwrap());
        assert_eq!(
            returned.try_recv().unwrap(),
            vec![1; 16],
            "replaced buffer reused"
        );
        assert!(!step(&mut latest, None, false, true).unwrap());
        assert!(step(&mut latest, None, true, true).unwrap());
        assert_eq!(latest.as_ref().unwrap().data, vec![2; 16]);
        let mut oversized = frame(3);
        oversized.width = 3841;
        assert!(step(&mut latest, Some(oversized), true, true).is_err());
        assert_eq!(latest.unwrap().data, vec![2; 16]);
    }

    #[test]
    fn a_portrait_or_ultrawide_screen_is_shared() {
        // A 3840x1100 display turned to portrait: taller than 4K, yet fewer pixels.
        let tall = RawFrame {
            width: 1100,
            height: 3840,
            stride: 1100 * 4,
            data: vec![0; 1100 * 3840 * 4],
        };
        assert!(validate_frame(&tall).is_ok());
        let wide = RawFrame {
            width: 5120,
            height: 1440,
            stride: 5120 * 4,
            data: vec![0; 5120 * 1440 * 4],
        };
        assert!(validate_frame(&wide).is_ok());
        // More pixels than 4K stays refused.
        let big = RawFrame {
            width: 5120,
            height: 2160,
            stride: 5120 * 4,
            data: vec![0; 5120 * 2160 * 4],
        };
        assert!(validate_frame(&big).is_err());
        let source = SourceId::Display(1);
        let portrait = Settings::new(source, (1100, 3840), quality(1080, 30), false).unwrap();
        assert_eq!((portrait.width, portrait.height), (308, 1080));
    }

    #[test]
    fn preview_is_bounded_and_converts_padded_bgra() {
        let frame = RawFrame {
            width: 1,
            height: 2,
            stride: 8,
            data: vec![1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 0, 9, 9, 9, 9],
        };
        let mut out = [0; 8];
        convert::bgra_to_rgba(&frame, 1, 2, &mut out).unwrap();
        assert_eq!(out, [3, 2, 1, 255, 6, 5, 4, 255]);
        assert_eq!(preview_size(3840, 2160, 640), (640, 360));
        assert_eq!(preview_size(320, 200, 640), (320, 200));
        assert_eq!(preview_size(2560, 1440, PREVIEW_WIDTH), (1280, 720));
        // A 4:1 reduction averages its taps.
        let wide = RawFrame {
            width: 4,
            height: 1,
            stride: 16,
            data: vec![0, 0, 0, 0, 0, 0, 0, 0, 200, 200, 200, 0, 200, 200, 200, 0],
        };
        let mut out = [0; 4];
        convert::bgra_to_rgba(&wide, 1, 1, &mut out).unwrap();
        assert_eq!(out, [100, 100, 100, 255]);
        assert!(
            convert::bgra_to_rgba(
                &RawFrame {
                    width: 2,
                    height: 2,
                    stride: 4,
                    data: vec![0; 8],
                },
                1,
                1,
                &mut out
            )
            .is_err()
        );
    }

    #[derive(Clone, Copy, Debug)]
    enum Scene {
        /// Grainy, and everything in it moves sideways this many pixels a picture.
        Motion(usize),
        /// Black on white, scrolled this many pixels a picture.
        Text(usize),
        /// Like `Motion`, and something else entirely every tenth picture.
        Cuts,
    }
    /// Two seconds of it: the bits of the last one, how many pictures were keyframes, and how
    /// close the decoded ones are to it (PSNR).
    fn encode_scene(encoder: &mut openh264::encoder::Encoder, (width, height): (usize, usize), scene: Scene) -> (u32, usize, f64) {
        use openh264::formats::YUVSource;
        let mut decoder = openh264::decoder::Decoder::new().unwrap();
        let (mut bytes, mut keyframes, mut error, mut compared) = (0, 0, 0.0, 0);
        let mut seed = 1_u32;
        for index in 0..60 {
            let mut i420 = vec![128; width * height * 3 / 2];
            for (at, luma) in i420[..width * height].iter_mut().enumerate() {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let (x, y) = (at % width, at / width);
                *luma = match scene {
                    Scene::Text(speed) => {
                        let y = y + index * speed;
                        let letter = (x / 8) as u32 * 7919 + (y / 16) as u32 * 104_729;
                        let stroke = letter.wrapping_mul(2_654_435_761) >> ((x % 8 / 2 + y % 16 / 3 * 4) % 32) & 1;
                        if y % 16 < 12 && x % 8 < 6 && stroke == 1 { 20 } else { 235 }
                    }
                    Scene::Motion(_) | Scene::Cuts => {
                        let (speed, scene) = match scene {
                            Scene::Motion(speed) => (speed, 0.0),
                            _ => (6, (index / 10) as f64),
                        };
                        let (x, y) = ((x + index * speed) as f64, y as f64);
                        let texture = (x / (9.0 + scene)).sin() * (y / (7.0 + scene)).cos() * 50.0
                            + (x / 31.0 + y / (23.0 - scene)).sin() * 40.0;
                        (124.0 + texture + f64::from(seed >> 30)) as u8
                    }
                };
            }
            let (y, chroma) = i420.split_at(width * height);
            let (u, v) = chroma.split_at(width * height / 4);
            let strides = (width, width / 2, width / 2);
            let picture = openh264::formats::YUVSlices::new((y, u, v), (width, height), strides);
            let (encoded, keyframe) = encode_yuv(encoder, &picture, index == 0).unwrap();
            keyframes += usize::from(keyframe);
            let decoded = decoder.decode(&encoded).unwrap().expect("a picture");
            if index >= 30 {
                bytes += encoded.len();
                for (row, original) in y.chunks(width).enumerate() {
                    let decoded = &decoded.y()[row * decoded.strides().0..][..width];
                    for (a, b) in original.iter().zip(decoded) {
                        error += (f64::from(*a) - f64::from(*b)).powi(2);
                        compared += 1;
                    }
                }
            }
        }
        (bytes as u32 * 8, keyframes, 10.0 * (255.0_f64.powi(2) * f64::from(compared) / error).log10())
    }

    #[test]
    fn a_software_encoder_keeps_to_its_bitrate_in_motion_and_keeps_scrolled_text_sharp() {
        let encode = |fps, scene, bitrate| {
            let settings =
                Settings::new(SourceId::Display(1), (480, 272), quality(0, fps), false).unwrap();
            encode_scene(&mut encoder(settings, bitrate).unwrap(), (480, 272), scene)
        };
        for scene in [Scene::Motion(12), Scene::Cuts] {
            let (bits, keyframes, psnr) = encode(30, scene, 500_000);
            assert!((400_000..600_000).contains(&bits), "{scene:?}: {bits}");
            assert!(keyframes == 1 && psnr > 40.0, "{scene:?}: {keyframes}, {psnr} dB");
        }
        let (_, keyframes, psnr) = encode(TEXT_FPS, Scene::Text(16), 1_000_000);
        // (One every ten seconds, which are 50 pictures.)
        assert!(keyframes == 2 && psnr > 35.0, "{keyframes}, {psnr} dB");
    }

    #[test]
    fn a_running_software_encoder_follows_its_bitrate_both_ways() {
        let settings =
            Settings::new(SourceId::Display(1), (640, 360), quality(720, 30), false).unwrap();
        let mut encoder = encoder(settings, 300_000).unwrap();
        // Before the first picture, it has to be opened again instead.
        assert!(!set_software_bitrate(&mut encoder, 300_000, 400_000));
        let (low, ..) = encode_scene(&mut encoder, (480, 272), Scene::Motion(3));
        assert!(set_software_bitrate(&mut encoder, 300_000, 3_000_000));
        let (high, ..) = encode_scene(&mut encoder, (480, 272), Scene::Motion(3));
        assert!(set_software_bitrate(&mut encoder, 3_000_000, 300_000));
        let (low_again, ..) = encode_scene(&mut encoder, (480, 272), Scene::Motion(3));
        let rates = format!("{low} {high} {low_again}");
        assert!((240_000..360_000).contains(&low), "{rates}");
        assert!((2_000_000..3_500_000).contains(&high), "{rates}");
        assert!((100_000..360_000).contains(&low_again), "{rates}");
    }

    #[test]
    fn synthetic_frame_encodes_a_bounded_keyframe() {
        let settings =
            Settings::new(SourceId::Display(1), (1280, 720), quality(720, 30), false).unwrap();
        let frame = RawFrame {
            width: 64,
            height: 36,
            stride: 64 * 4 + 12,
            data: vec![255; (64 * 4 + 12) * 36],
        };
        let mut encoder = encoder(settings, settings.bit_rate()).unwrap();
        let (width, height) = (1280, 720);
        let mut i420 = vec![0; width * height * 3 / 2];
        convert::bgra_to_yuv420(&frame, width, height, convert::Chroma::Planar, &mut i420).unwrap();
        let (y, chroma) = i420.split_at(width * height);
        let (u, v) = chroma.split_at(width * height / 4);
        let (encoded, keyframe) = encode_yuv(
            &mut encoder,
            &openh264::formats::YUVSlices::new(
                (y, u, v),
                (width, height),
                (width, width / 2, width / 2),
            ),
            true,
        )
        .unwrap();
        assert!(keyframe);
        assert!(!encoded.is_empty() && encoded.len() <= MAX_ENCODED_BYTES);
        assert!(crate::video_codec::is_keyframe(&encoded));
    }

    #[test]
    fn interleaves_i420_chroma_for_windows_nv12() {
        let mut nv12 = [0; 12];
        i420_to_nv12(&[1, 2, 3, 4, 5, 6, 7, 8], &[9, 10], &[11, 12], &mut nv12).unwrap();
        assert_eq!(nv12, [1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 10, 12]);
        assert!(i420_to_nv12(&[0; 4], &[0; 2], &[0; 2], &mut [0; 8]).is_err());
    }

    /// What OpenH264 makes of a macOS capture whose rows are padded: the same picture as the
    /// one that went in, colours included.
    #[test]
    fn a_padded_nv12_picture_goes_through_openh264() {
        use crate::video_rgba::{Chroma, Planes};
        use openh264::formats::YUVSource;
        let settings =
            Settings::new(SourceId::Display(1), (640, 360), quality(720, 30), false).unwrap();
        let (width, height) = (640, 360);
        let (y_stride, stride) = (width + 64, width + 32);
        // Orange on the left, blue on the right, and garbage in the padding.
        let colour = |x: usize| if x < width / 2 { (150, 44, 192) } else { (62, 208, 100) };
        let mut y = vec![7; y_stride * height];
        for row in y.chunks_exact_mut(y_stride) {
            for (x, luma) in row[..width].iter_mut().enumerate() {
                *luma = colour(x).0;
            }
        }
        let mut uv = vec![250; stride * height / 2];
        for row in uv.chunks_exact_mut(stride) {
            for (x, pair) in row[..width].chunks_exact_mut(2).enumerate() {
                let (_, u, v) = colour(x * 2);
                pair.copy_from_slice(&[u, v]);
            }
        }
        let planes = |width| Planes {
            width,
            height,
            y: &y,
            y_stride,
            chroma: Chroma::Interleaved { uv: &uv, stride },
        };
        let mut software = encoder(settings, settings.bit_rate()).unwrap();
        let mut colours = Vec::new();
        let (encoded, keyframe) =
            encode_nv12(&mut software, &mut colours, &planes(width), (width, height), true).unwrap();
        assert!(keyframe && !encoded.is_empty());
        let mut decoder = openh264::decoder::Decoder::new().unwrap();
        let picture = decoder.decode(&encoded).unwrap().unwrap();
        assert_eq!(picture.dimensions(), (width, height));
        let (luma, chroma, _) = picture.strides();
        for (x, row) in [(100, 20), (300, 340), (340, 20), (600, 340)] {
            let (y, u, v) = colour(x);
            let near = |seen: u8, sent: u8| seen.abs_diff(sent) <= 5;
            let at = row / 2 * chroma + x / 2;
            assert!(near(picture.y()[row * luma + x], y), "luma at {x}, {row}");
            assert!(near(picture.u()[at], u) && near(picture.v()[at], v), "colour at {x}, {row}");
        }
        // Another size than the encoder's.
        assert!(encode_nv12(&mut software, &mut colours, &planes(638), (width, height), true).is_err());
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn only_a_keyframe_follows_a_picture_that_was_left_out() {
        let picture = |keyframe| Ok((vec![1], keyframe));
        let nothing = Ok((Vec::new(), false));
        let mut left_out = LeftOut::default();
        assert_eq!(left_out.judge(picture(false)), picture(false));
        for reason in [LATE, OVERSIZED] {
            assert_eq!(left_out.judge(Err(reason)), nothing);
            assert_eq!(left_out.judge(picture(false)), nothing);
            assert_eq!(left_out.judge(picture(true)), picture(true));
            assert_eq!(left_out.judge(picture(false)), picture(false));
        }
        assert_eq!(left_out.judge(Err("broken")), Err("broken"));
        // An encoder that gets none out is given up: one that is always late, or whose every
        // keyframe is too large, or that makes none.
        for others in [Err(LATE), Err(OVERSIZED), picture(false)] {
            let mut left_out = LeftOut::default();
            assert_eq!(left_out.judge(Err(LATE)), nothing);
            let given_up = (2..100).find(|_| left_out.judge(others.clone()).is_err());
            assert_eq!(given_up, Some(LeftOut::MOST));
        }
    }

    /// The real encoder path (the system's hardware encoder where there is one, else OpenH264)
    /// on a synthetic picture: no capture, window or network.
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn screen_encoder_produces_bounded_h264_keyframes_on_request() {
        let settings =
            Settings::new(SourceId::Display(1), (1920, 1080), quality(720, 30), false).unwrap();
        let mut encoder = ScreenEncoder::new(settings, settings.bit_rate()).unwrap();
        eprintln!("encoder: {}", encoder.engine().name());
        let mut data = vec![0u8; 1920 * 4 * 1080];
        for (index, pixel) in data.chunks_exact_mut(4).enumerate() {
            pixel.copy_from_slice(&[(index % 251) as u8, (index / 1920 % 255) as u8, 90, 255]);
        }
        let frame = RawFrame {
            width: 1920,
            height: 1080,
            stride: 1920 * 4,
            data,
        };
        let mut keyframes = 0;
        for index in 0..6 {
            let (encoded, keyframe) = encoder.encode(&frame, index == 0 || index == 4).unwrap();
            if encoded.is_empty() {
                continue;
            }
            assert!(encoded.len() <= MAX_ENCODED_BYTES);
            assert_eq!(keyframe, crate::video_codec::is_keyframe(&encoded));
            if keyframe {
                keyframes += 1;
                assert!(crate::video_codec::has_parameter_sets(&encoded));
                // The SPS rewrite DAVE relies on accepts what this encoder produces, and the
                // viewer's decoder reads it at the stream size.
                let normalized = crate::video_sps::normalize(&encoded).unwrap();
                let mut decoder = openh264::decoder::Decoder::new().unwrap();
                let picture = decoder.decode(&normalized).unwrap().unwrap();
                use openh264::formats::YUVSource;
                assert_eq!(picture.dimensions(), (1280, 720));
            }
        }
        assert!(keyframes >= 1, "a requested keyframe never arrived");
        // A large bitrate change is applied (hardware live, software by restarting).
        encoder.set_bitrate(1_000_000).unwrap();
        assert!(!encoder.encode(&frame, true).unwrap().0.is_empty() || encoder.hardware.is_some());
    }

    /// OpenH264 from a BGRA picture (the fallback): scaled into the stream's size, a keyframe
    /// on request, decodable by viewers.
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn software_encoder_scales_bgra_into_the_stream_size() {
        let settings =
            Settings::new(SourceId::Camera(1), (1920, 1080), quality(720, 30), false).unwrap();
        let mut software = encoder(settings, settings.bit_rate()).unwrap();
        let frame = RawFrame {
            width: 1920,
            height: 1080,
            stride: 1920 * 4,
            data: (0..1920 * 1080 * 4)
                .map(|index| (index % 251) as u8)
                .collect(),
        };
        let size = (settings.width as usize, settings.height as usize);
        let (encoded, keyframe) =
            encode_bgra(&mut software, &mut Vec::new(), &frame, size, true).unwrap();
        assert!(keyframe && !encoded.is_empty());
        let normalized = crate::video_sps::normalize(&encoded).unwrap();
        let mut decoder = openh264::decoder::Decoder::new().unwrap();
        let picture = decoder.decode(&normalized).unwrap().unwrap();
        use openh264::formats::YUVSource;
        assert_eq!(picture.dimensions(), (1280, 720));
    }

    /// Synthetic 1440p screen content: a scrolling page of glyph-like 1-px detail, a
    /// playing "video" tile and a moving window, so both intra and inter coding work hard.
    #[cfg(target_os = "windows")]
    fn draw_screen(data: &mut [u8], width: usize, height: usize, index: usize) {
        let hash = |mut value: u32| {
            value ^= value >> 16;
            value = value.wrapping_mul(0x7feb_352d);
            value ^= value >> 15;
            value = value.wrapping_mul(0x846c_a68b);
            value ^ (value >> 16)
        };
        let scroll = index * 3;
        let window = (200 + index * 9 % 900, 900 + index * 5 % 300);
        for (y, row) in data.chunks_exact_mut(width * 4).take(height).enumerate() {
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let mut bgr = [240u8, 240, 240];
                if (60..1700).contains(&x) && (60..1380).contains(&y) {
                    // Text: 8x16 cells, 7x12 glyphs, ~1/6 spaces, stable as it scrolls.
                    let doc = (y - 60 + scroll) as u32;
                    let (line, cell_y) = (doc / 16, doc % 16);
                    let (column, cell_x) = ((x - 60) as u32 / 8, (x - 60) as u32 % 8);
                    let glyph = hash(line * 4099 + column);
                    if cell_y < 12
                        && cell_x < 7
                        && glyph % 6 != 0
                        && hash(glyph ^ (cell_y * 8 + cell_x)) & 3 == 0
                    {
                        bgr = [30, 30, 30];
                    }
                } else if (1800..2440).contains(&x) && (120..480).contains(&y) {
                    // A video tile: smooth moving colour.
                    let t = index as u32 * 4;
                    bgr = [
                        ((x as u32 + t) % 256) as u8,
                        ((y as u32 * 2 + t) % 256) as u8,
                        (((x + y) as u32 + t * 2) % 256) as u8,
                    ];
                }
                if (window.0..window.0 + 600).contains(&x)
                    && (window.1..window.1 + 340).contains(&y)
                {
                    bgr = if y < window.1 + 30 {
                        [200, 120, 40]
                    } else {
                        [250, 250, 250]
                    };
                }
                *pixel = [bgr[0], bgr[1], bgr[2], 255];
            }
        }
    }

    /// Serein's (pre-change) scalar I420 downscale to 1920 wide, kept here as the baseline.
    #[cfg(target_os = "windows")]
    fn old_scale_i420(
        planes: &crate::video_rgba::Planes<'_>,
        (width, height): (usize, usize),
        out: &mut [u8],
    ) {
        let crate::video_rgba::Chroma::Planar {
            u,
            v,
            u_stride,
            v_stride,
        } = &planes.chroma
        else {
            panic!("OpenH264 pictures are I420");
        };
        let (source_width, source_height) = (planes.width, planes.height);
        let columns: Vec<usize> = (0..width)
            .map(|x| (x * source_width / width).min(source_width - 1))
            .collect();
        for (row, line) in out.chunks_exact_mut(width * 4).take(height).enumerate() {
            let sy = (row * source_height / height).min(source_height - 1);
            let sy2 = (sy + 1).min(source_height - 1);
            let (top, bottom) = (
                &planes.y[sy * planes.y_stride..],
                &planes.y[sy2 * planes.y_stride..],
            );
            let (u_row, v_row) = (&u[(sy / 2) * u_stride..], &v[(sy / 2) * v_stride..]);
            for (pixel, &sx) in line.chunks_exact_mut(4).zip(columns.iter()) {
                let sx2 = (sx + 1).min(source_width - 1);
                let luma = (u16::from(top[sx])
                    + u16::from(top[sx2])
                    + u16::from(bottom[sx])
                    + u16::from(bottom[sx2])
                    + 2)
                    / 4;
                let [r, g, b] = crate::video_rgba::rgb(luma as u8, u_row[sx / 2], v_row[sx / 2]);
                pixel.copy_from_slice(&[r, g, b, 255]);
            }
        }
    }

    /// What each part of a share costs the processor (run by hand, with something moving on
    /// the first screen):
    /// `cargo test -p voice --lib --release -- --ignored --nocapture what_a_share_costs`
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore]
    #[allow(unsafe_code)]
    fn what_a_share_costs() {
        use std::time::{Duration, Instant};
        use windows::Win32::{
            Foundation::{CloseHandle, FILETIME, HLOCAL, LocalFree},
            System::{Diagnostics::ToolHelp::*, Threading::*},
        };
        /// The processor time each of this program's threads has used so far, by its name.
        fn used() -> std::collections::BTreeMap<(String, u32), Duration> {
            let mut all = std::collections::BTreeMap::new();
            // SAFETY: a list of threads, and of this program's a handle each that is closed
            // again; the system's text is copied before it is given back.
            unsafe {
                let threads = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).unwrap();
                let mut entry = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
                let mut more = Thread32First(threads, &mut entry).is_ok();
                while more {
                    let mine = entry.th32OwnerProcessID == GetCurrentProcessId();
                    if let Some(thread) = mine.then(|| OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, entry.th32ThreadID).ok()).flatten() {
                        let mut times = [FILETIME::default(); 4];
                        let [created, ended, kernel, user] = &mut times;
                        let known = GetThreadTimes(thread, created, ended, kernel, user).is_ok();
                        let ticks = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
                        let name = GetThreadDescription(thread).map(|text| {
                            let name = text.to_string().unwrap_or_default();
                            LocalFree(Some(HLOCAL(text.0.cast())));
                            name
                        });
                        if known {
                            let name = (name.unwrap_or_default(), entry.th32ThreadID);
                            all.insert(name, Duration::from_nanos((ticks(kernel) + ticks(user)) * 100));
                        }
                        let _ = CloseHandle(thread);
                    }
                    more = Thread32Next(threads, &mut entry).is_ok();
                }
                let _ = CloseHandle(threads);
            }
            all
        }
        let screen = capture::sources()
            .unwrap()
            .into_iter()
            .find(|source| matches!(source.id, SourceId::Display(_)))
            .expect("a screen");
        let size = source_size(screen.id).unwrap();
        for (height, fps) in [(720, 30), (0, 60)] {
            let settings = Settings::new(screen.id, size, quality(height, fps), false).unwrap();
            println!("{size:?} as {}x{} at {fps} fps", settings.width, settings.height);
            let wanted = Arc::new(AtomicBool::new(false));
            let preview = crate::video_receive::Output::new(|| {});
            let (_worker, mut video) =
                Worker::start(settings, None, preview, wanted.clone(), Arc::default()).unwrap();
            std::thread::sleep(Duration::from_secs(1));
            for (what, shown, sent) in [
                ("capture", false, false),
                ("with the preview", true, false),
                ("with encoding", false, true),
            ] {
                video.ready.store(sent, Ordering::Release);
                std::thread::sleep(Duration::from_millis(500));
                let (began, before) = (Instant::now(), used());
                let mut pictures = 0;
                while began.elapsed() < Duration::from_secs(5) {
                    if shown {
                        wanted.store(true, Ordering::Release);
                    }
                    while video.frames.try_recv().is_ok() {
                        pictures += 1;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                let share = |time: Duration| time.as_secs_f64() / began.elapsed().as_secs_f64() * 100.0;
                let mut threads: Vec<_> = used()
                    .into_iter()
                    .map(|(thread, now)| {
                        let earlier = before.get(&thread).copied().unwrap_or_default();
                        (share(now - earlier), thread)
                    })
                    .collect();
                threads.sort_by(|a, b| b.0.total_cmp(&a.0));
                let all: f64 = threads.iter().map(|(share, _)| share).sum();
                println!("  {what}: {all:.1} % of one core, {pictures} pictures sent");
                for (share, (name, id)) in threads.iter().filter(|(share, _)| *share > 0.5) {
                    println!("    {share:4.1} % {name} {id}");
                }
            }
        }
    }

    /// Go Live 1440p60 benchmark (run by hand, in release):
    /// `cargo test -p voice --lib --release -- --ignored --nocapture go_live_1440p`
    /// Encodes synthetic screen content with the real share encoder, then decodes the
    /// stream with each decoder and converts it for display, reporting ms per frame.
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore]
    fn go_live_1440p_encode_decode_benchmark() {
        use crate::video_rgba::{Planes, to_rgba};
        use std::time::{Duration, Instant};
        const FRAMES: usize = 120;
        let (width, height) = (2560usize, 1440usize);
        let settings =
            Settings::new(SourceId::Display(1), (2560, 1440), quality(1440, 60), false).unwrap();
        let mut frame = RawFrame {
            width: 2560,
            height: 1440,
            stride: width * 4,
            data: vec![0; width * height * 4],
        };
        // Sender side: capture-format conversion, preview, encoding.
        let mut encoder = ScreenEncoder::new(settings, settings.bit_rate()).unwrap();
        eprintln!(
            "encoder: {} at {} kbit/s, {}x{}@{}",
            encoder.engine().name(),
            settings.bit_rate() / 1000,
            settings.width,
            settings.height,
            settings.fps
        );
        let mut stream = Vec::new();
        let (mut encode_time, mut nv12_time, mut preview_time) =
            (Duration::ZERO, Duration::ZERO, Duration::ZERO);
        let mut nv12 = vec![0; width * height * 3 / 2];
        let (preview_width, preview_height) = preview_size(width, height, PREVIEW_WIDTH);
        let mut preview = vec![0; preview_width * preview_height * 4];
        for index in 0..FRAMES {
            draw_screen(&mut frame.data, width, height, index);
            let started = Instant::now();
            convert::bgra_to_yuv420(
                &frame,
                width,
                height,
                convert::Chroma::Interleaved,
                &mut nv12,
            )
            .unwrap();
            nv12_time += started.elapsed();
            let started = Instant::now();
            convert::bgra_to_rgba(&frame, preview_width, preview_height, &mut preview).unwrap();
            preview_time += started.elapsed();
            let started = Instant::now();
            let (data, keyframe) = encoder.encode(&frame, index == 0).unwrap();
            encode_time += started.elapsed();
            if !data.is_empty() {
                stream.push((data, keyframe));
            }
        }
        let bytes: usize = stream.iter().map(|(data, _)| data.len()).sum();
        eprintln!(
            "sender: BGRA->NV12 {:.2} ms, 1280 preview {:.2} ms, encode (incl. NV12) {:.2} ms per frame; {} pictures, keyframe {} kB, average {:.1} Mbit/s at 60 fps",
            nv12_time.as_secs_f64() * 1000.0 / FRAMES as f64,
            preview_time.as_secs_f64() * 1000.0 / FRAMES as f64,
            encode_time.as_secs_f64() * 1000.0 / FRAMES as f64,
            stream.len(),
            stream[0].0.len() / 1000,
            bytes as f64 * 8.0 * 60.0 / stream.len() as f64 / 1e6
        );
        assert!(stream[0].1, "the first picture is a keyframe");

        type Deliver<'a> = dyn FnMut(&Planes<'_>) -> Result<(), &'static str> + 'a;
        type Decode<'a> = dyn FnMut(&[u8], bool, &mut Deliver<'_>) -> Result<(), &'static str> + 'a;
        /// Decode the whole stream; conversion runs inside the decoder's callback. Returns
        /// the last picture's full-size RGBA for a cross-decoder comparison.
        fn run(
            name: &str,
            stream: &[(Vec<u8>, bool)],
            old_conversion: bool,
            decode: &mut Decode<'_>,
        ) -> Vec<u8> {
            let mut columns = Vec::new();
            let mut out = Vec::new();
            let mut last = Vec::new();
            let mut totals = Vec::new();
            let mut conversions = Vec::new();
            for (index, (data, keyframe)) in stream.iter().enumerate() {
                let mut converting = Duration::ZERO;
                let started = Instant::now();
                decode(data, *keyframe, &mut |planes| {
                    let begun = Instant::now();
                    let size = if old_conversion {
                        (1920, 1080)
                    } else {
                        crate::video_receive::output_size(planes.width, planes.height)
                    };
                    out.resize(size.0 * size.1 * 4, 0);
                    if old_conversion {
                        old_scale_i420(planes, size, &mut out);
                    } else {
                        to_rgba(planes, size.0, size.1, &mut columns, &mut out)?;
                    }
                    converting += begun.elapsed();
                    if index + 1 == stream.len() {
                        last.resize(planes.width * planes.height * 4, 0);
                        to_rgba(planes, planes.width, planes.height, &mut columns, &mut last)?;
                    }
                    Ok(())
                })
                .unwrap();
                if index > 0 {
                    // The first (keyframe + setup) picture is reported apart.
                    totals.push(started.elapsed());
                    conversions.push(converting);
                } else {
                    eprintln!(
                        "  {name}: first picture {:.1} ms",
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                }
            }
            let ms = |value: &Duration| value.as_secs_f64() * 1000.0;
            let mut sorted: Vec<f64> = totals.iter().map(ms).collect();
            sorted.sort_by(f64::total_cmp);
            let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
            let p95 = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
            let convert = conversions.iter().map(ms).sum::<f64>() / conversions.len() as f64;
            eprintln!(
                "{name}: {mean:.2} ms per 1440p frame (p95 {p95:.2}) = decode {:.2} + convert {convert:.2}",
                mean - convert
            );
            last
        }
        fn openh264_decode(
            decoder: &mut openh264::decoder::Decoder,
            data: &[u8],
            deliver: &mut Deliver<'_>,
        ) -> Result<(), &'static str> {
            use openh264::formats::YUVSource;
            match decoder.decode(data).map_err(|_| "OpenH264 failed")? {
                Some(picture) => {
                    let (width, height) = picture.dimensions();
                    let (y_stride, u_stride, v_stride) = picture.strides();
                    deliver(&Planes {
                        width,
                        height,
                        y: picture.y(),
                        y_stride,
                        chroma: crate::video_rgba::Chroma::Planar {
                            u: picture.u(),
                            v: picture.v(),
                            u_stride,
                            v_stride,
                        },
                    })
                }
                None => Ok(()),
            }
        }

        let mut openh264 = openh264::decoder::Decoder::new().unwrap();
        let reference = run(
            "before: OpenH264 + scalar downscale to 1920x1080",
            &stream,
            true,
            &mut |data, _, deliver| openh264_decode(&mut openh264, data, deliver),
        );
        let mut openh264 = openh264::decoder::Decoder::new().unwrap();
        run(
            "fallback: OpenH264 + parallel 2560x1440 RGBA",
            &stream,
            false,
            &mut |data, _, deliver| openh264_decode(&mut openh264, data, deliver),
        );
        for hardware in [false, true] {
            let mut decoder = crate::video_decode_windows::Decoder::new(hardware).unwrap();
            let name = if hardware {
                "after: Media Foundation DXVA + parallel 2560x1440 RGBA"
            } else {
                "after: Media Foundation software + parallel 2560x1440 RGBA"
            };
            let last = run(name, &stream, false, &mut |data, keyframe, deliver| {
                decoder.decode(data, keyframe, deliver)
            });
            eprintln!(
                "  (DXVA set up: {}, pictures from the GPU: {}, staging read-back: {})",
                decoder.accelerated(),
                decoder.hardware_output(),
                decoder.staged()
            );
            // H.264 decoding is exact: every decoder must reproduce OpenH264's picture.
            let differing = last.iter().zip(&reference).filter(|(a, b)| a != b).count();
            eprintln!("  last picture differs from OpenH264's in {differing} bytes");
            assert_eq!(last.len(), reference.len());
            assert!(differing * 1000 < last.len(), "{differing} bytes differ");
        }
    }

    /// Enumeration only (no capture): names are bounded and IDs round-trip.
    #[cfg(target_os = "windows")]
    #[test]
    fn source_enumeration_lists_parseable_ids() {
        let listed = sources().unwrap();
        for source in &listed {
            assert!(source.name.len() <= 256);
            assert_eq!(SourceId::parse(&source.id.encode()), Some(source.id));
        }
        let displays = listed
            .iter()
            .take_while(|source| matches!(source.id, SourceId::Display(_)))
            .count();
        assert!(
            listed[displays..]
                .iter()
                .all(|source| matches!(source.id, SourceId::Window(_))),
            "monitors come first"
        );
    }
}
