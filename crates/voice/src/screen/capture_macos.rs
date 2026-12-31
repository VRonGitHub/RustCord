// RustCord addition (MIT OR Apache-2.0 like the rest of the crate). Written for RustCord; that
// a window which changed its shape lands in the picture's corner, and that sound may come
// planar or interleaved, was learnt from Serein's `screen/capture_macos.rs`.
//! Screens and windows on macOS, captured by ScreenCaptureKit (macOS 12.3 and newer).
//!
//! Where RustCord may record the screen (System Settings → Privacy & Security), it lists
//! screens and windows itself. Where it may not, macOS 14 and newer has a chooser of its own,
//! which hands an application just what was picked in it ([`Pick`]): that one needs no
//! permission, which matters because macOS ties the permission to one exact build of an
//! application that isn't signed with a certificate from Apple.
//!
//! A captured picture stays where macOS put it, usually the graphics card's memory, until the
//! encoder reads it there ([`Surface`]).
// FFI: Core Media, Core Video and Core Graphics calls are unsafe; each block states what it
// relies on.
#![allow(unsafe_code)]

use super::{
    AudioChunk, MAX_AUDIO_SAMPLES, NativeSource, Settings, Shot, SourceId,
    kit::{
        self, SCContentFilter, SCContentSharingPicker, SCContentSharingPickerConfiguration,
        SCContentSharingPickerObserver, SCDisplay, SCScreenshotManager, SCShareableContent,
        SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput, SCWindow,
    },
};
use crate::video_rgba::{self, Chroma, Planes};
use block2::{DynBlock, RcBlock};
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::{
    AnyThread, DefinedClass, available, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved,
    kAudioFormatLinearPCM,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CGPoint, CGRect, CGSize, Type,
};
use objc2_core_graphics::{
    CGColor, CGDisplayCopyDisplayMode, CGDisplayMode, CGMainDisplayID,
    CGPreflightScreenCaptureAccess, CGRectMakeWithDictionaryRepresentation,
    CGRequestScreenCaptureAccess, CGWindowListCreateDescriptionFromArray, kCGColorBlack,
    kCGColorSpaceSRGB, kCGWindowIsOnscreen, kCGWindowOwnerPID,
};
use objc2_core_media::{
    CMAudioFormatDescriptionGetStreamBasicDescription, CMSampleBuffer, CMTime, CMTimeFlags,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane,
    CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane,
    CVPixelBufferGetPixelFormatType, CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVImageBufferYCbCrMatrix_ITU_R_601_4, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
    kCVReturnSuccess,
};
use objc2_foundation::{NSActivityOptions, NSArray, NSError, NSProcessInfo, NSString, ns_string};
use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};

const TOO_OLD: &str = "Sharing the screen needs macOS 12.3 or newer";
const DENIED: &str = "RustCord may not record the screen yet: allow it in System Settings → Privacy & Security → Screen Recording, then restart RustCord";
const NO_LIST: &str = "macOS didn't list the screens and windows";
const NOT_STARTED: &str = "Screen capture could not be started";
const GONE: &str = "Choose what to share again";
const NO_CHOOSER: &str = "macOS' screen chooser could not be opened";

/// Longest waits for ScreenCaptureKit's answers. It answers within a few hundred milliseconds;
/// these only keep a share from hanging when it doesn't.
const LIST_WAIT: Duration = Duration::from_secs(10);
const START_WAIT: Duration = Duration::from_secs(10);
const STOP_WAIT: Duration = Duration::from_secs(3);
const STILL_WAIT: Duration = Duration::from_secs(2);
/// How long the chooser may stay open, like Linux's.
const PICK_WAIT: Duration = Duration::from_secs(180);
/// A list this recent is still good for the stills of the sources in it.
const RECENT: Duration = Duration::from_secs(5);
const MAX_SOURCES: usize = 64;
const MAX_NAME: usize = 128;
/// Smaller windows (in points) are helpers of an application, not something to show.
const MIN_WINDOW: f64 = 64.0;
/// Pictures ScreenCaptureKit keeps ready. The share holds on to up to four: the newest one (for
/// viewers who ask again), one on its way, one waiting and one just being delivered.
const POOL: isize = 5;

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the Go Live window lists screens and windows itself; otherwise macOS' chooser asks.
pub(crate) fn lists_sources() -> bool {
    !available!(macos = 14.0) || CGPreflightScreenCaptureAccess()
}

/// One picture as ScreenCaptureKit delivered it: NV12, limited range, BT.601, in memory of its
/// own that isn't used for another picture as long as this is kept.
pub(crate) struct Surface {
    image: CFRetained<CVImageBuffer>,
    _sample: CFRetained<CMSampleBuffer>,
}

// SAFETY: A delivered picture isn't written to any more, and Core Foundation counts references
// atomically; it is used by one thread at a time.
unsafe impl Send for Surface {}

/// A picture whose memory can be read until this is dropped.
struct Readable<'a>(&'a CVPixelBuffer);

impl<'a> Readable<'a> {
    fn new(image: &'a CVPixelBuffer) -> Option<Self> {
        // SAFETY: A valid pixel buffer; unlocked with the same flags in Drop.
        let locked = unsafe { CVPixelBufferLockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) };
        (locked == kCVReturnSuccess).then(|| Self(image))
    }

    /// A plane's bytes and the distance between its rows.
    fn plane(&self, index: usize, row_bytes: usize, rows: usize) -> Option<(&[u8], usize)> {
        let base = CVPixelBufferGetBaseAddressOfPlane(self.0, index);
        let stride = CVPixelBufferGetBytesPerRowOfPlane(self.0, index);
        if base.is_null() || stride < row_bytes || CVPixelBufferGetHeightOfPlane(self.0, index) < rows {
            return None;
        }
        // SAFETY: While locked, a plane is `rows` rows of `stride` bytes at its base address.
        Some((unsafe { std::slice::from_raw_parts(base.cast::<u8>(), stride * rows) }, stride))
    }
}

impl Drop for Readable<'_> {
    fn drop(&mut self) {
        // SAFETY: Locked in `new` with these flags.
        unsafe { CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly) };
    }
}

impl Surface {
    fn new(sample: &CMSampleBuffer) -> Option<Self> {
        // SAFETY: A valid sample buffer; its image comes back retained.
        let image = unsafe { sample.image_buffer() }?;
        let whole = CVPixelBufferGetPixelFormatType(&image)
            == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
            && CVPixelBufferGetPlaneCount(&image) == 2;
        whole.then(|| Self {
            image,
            _sample: sample.retain(),
        })
    }

    pub(crate) fn image(&self) -> &CVPixelBuffer {
        &self.image
    }

    pub(crate) fn size(&self) -> (usize, usize) {
        (
            CVPixelBufferGetWidth(&self.image),
            CVPixelBufferGetHeight(&self.image),
        )
    }

    /// Lends the picture's planes to `read`.
    pub(crate) fn read<T>(
        &self,
        read: impl FnOnce(&Planes<'_>) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        const UNREADABLE: &str = "Captured frame could not be read";
        let (width, height) = self.size();
        let memory = Readable::new(&self.image).ok_or(UNREADABLE)?;
        let (y, y_stride) = memory.plane(0, width, height).ok_or(UNREADABLE)?;
        let (uv, stride) = memory
            .plane(1, width.div_ceil(2) * 2, height.div_ceil(2))
            .ok_or(UNREADABLE)?;
        read(&Planes {
            width,
            height,
            y,
            y_stride,
            chroma: Chroma::Interleaved { uv, stride },
        })
    }

    /// The picture as RGBA, `width` x `height` (no larger than it is).
    pub(crate) fn rgba(
        &self,
        width: usize,
        height: usize,
        out: &mut [u8],
    ) -> Result<(), &'static str> {
        self.read(|planes| video_rgba::to_rgba(planes, width, height, &mut Vec::new(), out))
    }
}

/// What a stream is made from.
#[derive(Clone)]
struct Target {
    filter: Retained<SCContentFilter>,
    /// In pixels.
    size: (u32, u32),
    /// The window's number, where it is one and macOS tells which.
    window: Option<u32>,
}

/// What there was to share a moment ago.
struct Listed(Instant, Retained<SCShareableContent>);

// SAFETY: A finished list that nothing changes any more.
unsafe impl Send for Listed {}

static LISTED: Mutex<Option<Listed>> = Mutex::new(None);

/// What there is to share now, or was at most `age` ago.
fn content(age: Duration) -> Result<Retained<SCShareableContent>, &'static str> {
    if let Some(Listed(at, content)) = &*lock(&LISTED)
        && at.elapsed() < age
    {
        return Ok(content.clone());
    }
    let (send, receive) = mpsc::sync_channel(1);
    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: ScreenCaptureKit hands over one of the two, the other is null; both live
            // during the call, and the list is retained for longer.
            let (content, error) = unsafe { (Retained::retain(content), error.as_ref()) };
            let _ = send.try_send(content.ok_or_else(|| error.map_or(0, |error| error.code())));
        },
    );
    // Also windows that aren't on a screen now: a game in full screen has a space of its own,
    // which is left to get to RustCord.
    SCShareableContent::get(true, false, &handler);
    match receive.recv_timeout(LIST_WAIT) {
        Ok(Ok(content)) => {
            *lock(&LISTED) = Some(Listed(Instant::now(), content.clone()));
            Ok(content)
        }
        Ok(Err(kit::ERROR_DECLINED)) => Err(DENIED),
        Ok(Err(code)) => {
            log::warn!("go live: macOS didn't list what can be shared (error {code})");
            Err(NO_LIST)
        }
        Err(_) => Err(NO_LIST),
    }
}

/// Screens first (the main one leading), then windows: those on a screen now, then those that
/// fill one of their own. Where RustCord may not record the screen, macOS' chooser instead.
pub(super) fn sources() -> Result<Vec<NativeSource>, &'static str> {
    if !kit::available() {
        return Err(TOO_OLD);
    }
    if !lists_sources() {
        return Ok(vec![NativeSource {
            id: SourceId::Portal,
            name: "Screen or window".into(),
        }]);
    }
    if !CGPreflightScreenCaptureAccess() {
        // macOS asks the person the first time, and lists RustCord in its settings.
        CGRequestScreenCaptureAccess();
        return Err(DENIED);
    }
    autoreleasepool(|_| {
        let content = content(Duration::ZERO)?;
        let main = CGMainDisplayID();
        let mut displays: Vec<_> = content.displays().iter().collect();
        displays.sort_by_key(|display| display.id() != main);
        let screens: Vec<CGRect> = displays.iter().map(|display| display.frame()).collect();
        let mut sources: Vec<NativeSource> = displays
            .iter()
            .enumerate()
            .map(|(index, display)| NativeSource {
                id: SourceId::Display(u64::from(display.id())),
                name: match screens.len() {
                    1 => "Entire Screen".into(),
                    _ => format!("Screen {}", index + 1),
                },
            })
            .collect();
        let windows = content.windows();
        for here in [true, false] {
            for window in windows.iter().filter(|window| window.is_on_screen() == here) {
                if sources.len() >= MAX_SOURCES {
                    return Ok(sources);
                }
                if let Some(name) = shareable(&window, &screens) {
                    sources.push(NativeSource {
                        id: SourceId::Window(u64::from(window.id())),
                        name,
                    });
                }
            }
        }
        Ok(sources)
    })
}

/// The name of a window that belongs in the list: its title, or its application's name.
fn shareable(window: &SCWindow, screens: &[CGRect]) -> Option<String> {
    /// Parts of macOS itself that look like windows.
    const SYSTEM: [&str; 4] = [
        "com.apple.dock",
        "com.apple.WindowManager",
        "com.apple.controlcenter",
        "com.apple.notificationcenterui",
    ];
    let size = window.frame().size;
    if window.layer() != 0 || size.width < MIN_WINDOW || size.height < MIN_WINDOW {
        return None;
    }
    // Off the screen are also minimised windows, and ones an application only keeps ready.
    if !window.is_on_screen() && !screens.iter().any(|screen| fills(size, screen.size)) {
        return None;
    }
    let application = window.application()?;
    let text = |text: Option<Retained<NSString>>| text.map(|text| text.to_string()).unwrap_or_default();
    if SYSTEM.contains(&&*text(application.bundle())) {
        return None;
    }
    let title = text(window.title());
    let name = match title.trim() {
        "" => text(application.name()),
        title => title.to_owned(),
    };
    let name = name.trim();
    (!name.is_empty()).then(|| name.chars().take(MAX_NAME).collect())
}

/// Whether a window is in full screen: as wide as the screen and as tall, but for the strip
/// beside a MacBook's camera.
fn fills(window: CGSize, screen: CGSize) -> bool {
    const CAMERA_STRIP: f64 = 50.0;
    (window.width - screen.width).abs() < 1.0
        && window.height <= screen.height + 1.0
        && window.height >= screen.height - CAMERA_STRIP
}

/// Finds a listed screen or window again.
fn target(id: SourceId, content: &SCShareableContent) -> Result<Target, &'static str> {
    let (filter, frame, window) = match id {
        SourceId::Display(id) => {
            let display = content
                .displays()
                .iter()
                .find(|display| u64::from(display.id()) == id)
                .ok_or("Selected display is no longer available")?;
            let none = NSArray::<SCWindow>::new();
            let filter =
                SCContentFilter::init_with_display(SCContentFilter::alloc(), &display, &none);
            (filter, display.frame(), None)
        }
        SourceId::Window(id) => {
            let window = content
                .windows()
                .iter()
                .find(|window| u64::from(window.id()) == id)
                .ok_or("Selected window is no longer available")?;
            let filter = SCContentFilter::init_with_window(SCContentFilter::alloc(), &window);
            (filter, window.frame(), Some(window.id()))
        }
        SourceId::Camera(_) | SourceId::Portal | SourceId::X11Desktop => return Err(GONE),
    };
    let size = if available!(macos = 14.0) {
        filter_size(&filter)
    } else {
        let centre = CGPoint::new(
            frame.origin.x + frame.size.width / 2.0,
            frame.origin.y + frame.size.height / 2.0,
        );
        let displays = content.displays();
        let display = displays.iter().find(|display| holds(display.frame(), centre));
        pixels(frame.size, display.map_or(1.0, |display| scale(&display)))
    };
    Ok(Target {
        filter,
        size: size.ok_or("Selected source dimensions are unavailable")?,
        window,
    })
}

/// (macOS 14)
fn filter_size(filter: &SCContentFilter) -> Option<(u32, u32)> {
    pixels(
        filter.content_rect().size,
        f64::from(filter.point_pixel_scale()),
    )
}

fn pixels(points: CGSize, scale: f64) -> Option<(u32, u32)> {
    let pixels = |points: f64| {
        let pixels = (points * scale).round();
        (2.0..=32_768.0).contains(&pixels).then_some(pixels as u32)
    };
    Some((pixels(points.width)?, pixels(points.height)?))
}

fn holds(rect: CGRect, point: CGPoint) -> bool {
    (rect.origin.x..rect.origin.x + rect.size.width).contains(&point.x)
        && (rect.origin.y..rect.origin.y + rect.size.height).contains(&point.y)
}

/// How many pixels make a point on a display (2 on a Retina one).
fn scale(display: &SCDisplay) -> f64 {
    let mode = CGDisplayCopyDisplayMode(display.id());
    let mode = mode.as_deref();
    let (points, pixels) = (CGDisplayMode::width(mode), CGDisplayMode::pixel_width(mode));
    if points == 0 || pixels == 0 {
        1.0
    } else {
        pixels as f64 / points as f64
    }
}

/// A listed source's size in pixels. A chosen one's is known with the choice ([`Pick::size`]).
pub(super) fn source_size(id: SourceId) -> Result<(u32, u32), &'static str> {
    if !kit::available() {
        return Err(TOO_OLD);
    }
    autoreleasepool(|_| Ok(target(id, &*content(Duration::ZERO)?)?.size))
}

/// The process whose window this is.
pub(crate) fn window_process(id: u32) -> Option<u32> {
    let info = window_info(id)?;
    // SAFETY: The window list's process numbers are CFNumbers.
    unsafe { value::<CFNumber, _>(&info, kCGWindowOwnerPID) }
        .and_then(CFNumber::as_i64)
        .and_then(|pid| u32::try_from(pid).ok())
}

/// What the window server says about a window, a minimised one too; `None` once it is closed.
/// (`CGWindowListCopyWindowInfo` leaves minimised ones out on macOS 15.)
fn window_info(id: u32) -> Option<CFRetained<CFDictionary>> {
    let mut ids = [std::ptr::without_provenance::<c_void>(id as usize)];
    // SAFETY: The call wants an array of plain numbers; without callbacks, nothing takes them
    // for objects.
    let list = unsafe {
        let ids = CFArray::new(None, ids.as_mut_ptr(), 1, std::ptr::null())?;
        CGWindowListCreateDescriptionFromArray(Some(&ids))?
    };
    if list.count() == 0 {
        return None;
    }
    // SAFETY: Within the array, whose entries are dictionaries; retained past the array.
    unsafe { list.value_at_index(0).cast::<CFDictionary>().as_ref() }.map(|info| info.retain())
}

/// A dictionary's value for a constant's key.
///
/// # Safety
/// The value must be a `T`.
unsafe fn value<'a, T, K>(info: &'a CFDictionary, key: &K) -> Option<&'a T> {
    // SAFETY: Keys compare by value; the caller names the value's type, and the dictionary
    // keeps the value.
    unsafe { info.value(std::ptr::from_ref(key).cast()).cast::<T>().as_ref() }
}

/// The shared window, looked after while it is shared: ScreenCaptureKit says nothing when a
/// window closes, there just are no more pictures.
pub(super) struct Window {
    id: u32,
    next: Instant,
    /// On a screen now (not minimised, nor on another desktop).
    pub(super) shown: bool,
    /// Gone for good.
    pub(super) closed: bool,
}

impl Window {
    fn new(id: u32) -> Self {
        Self {
            id,
            next: Instant::now(),
            shown: true,
            closed: false,
        }
    }

    /// Asks how the window is, about once a second, or `now`.
    pub(super) fn look(&mut self, now: bool) {
        let time = Instant::now();
        if self.closed || (time < self.next && !now) {
            return;
        }
        self.next = time + Duration::from_secs(1);
        autoreleasepool(|_| match window_info(self.id) {
            None => self.closed = true,
            // SAFETY: The window list's flags are CFBooleans, left out where they would be
            // false.
            Some(info) => {
                self.shown = unsafe { value::<CFBoolean, _>(&info, kCGWindowIsOnscreen) }
                    .is_some_and(CFBoolean::as_bool);
            }
        });
    }
}

/// What a stream delivers.
#[derive(Clone, Copy)]
struct Layout {
    width: usize,
    height: usize,
    fps: u32,
    cursor: bool,
    sound: bool,
}

impl Layout {
    /// `place`: where in the picture the content goes, when it doesn't fill it.
    fn configuration(self, place: Option<CGRect>) -> Retained<SCStreamConfiguration> {
        let configuration = SCStreamConfiguration::new();
        configuration.set_width(self.width);
        configuration.set_height(self.height);
        configuration.set_pixel_format(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        // Less than a picture's time apart: on a screen whose refresh rate is no multiple of the
        // stream's (75 Hz for 60 pictures a second), waiting that long would skip every other
        // picture. `Pace` then keeps to the stream's rate.
        configuration.set_minimum_frame_interval(CMTime {
            value: 6,
            timescale: i32::try_from(self.fps.max(1) * 10).unwrap_or(600),
            flags: CMTimeFlags::Valid,
            epoch: 0,
        });
        configuration.set_scales_to_fit(true);
        configuration.set_shows_cursor(self.cursor);
        configuration.set_queue_depth(POOL);
        // SAFETY: Constants of the frameworks, which live as long as the process. The matrix is
        // the one the rest of RustCord's video uses.
        unsafe {
            configuration.set_color_matrix(kCVImageBufferYCbCrMatrix_ITU_R_601_4);
            configuration.set_color_space_name(kCGColorSpaceSRGB);
            if let Some(black) = CGColor::constant_color(Some(kCGColorBlack)) {
                configuration.set_background_color(&black);
            }
        }
        if let Some(place) = place {
            configuration.set_destination_rect(place);
        }
        if self.sound {
            configuration.set_captures_audio(true);
            configuration.set_sample_rate(48_000);
            configuration.set_channel_count(2);
            // The call itself isn't played back into the stream.
            configuration.set_excludes_current_process_audio(true);
        }
        if configuration.respondsToSelector(sel!(setIgnoreShadowsSingleWindow:)) {
            configuration.set_ignore_shadows_single_window(true);
        }
        if configuration.respondsToSelector(sel!(setCaptureResolution:)) {
            configuration.set_capture_resolution(kit::RESOLUTION_BEST);
        }
        configuration
    }
}

/// Where content of another shape than the picture goes: into its middle, as large as fits.
/// `None` when it fills the picture (but for a few pixels of rounding).
fn centred((width, height): (f64, f64), picture: (usize, usize)) -> Option<CGRect> {
    let (full_width, full_height) = (picture.0 as f64, picture.1 as f64);
    if !(width.is_finite() && height.is_finite() && width >= 1.0 && height >= 1.0) {
        return None;
    }
    let scale = (full_width / width).min(full_height / height);
    // Even pixels: colour is stored for two by two of them.
    let even = |length: f64, full: f64| ((length * scale / 2.0).round() * 2.0).clamp(2.0, full);
    let (width, height) = (even(width, full_width), even(height, full_height));
    if full_width - width <= SLACK && full_height - height <= SLACK {
        return None;
    }
    let middle = |length: f64, full: f64| ((full - length) / 4.0).floor() * 2.0;
    Some(CGRect::new(
        CGPoint::new(middle(width, full_width), middle(height, full_height)),
        CGSize::new(width, height),
    ))
}

/// Differences up to this many pixels are rounding, not a window that changed its shape.
const SLACK: f64 = 4.0;

/// Whether the content belongs somewhere else in the picture than where it goes now.
fn moved(from: Option<CGRect>, to: Option<CGRect>, picture: (usize, usize)) -> bool {
    let size = |place: Option<CGRect>| {
        place.map_or((picture.0 as f64, picture.1 as f64), |place| {
            (place.size.width, place.size.height)
        })
    };
    let (from, to) = (size(from), size(to));
    (from.0 - to.0).abs() > SLACK || (from.1 - to.1).abs() > SLACK
}

/// Keeps pictures to the stream's rate, as the Windows capture does.
struct Pace {
    next: Instant,
    interval: Duration,
}

impl Pace {
    fn new(fps: u32) -> Self {
        Self {
            next: Instant::now(),
            interval: Duration::from_secs(1) / fps.max(1),
        }
    }

    fn due(&mut self, now: Instant) -> bool {
        if now + Duration::from_millis(2) < self.next {
            return false;
        }
        self.next = (self.next + self.interval).max(now + self.interval / 2);
        true
    }
}

/// The newest picture, when it came too early for the stream's rate or while the encoder was
/// busy: when nothing moves any more, it is the one viewers have to see.
pub(super) struct Waiting<T = Shot> {
    newest: Option<T>,
    /// Its turn has come, only the encoder was busy.
    due: bool,
    pace: Pace,
}

pub(super) type Held = Arc<Mutex<Waiting>>;

impl<T> Waiting<T> {
    pub(super) fn new(fps: u32) -> Self {
        Self {
            newest: None,
            due: false,
            pace: Pace::new(fps),
        }
    }

    /// A new picture: `send` takes it, or gives it back when the encoder is busy.
    fn picture(&mut self, picture: T, now: Instant, send: impl FnOnce(T) -> Option<T>) {
        self.due = self.pace.due(now);
        self.newest = if self.due { send(picture) } else { Some(picture) };
    }

    /// How long to wait for a picture, at most: this one's turn may come before `most` is over.
    pub(super) fn wait(&self, most: Duration, now: Instant) -> Duration {
        match self.newest {
            Some(_) if self.due => Duration::ZERO,
            Some(_) => most.min(self.pace.next.saturating_duration_since(now)),
            None => most,
        }
    }

    /// The picture that waits, once it may go: when its turn has come, or in the place of an
    /// older one that was `sent`.
    pub(super) fn take(&mut self, sent: bool, now: Instant) -> Option<T> {
        if self.newest.is_some() && (sent || self.due || self.pace.due(now)) {
            self.newest.take()
        } else {
            None
        }
    }
}

/// Where a capture's pictures and sound go.
#[derive(Clone)]
pub(super) struct Outputs {
    pub frames: SyncSender<Shot>,
    pub held: Held,
    /// Interleaved 48 kHz stereo.
    pub audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    /// Set when the capture ends by itself.
    pub stop: Arc<AtomicBool>,
    /// Set before `stop` when someone ended it, in the menu bar.
    pub refused: Arc<AtomicBool>,
    pub ready: Arc<AtomicBool>,
    pub audio_epoch: Arc<AtomicU64>,
    /// Told when there is a picture and no sound for it.
    pub sound: Arc<crate::stats::SoundNotices>,
}

/// What the capture queues need to hand pictures and sound over.
struct Delivery {
    outputs: Outputs,
    layout: Layout,
    /// Where in the picture the content goes now.
    place: Mutex<Option<CGRect>>,
    /// ScreenCaptureKit's names for a sample's status and the content's rectangle.
    status: Option<&'static NSString>,
    content: Option<&'static NSString>,
}

impl Delivery {
    fn picture(&self, stream: &SCStream, sample: &CMSampleBuffer) {
        if self.outputs.stop.load(Ordering::Acquire) {
            return;
        }
        let (status, content) = self.describe(sample);
        if status.is_some_and(|status| status != kit::FRAME_COMPLETE && status != kit::FRAME_STARTED) {
            return;
        }
        let Some(surface) = Surface::new(sample) else {
            return;
        };
        if let Some(content) = content {
            self.centre(stream, content.size);
        }
        // Pictures are only sent, and one only waits, with this lock: whatever waits is newer
        // than what was sent.
        lock(&self.outputs.held).picture(Shot::Surface(surface), Instant::now(), |shot| {
            match self.outputs.frames.try_send(shot) {
                Err(TrySendError::Full(shot)) => Some(shot),
                _ => None,
            }
        });
    }

    /// The sample's status, and the content's rectangle in the picture. Only the rectangle's
    /// shape is used: it is in points, of a size that depends on the screen.
    fn describe(&self, sample: &CMSampleBuffer) -> (Option<i64>, Option<CGRect>) {
        // SAFETY: ScreenCaptureKit attaches one dictionary to each sample, with a CFNumber for
        // the status and a rectangle's dictionary for the content.
        unsafe {
            let Some(attachments) = sample.sample_attachments_array(false) else {
                return (None, None);
            };
            if attachments.count() == 0 {
                return (None, None);
            }
            let info = attachments.value_at_index(0).cast::<CFDictionary>();
            let Some(info) = info.as_ref() else {
                return (None, None);
            };
            let status = self
                .status
                .and_then(|key| value::<CFNumber, _>(info, key))
                .and_then(CFNumber::as_i64);
            let content = self
                .content
                .and_then(|key| value::<CFDictionary, _>(info, key))
                .and_then(|rect| {
                    let mut content = CGRect::default();
                    CGRectMakeWithDictionaryRepresentation(Some(rect), &mut content)
                        .then_some(content)
                });
            (status, content)
        }
    }

    /// Puts content of another shape than the picture into its middle: a window that was made
    /// wider or narrower. ScreenCaptureKit would leave it in the top left corner.
    fn centre(&self, stream: &SCStream, content: CGSize) {
        let picture = (self.layout.width, self.layout.height);
        let to = centred((content.width, content.height), picture);
        let mut place = lock(&self.place);
        if moved(*place, to, picture) {
            *place = to;
            stream.update_configuration(&self.layout.configuration(to), None);
        }
    }

    fn sound(&self, sample: &CMSampleBuffer) {
        let Outputs {
            audio: Some(audio),
            stop,
            ready,
            audio_epoch,
            ..
        } = &self.outputs
        else {
            return;
        };
        let epoch = audio_epoch.load(Ordering::Acquire);
        let wanted = || ready.load(Ordering::Acquire) && !stop.load(Ordering::Acquire);
        if !wanted() || audio.capacity() == 0 {
            return;
        }
        // SAFETY: ScreenCaptureKit's sample for the duration of the callback.
        if let Some(samples) = unsafe { stereo(sample) }
            && wanted()
        {
            // A full queue drops sound rather than holding up the capture.
            let _ = audio.try_send(AudioChunk { samples, epoch });
        }
    }
}

/// The sample's sound, interleaved.
///
/// # Safety
/// `sample` must be a valid sample buffer for the duration of the call.
unsafe fn stereo(sample: &CMSampleBuffer) -> Option<Vec<f32>> {
    // SAFETY: The caller's sample; the description belongs to its format.
    let description = unsafe {
        let format = sample.format_description()?;
        *CMAudioFormatDescriptionGetStreamBasicDescription(&format).as_ref()?
    };
    let channels = description.mChannelsPerFrame as usize;
    if description.mFormatID != kAudioFormatLinearPCM
        || description.mFormatFlags & kAudioFormatFlagIsFloat == 0
        || description.mBitsPerChannel != 32
        || description.mSampleRate != 48_000.0
        || !(1..=2).contains(&channels)
    {
        return None;
    }
    // SAFETY: The caller's sample.
    let frames = usize::try_from(unsafe { sample.num_samples() }).ok()?;
    let frames = frames.min(MAX_AUDIO_SAMPLES / 2);
    // One buffer for each channel, or one with both.
    let buffers = if description.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0 {
        channels
    } else {
        1
    };
    let length = frames * channels / buffers;
    let mut sound = [vec![0f32; length], vec![0f32; if buffers == 2 { length } else { 0 }]];
    /// An `AudioBufferList` with room for two buffers.
    #[repr(C)]
    struct Buffers {
        count: u32,
        buffers: [AudioBuffer; 2],
    }
    let mut list = Buffers {
        count: buffers as u32,
        buffers: sound.each_mut().map(|samples| AudioBuffer {
            mNumberChannels: (channels / buffers) as u32,
            mDataByteSize: size_of_val(samples.as_slice()) as u32,
            mData: samples.as_mut_ptr().cast::<c_void>(),
        }),
    };
    // SAFETY: The list has the layout Core Audio expects, and names buffers of the size the
    // format needs for that many frames.
    let copied = unsafe {
        sample.copy_pcm_data_into_audio_buffer_list(
            0,
            i32::try_from(frames).ok()?,
            NonNull::from(&mut list).cast::<AudioBufferList>(),
        )
    };
    if copied != 0 || frames == 0 {
        return None;
    }
    let clean = |sample: f32| if sample.is_finite() { sample.clamp(-1.0, 1.0) } else { 0.0 };
    let [first, second] = &sound;
    Some(match (buffers, channels) {
        (2, _) => first
            .iter()
            .zip(second)
            .flat_map(|(&left, &right)| [clean(left), clean(right)])
            .collect(),
        (_, 2) => first.iter().copied().map(clean).collect(),
        _ => first.iter().flat_map(|&both| [clean(both); 2]).collect(),
    })
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Sink` has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "RustCordScreenSink"]
    #[ivars = Delivery]
    struct Sink;

    unsafe impl NSObjectProtocol for Sink {}

    unsafe impl SCStreamOutput for Sink {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, stream: &SCStream, sample: &CMSampleBuffer, kind: isize) {
            match kind {
                kit::PICTURE => self.ivars().picture(stream, sample),
                kit::SOUND => self.ivars().sound(sample),
                _ => {}
            }
        }
    }

    unsafe impl SCStreamDelegate for Sink {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            log::info!("go live: macOS ended the capture (error {})", error.code());
            // Its screens may be others now.
            *lock(&LISTED) = None;
            let outputs = &self.ivars().outputs;
            let refused = error.code() == kit::ERROR_USER_STOPPED;
            outputs.refused.store(refused, Ordering::Release);
            outputs.stop.store(true, Ordering::Release);
        }
    }
);

impl Sink {
    fn new(delivery: Delivery) -> Retained<Self> {
        let this = Self::alloc().set_ivars(delivery);
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// Makes one of a stream's calls and waits for its answer: the error's code if it failed, 0 if
/// no answer came.
fn answered(
    wait: Duration,
    call: impl FnOnce(&DynBlock<dyn Fn(*mut NSError)>),
) -> Result<(), isize> {
    let (send, receive) = mpsc::sync_channel(1);
    let handler = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: Null when all went well, otherwise an error that lives during the call.
        let _ = send.try_send(unsafe { error.as_ref() }.map(|error| error.code()));
    });
    call(&handler);
    match receive.recv_timeout(wait) {
        Ok(None) => Ok(()),
        Ok(Some(code)) => Err(code),
        Err(_) => Err(0),
    }
}

/// Tells macOS that something is going on: RustCord isn't slowed down while its own window is
/// covered by what it shows, and the Mac doesn't go to sleep while nobody touches it.
struct Awake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl Awake {
    fn new() -> Self {
        Self(NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiated | NSActivityOptions::LatencyCritical,
            ns_string!("Sharing the screen"),
        ))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: The activity that began in `new`.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

/// A running capture. Dropping it ends it.
pub(super) struct Capture {
    stream: Retained<SCStream>,
    queues: [DispatchRetained<DispatchQueue>; 2],
    window: Option<Window>,
    _sink: Retained<Sink>,
    _awake: Awake,
    /// The chooser stays on as long as something picked in it is captured.
    _pick: Option<Pick>,
}

impl Capture {
    /// Starts capturing a listed source, or what was picked in macOS' chooser. Returns once it
    /// runs, or failed to.
    pub(super) fn start(
        settings: Settings,
        pick: Option<&Pick>,
        outputs: Outputs,
    ) -> Result<Self, &'static str> {
        if !kit::available() {
            return Err(TOO_OLD);
        }
        autoreleasepool(|_| {
            let target = match settings.source {
                SourceId::Portal => pick.ok_or(GONE)?.0.target.clone(),
                source => {
                    let target = target(source, &*content(RECENT)?)?;
                    // Not needed any more, and not small with many windows.
                    *lock(&LISTED) = None;
                    target
                }
            };
            // Sound is captured since macOS 13.
            let mut sound = outputs.audio.is_some() && available!(macos = 13.0);
            if outputs.audio.is_some() && !sound {
                log::info!("go live: sharing without sound, which macOS 12 can't capture");
            }
            let started = loop {
                let layout = Layout {
                    width: settings.width as usize,
                    height: settings.height as usize,
                    fps: settings.fps,
                    cursor: settings.cursor,
                    sound,
                };
                match Self::run(&target, layout, outputs.clone(), pick.cloned()) {
                    // The picture goes on without it.
                    Err(kit::ERROR_SOUND) if sound => {
                        log::warn!("go live: the sound can't be captured, sharing without it");
                        outputs.sound.silent();
                        sound = false;
                    }
                    started => break started,
                }
            };
            started.map_err(|code| {
                log::warn!("go live: the capture didn't start (error {code})");
                match code {
                    kit::ERROR_DECLINED => DENIED,
                    kit::ERROR_NO_SOURCE => GONE,
                    _ => NOT_STARTED,
                }
            })
        })
    }

    fn run(
        target: &Target,
        layout: Layout,
        outputs: Outputs,
        pick: Option<Pick>,
    ) -> Result<Self, isize> {
        let sink = Sink::new(Delivery {
            outputs,
            layout,
            place: Mutex::new(None),
            status: kit::constant(c"SCStreamFrameInfoStatus"),
            content: kit::constant(c"SCStreamFrameInfoContentRect"),
        });
        let queues = [
            DispatchQueue::new("rustcord-screen-pictures", None),
            DispatchQueue::new("rustcord-screen-sound", None),
        ];
        let stream = SCStream::init_with_filter(
            SCStream::alloc(),
            &target.filter,
            &layout.configuration(None),
            Some(ProtocolObject::from_ref(&*sink)),
        );
        let output = ProtocolObject::from_ref(&*sink);
        stream
            .add_output(output, kit::PICTURE, Some(&queues[0]))
            .map_err(|error| error.code())?;
        if layout.sound {
            stream
                .add_output(output, kit::SOUND, Some(&queues[1]))
                .map_err(|_| kit::ERROR_SOUND)?;
        }
        let capture = Self {
            stream,
            queues,
            window: target.window.map(Window::new),
            _sink: sink,
            _awake: Awake::new(),
            _pick: pick,
        };
        answered(START_WAIT, |handler| capture.stream.start(Some(handler)))?;
        // A window that is closed can still be captured: it just has no pictures.
        match capture.window.as_ref().map(|window| window_info(window.id)) {
            Some(None) => Err(kit::ERROR_NO_SOURCE),
            _ => Ok(capture),
        }
    }

    /// The shared window, to look after ([`Window::open`]).
    pub(super) fn take_window(&mut self) -> Option<Window> {
        self.window.take()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        autoreleasepool(|_| {
            let _ = answered(STOP_WAIT, |handler| self.stream.stop(Some(handler)));
            // What is already being handed over is finished before the capture is gone.
            for queue in &self.queues {
                queue.exec_sync(|| {});
            }
        });
    }
}

/// One still of a listed source, at most `max_width` wide, as RGBA.
pub(super) fn thumbnail(id: SourceId, max_width: usize) -> Option<(usize, usize, Vec<u8>)> {
    if !kit::available() || !CGPreflightScreenCaptureAccess() {
        return None;
    }
    autoreleasepool(|_| {
        let target = target(id, &*content(RECENT).ok()?).ok()?;
        let source = (target.size.0 as usize, target.size.1 as usize);
        let (width, height) = super::preview_size(source.0, source.1, max_width);
        // Twice the size where the source is that large: colour is stored for two by two pixels.
        let even = |length: usize, most: usize| ((length * 2).min(most) & !1).max(2);
        let layout = Layout {
            width: even(width, source.0).max(width),
            height: even(height, source.1).max(height),
            fps: 60,
            cursor: false,
            sound: false,
        };
        let surface = still(&target, layout)?;
        let (wide, tall) = surface.size();
        let (width, height) = (width.min(wide), height.min(tall));
        let mut rgba = vec![0; width * height * 4];
        surface.rgba(width, height, &mut rgba).ok()?;
        Some((width, height, rgba))
    })
}

fn still(target: &Target, layout: Layout) -> Option<Surface> {
    if available!(macos = 14.0) {
        let (send, receive) = mpsc::sync_channel(1);
        let handler = RcBlock::new(move |sample: *mut CMSampleBuffer, _: *mut NSError| {
            // SAFETY: Null when it failed, otherwise a sample that lives during the call.
            let _ = send.try_send(unsafe { sample.as_ref() }.and_then(Surface::new));
        });
        SCScreenshotManager::capture(&target.filter, &layout.configuration(None), Some(&handler));
        return receive.recv_timeout(STILL_WAIT).ok().flatten();
    }
    // A capture that ends with its first picture.
    let (frames, pictures) = mpsc::sync_channel(1);
    let outputs = Outputs {
        frames,
        held: Arc::new(Mutex::new(Waiting::new(1))),
        audio: None,
        stop: Arc::default(),
        refused: Arc::default(),
        ready: Arc::default(),
        audio_epoch: Arc::default(),
        sound: Arc::default(),
    };
    let _capture = Capture::run(target, layout, outputs, None).ok()?;
    match pictures.recv_timeout(STILL_WAIT) {
        Ok(Shot::Surface(surface)) => Some(surface),
        _ => None,
    }
}

/// What someone chose in macOS' own chooser (macOS 14): one screen or window RustCord may
/// capture, until the last clone is dropped.
#[derive(Clone)]
pub(crate) struct Pick(Arc<Picked>);

struct Picked {
    target: Target,
    _chooser: Chooser,
}

// SAFETY: The chosen filter isn't changed any more; streams are made from it on one thread at a
// time.
unsafe impl Send for Picked {}
unsafe impl Sync for Picked {}

impl std::fmt::Debug for Pick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pick").field("size", &self.size()).finish()
    }
}

/// The same choice (not merely the same screen).
impl PartialEq for Pick {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Pick {}

impl Pick {
    /// What was chosen, in pixels.
    pub(crate) fn size(&self) -> (u32, u32) {
        self.0.target.size
    }

    /// Opens the chooser and waits for the choice (blocking, so not on the main thread, which
    /// shows it). `Ok(None)` when it was closed without one, or `cancel` was set.
    pub(crate) fn open(cancel: &AtomicBool) -> Result<Option<Self>, &'static str> {
        if !kit::available() || !available!(macos = 14.0) {
            return Err(NO_CHOOSER);
        }
        let (answer, answered) = mpsc::sync_channel(1);
        let chooser = Chooser::new();
        let observer = MainThread(Observer::new(answer));
        let shown = MainThread(observer.get().clone());
        DispatchQueue::main().exec_async(move || {
            let configuration = SCContentSharingPickerConfiguration::new();
            configuration.set_allowed_modes(kit::PICK_WINDOW | kit::PICK_DISPLAY);
            configuration.set_allows_changing_selected_content(false);
            let picker = SCContentSharingPicker::shared();
            picker.set_default_configuration(&configuration);
            picker.add_observer(ProtocolObject::from_ref(&**shown.get()));
            picker.set_active(true);
            picker.present();
        });
        let opened = Instant::now();
        let answer = loop {
            match answered.recv_timeout(Duration::from_millis(100)) {
                Ok(answer) => break answer,
                Err(_) if cancel.load(Ordering::Acquire) => break Answer::Closed,
                Err(_) if opened.elapsed() > PICK_WAIT => break Answer::Closed,
                Err(_) => {}
            }
        };
        DispatchQueue::main().exec_async(move || {
            SCContentSharingPicker::shared()
                .remove_observer(ProtocolObject::from_ref(&**observer.get()));
        });
        match answer {
            Answer::Picked(target) => Ok(Some(Self(Arc::new(Picked {
                target,
                _chooser: chooser,
            })))),
            Answer::Closed => Ok(None),
            Answer::Failed(code) => {
                log::warn!("go live: macOS' chooser didn't open (error {code})");
                Err(NO_CHOOSER)
            }
        }
    }
}

/// Keeps macOS' chooser on: what was picked in it can only be captured as long. Off again, which
/// also closes it, with the last one.
struct Chooser;

static CHOOSERS: Mutex<usize> = Mutex::new(0);

impl Chooser {
    fn new() -> Self {
        *lock(&CHOOSERS) += 1;
        Self
    }
}

impl Drop for Chooser {
    fn drop(&mut self) {
        let mut left = lock(&CHOOSERS);
        *left -= 1;
        if *left == 0 {
            DispatchQueue::main().exec_async(|| {
                // Unless it was opened again meanwhile.
                if *lock(&CHOOSERS) == 0 {
                    SCContentSharingPicker::shared().set_active(false);
                }
            });
        }
    }
}

/// Something only the main thread uses, on its way there.
struct MainThread<T>(T);

// SAFETY: Made on one thread and then only used by the main queue's blocks.
unsafe impl<T> Send for MainThread<T> {}

impl<T> MainThread<T> {
    fn get(&self) -> &T {
        &self.0
    }
}

enum Answer {
    Picked(Target),
    Closed,
    Failed(isize),
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Observer` has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "RustCordScreenChooser"]
    #[ivars = SyncSender<Answer>]
    struct Observer;

    unsafe impl NSObjectProtocol for Observer {}

    unsafe impl SCContentSharingPickerObserver for Observer {
        #[unsafe(method(contentSharingPicker:didCancelForStream:))]
        fn did_cancel(&self, _picker: &SCContentSharingPicker, _stream: Option<&SCStream>) {
            let _ = self.ivars().try_send(Answer::Closed);
        }

        #[unsafe(method(contentSharingPicker:didUpdateWithFilter:forStream:))]
        fn did_pick(
            &self,
            _picker: &SCContentSharingPicker,
            filter: &SCContentFilter,
            _stream: Option<&SCStream>,
        ) {
            let _ = self.ivars().try_send(match filter_size(filter) {
                Some(size) => Answer::Picked(Target {
                    filter: objc2::Message::retain(filter),
                    size,
                    // Which window it is, macOS tells since 15.2.
                    window: filter
                        .respondsToSelector(sel!(includedWindows))
                        .then(|| filter.windows())
                        .flatten()
                        .and_then(|windows| windows.firstObject())
                        .map(|window| window.id()),
                }),
                None => Answer::Failed(0),
            });
        }

        #[unsafe(method(contentSharingPickerStartDidFailWithError:))]
        fn did_fail(&self, error: &NSError) {
            let _ = self.ivars().try_send(Answer::Failed(error.code()));
        }
    }
);

impl Observer {
    fn new(answer: SyncSender<Answer>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(answer);
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_of_another_shape_goes_into_the_middle() {
        let rect = |x, y, w, h| Some(CGRect::new(CGPoint::new(x, y), CGSize::new(w, h)));
        let picture = (1920, 1080);
        // The picture's own shape, in points and in pixels, and a pixel or two of rounding.
        for content in [(1920.0, 1080.0), (960.0, 540.0), (1366.0, 768.0), (961.0, 540.0)] {
            assert_eq!(centred(content, picture), None, "{content:?}");
        }
        // A tall window, a wide one.
        assert_eq!(centred((400.0, 800.0), picture), rect(690.0, 0.0, 540.0, 1080.0));
        assert_eq!(centred((1000.0, 250.0), picture), rect(0.0, 300.0, 1920.0, 480.0));
        for broken in [(0.0, 5.0), (f64::NAN, 5.0), (5.0, f64::INFINITY)] {
            assert_eq!(centred(broken, picture), None);
        }
    }

    #[test]
    fn only_another_shape_moves_the_content() {
        let picture = (1920, 1080);
        let (tall, wide) = (centred((400.0, 800.0), picture), centred((1000.0, 250.0), picture));
        assert!(moved(None, tall, picture) && moved(tall, wide, picture) && moved(tall, None, picture));
        // The rectangle macOS reports back, a rounded pixel off.
        assert!(!moved(tall, centred((541.0, 1080.0), picture), picture));
        assert!(!moved(None, None, picture));
    }

    #[test]
    fn a_faster_screen_keeps_to_the_streams_rate() {
        let start = Instant::now();
        for (screen, fps) in [(60.0, 60), (75.0, 60), (120.0, 60), (144.0, 60), (75.0, 30), (60.0, 15)] {
            let mut pace = Pace::new(fps);
            pace.next = start;
            let pictures = (0..(screen * 4.0) as u32)
                .filter(|n| pace.due(start + Duration::from_secs_f64(f64::from(*n) / screen)))
                .count();
            let rate = pictures as f64 / 4.0;
            assert!((rate - f64::from(fps)).abs() <= 1.0, "{rate} of {fps} at {screen} Hz");
        }
    }

    #[test]
    fn a_picture_that_came_early_waits_for_its_turn() {
        // One every 120 ms, for a stream of five a second.
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut waiting = Waiting::<u64>::new(5);
        waiting.pace.next = start;
        let (mut sent, mut seen) = (None, Vec::new());
        for ms in (0..4000).step_by(10) {
            if ms % 120 == 0 {
                waiting.picture(ms, at(ms), |picture| {
                    sent = Some(picture);
                    None
                });
            }
            let older = sent.take();
            seen.extend(waiting.take(older.is_some(), at(ms)).or(older));
        }
        assert!((19..=21).contains(&seen.len()), "{seen:?}");
        // The last one is seen too, once it is time.
        waiting.picture(1, at(3990), |_| None);
        let wait = waiting.wait(Duration::from_secs(1), at(3990));
        assert!(wait <= Duration::from_millis(200), "{wait:?}");
        assert_eq!(waiting.take(false, at(3990) + wait), Some(1));
        // And at once when only the encoder was busy.
        waiting.picture(2, at(9000), Some);
        assert_eq!(waiting.wait(Duration::from_secs(1), at(9000)), Duration::ZERO);
        assert_eq!(waiting.take(false, at(9000)), Some(2));
    }

    #[test]
    fn a_window_in_full_screen_is_as_large_as_the_screen() {
        let size = CGSize::new;
        assert!(fills(size(1512.0, 982.0), size(1512.0, 982.0)));
        // Below the camera of a MacBook.
        assert!(fills(size(1512.0, 944.0), size(1512.0, 982.0)));
        assert!(!fills(size(1512.0, 800.0), size(1512.0, 982.0)));
        assert!(!fills(size(1200.0, 982.0), size(1512.0, 982.0)));
    }
}
