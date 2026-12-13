// RustCord addition (not from Serein); MIT OR Apache-2.0 like the rest of the crate.
//! Linux webcam capture: V4L2 cameras enumerated from sysfs (their nodes filtered by
//! VIDIOC_QUERYCAP, so metadata nodes don't masquerade as cameras) and read through a
//! GStreamer `v4l2src` pipeline as BGRA pictures at the wanted size, fed into the same
//! queue as on Windows/macOS so the encoder and preview are shared. No new crates:
//! sysfs plus the kernel's own ioctls (via the `libc` already used on Linux).
// FFI: the ioctls are unsafe, each block states what it relies on.
#![allow(unsafe_code)]

use super::{MAX_RAW_BYTES, RawFrame};
use ::gstreamer as gst;
use gst::prelude::*;
use gstreamer_app as app;
use gstreamer_video::{self as video, VideoFrameExt};
use std::{
    collections::BTreeMap,
    fs::File,
    os::unix::io::AsRawFd,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};

const UNAVAILABLE: &str =
    "Cameras on Linux need GStreamer's video4linux2 plugin (gst-plugins-good)";
const OPEN_FAILED: &str = "The camera could not be opened; another app may be using it";
const NOT_FOUND: &str = "The selected camera is not connected";
const READ_FAILED: &str = "The camera stopped sending pictures";
/// The fps the shared camera path (Windows/macOS) targets (`Camera::open`'s 30).
const FPS: u32 = 30;
/// How long without a picture before a running camera is declared stopped.
const STALL: Duration = Duration::from_secs(5);

/// A connected camera. `id` is derived from the device's bus path and card name, so it
/// stays the same across restarts and replugging into the same port.
pub(crate) struct Device {
    pub id: u64,
    pub name: String,
}

pub(crate) struct Outputs {
    pub frames: SyncSender<RawFrame>,
    pub recycle: Receiver<Vec<u8>>,
    /// Set when the camera fails or is unplugged.
    pub stop: Arc<AtomicBool>,
    /// A picture the encoder has not taken yet; newer ones are skipped meanwhile.
    pub pending: Arc<AtomicBool>,
    /// The worker's cancellation.
    pub cancel: Arc<AtomicBool>,
}

// ---- V4L2 enumeration (sysfs + ioctls; layouts from linux/videodev2.h) ------------------

const CAP_VIDEO_CAPTURE: u32 = 0x0000_0001;
const CAP_VIDEO_CAPTURE_MPLANE: u32 = 0x0000_1000;
const CAP_DEVICE_CAPS: u32 = 0x8000_0000;
const BUF_VIDEO_CAPTURE: u32 = 1;
const BUF_VIDEO_CAPTURE_MPLANE: u32 = 9;
const FRMSIZE_DISCRETE: u32 = 1;
const FRMIVAL_DISCRETE: u32 = 1;
const QUERYCAP: u64 = 0x8068_5600; // _IOR('V', 0, struct v4l2_capability)
const ENUM_FMT: u64 = 0xC040_5602; // _IOWR('V', 2, struct v4l2_fmtdesc)
const ENUM_FRAMESIZES: u64 = 0xC02C_564A; // _IOWR('V', 74, struct v4l2_frmsizeenum)
const ENUM_FRAMEINTERVALS: u64 = 0xC034_564B; // _IOWR('V', 75, struct v4l2_frmivalenum)

#[repr(C)]
#[allow(dead_code)] // Kernel fields this client never reads stay for the exact layout.
struct Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}
#[repr(C)]
#[allow(dead_code)]
struct FmtDesc {
    index: u32,
    kind: u32,
    flags: u32,
    description: [u8; 32],
    pixel_format: u32,
    mbus_code: u32,
    reserved: [u32; 3],
}
#[repr(C)]
#[allow(dead_code)]
struct FrmsizeEnum {
    index: u32,
    pixel_format: u32,
    kind: u32,
    // Discrete: width, height. Stepwise: min/max width/height, then the steps.
    sizes: [u32; 6],
    reserved: [u32; 2],
}
#[repr(C)]
#[allow(dead_code)]
struct FrmivalEnum {
    index: u32,
    pixel_format: u32,
    width: u32,
    height: u32,
    kind: u32,
    // Discrete: interval numerator, denominator. Stepwise/continuous: the minimum
    // interval first (its reciprocal is the fastest rate), then the rest.
    intervals: [u32; 6],
    reserved: [u32; 2],
}
const _: () = assert!(std::mem::size_of::<Capability>() == 104);
const _: () = assert!(std::mem::size_of::<FmtDesc>() == 64);
const _: () = assert!(std::mem::size_of::<FrmsizeEnum>() == 44);
const _: () = assert!(std::mem::size_of::<FrmivalEnum>() == 52);

/// A V4L2 node worth offering as a camera.
struct Node {
    number: u32,
    name: String,
    /// What `camera_id` hashes: the bus path and card where the kernel reports them.
    stable: String,
}

/// Run one ioctl. # Safety: `value` must be a `#[repr(C)]` struct laid out exactly as
/// the kernel expects for `request`, and stay alive for the call.
unsafe fn ioctl<T>(file: &File, request: u64, value: &mut T) -> bool {
    // SAFETY: The caller upholds the layout the request expects.
    unsafe { libc::ioctl(file.as_raw_fd(), request as libc::c_ulong, value as *mut T) == 0 }
}

/// A NUL-terminated kernel string, trimmed.
fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

/// Open a node for ioctls: read/write where allowed (some drivers insist), else read-only.
fn open_node(number: u32) -> Option<File> {
    let path = format!("/dev/video{number}");
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .or_else(|_| File::open(&path))
        .ok()
}

/// The node's capture-reported card and bus strings, and its effective capabilities
/// (`device_caps` when the node reports per-node ones). `None` if it can't be queried.
fn query_cap(number: u32) -> Option<(String, String, u32)> {
    let file = open_node(number)?;
    let mut cap = Capability {
        driver: [0; 16],
        card: [0; 32],
        bus_info: [0; 32],
        version: 0,
        capabilities: 0,
        device_caps: 0,
        reserved: [0; 3],
    };
    // SAFETY: `cap` matches QUERYCAP's layout (asserted above) and outlives the call.
    if !unsafe { ioctl(&file, QUERYCAP, &mut cap) } {
        return None;
    }
    let caps = if cap.capabilities & CAP_DEVICE_CAPS != 0 {
        cap.device_caps
    } else {
        cap.capabilities
    };
    Some((text(&cap.card), text(&cap.bus_info), caps))
}

/// `/sys/class/video4linux/video*` nodes that capture video, lowest node first. A node
/// that cannot be queried at all (permission, say) is still counted from sysfs: opening
/// it then fails with a clear error instead of hiding a camera silently.
fn nodes() -> Vec<Node> {
    let Ok(entries) = std::fs::read_dir("/sys/class/video4linux") else {
        return Vec::new();
    };
    let mut found: Vec<Node> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(number) = name
            .to_str()
            .and_then(|name| name.strip_prefix("video"))
            .and_then(|digits| digits.parse::<u32>().ok())
        else {
            continue;
        };
        let sysfs = entry.path();
        let label = std::fs::read_to_string(sysfs.join("name"))
            .map(|name| name.trim().to_string())
            .unwrap_or_default();
        let index = std::fs::read_to_string(sysfs.join("index"))
            .ok()
            .and_then(|index| index.trim().parse::<u32>().ok())
            .unwrap_or(number);
        let (card, bus, capture) = match query_cap(number) {
            Some((card, bus, caps)) => (
                card,
                bus,
                caps & (CAP_VIDEO_CAPTURE | CAP_VIDEO_CAPTURE_MPLANE) != 0,
            ),
            // Not queried (no access): trust sysfs, which also lists metadata nodes;
            // the permission error when opening is clearer than hiding the camera.
            None => (String::new(), String::new(), true),
        };
        if !capture {
            continue;
        }
        let stable = if !bus.is_empty() || !card.is_empty() {
            format!("{bus}:{card}:{index}")
        } else {
            format!("/dev/video{number}:{label}:{index}")
        };
        found.push(Node {
            number,
            name: if label.is_empty() { card } else { label },
            stable,
        });
        if found.len() >= 64 {
            break;
        }
    }
    found.sort_by_key(|node| node.number);
    found
}

fn find(id: u64) -> Result<Node, &'static str> {
    nodes()
        .into_iter()
        .find(|node| super::camera_id(&node.stable) == id)
        .ok_or(NOT_FOUND)
}

/// Connected cameras (blocking, a few milliseconds of sysfs and ioctls).
pub(crate) fn devices() -> Result<Vec<Device>, &'static str> {
    let mut seen = std::collections::HashSet::new();
    Ok(nodes()
        .into_iter()
        .filter(|node| seen.insert(super::camera_id(&node.stable)))
        .map(|node| Device {
            id: super::camera_id(&node.stable),
            name: if node.name.is_empty() {
                "Camera".into()
            } else {
                node.name
            },
        })
        .collect())
}

/// The best size `id` offers for `want`: the largest that fits it (at 24 pictures a
/// second or more where it has one), else its smallest; `want` itself when the device
/// won't say (the pipeline then scales into `want` or fails to open, as it should).
pub(crate) fn size(id: u64, want: (u32, u32)) -> Result<(u32, u32), &'static str> {
    let node = find(id)?;
    Ok(enum_sizes(&node, want).unwrap_or(want))
}

/// Enumerate a node's (width, height, reaches ~24 fps) formats and pick via [`pick`].
fn enum_sizes(node: &Node, want: (u32, u32)) -> Option<(u32, u32)> {
    let file = open_node(node.number)?;
    // (width, height) -> any format delivers it fast.
    let mut sizes: BTreeMap<(u32, u32), bool> = BTreeMap::new();
    for kind in [BUF_VIDEO_CAPTURE, BUF_VIDEO_CAPTURE_MPLANE] {
        // Pixel formats of this buffer kind.
        let mut formats = Vec::new();
        for index in 0..64 {
            let mut desc = FmtDesc {
                index,
                kind,
                flags: 0,
                description: [0; 32],
                pixel_format: 0,
                mbus_code: 0,
                reserved: [0; 3],
            };
            // SAFETY: `desc` matches ENUM_FMT's layout (asserted above).
            if !unsafe { ioctl(&file, ENUM_FMT, &mut desc) } {
                break;
            }
            formats.push(desc.pixel_format);
        }
        if formats.is_empty() {
            continue;
        }
        for pixel_format in formats {
            for index in 0..128 {
                let mut sizes_enum = FrmsizeEnum {
                    index,
                    pixel_format,
                    kind: 0,
                    sizes: [0; 6],
                    reserved: [0; 2],
                };
                // SAFETY: `sizes_enum` matches ENUM_FRAMESIZES's layout (asserted above).
                if !unsafe { ioctl(&file, ENUM_FRAMESIZES, &mut sizes_enum) } {
                    break;
                }
                let offered: Vec<(u32, u32)> = if sizes_enum.kind == FRMSIZE_DISCRETE {
                    vec![(sizes_enum.sizes[0], sizes_enum.sizes[1])]
                } else if sizes_enum.kind != 0 {
                    // Continuous/stepwise range: the wanted size clamped into it, stepped.
                    let step = |value: u32, min: u32, max: u32, by: u32| {
                        let by = by.max(1);
                        (min + (value.clamp(min, max) - min) / by * by).min(max)
                    };
                    let [min_w, min_h, max_w, max_h, step_w, step_h] = sizes_enum.sizes;
                    if max_w < min_w || max_h < min_h {
                        continue;
                    }
                    vec![(
                        step(want.0, min_w, max_w, step_w),
                        step(want.1, min_h, max_h, step_h),
                    )]
                } else {
                    continue;
                };
                for size in offered {
                    if size.0 < 2 || size.1 < 2 || size.0 > 3840 || size.1 > 2160 {
                        continue;
                    }
                    if u64::from(size.0) * u64::from(size.1) * 4 > MAX_RAW_BYTES as u64 {
                        continue;
                    }
                    let slot = sizes.entry(size).or_insert(false);
                    if !*slot && fast(&file, pixel_format, size) {
                        *slot = true;
                    }
                }
            }
        }
        if !sizes.is_empty() {
            break;
        }
    }
    pick(&sizes, want)
}

/// Whether any frame interval for `size` in `pixel_format` reaches about 24 pictures
/// a second (Windows' threshold for preferring a format).
fn fast(file: &File, pixel_format: u32, (width, height): (u32, u32)) -> bool {
    for index in 0..128 {
        let mut interval = FrmivalEnum {
            index,
            pixel_format,
            width,
            height,
            kind: 0,
            intervals: [0; 6],
            reserved: [0; 2],
        };
        // SAFETY: `interval` matches ENUM_FRAMEINTERVALS's layout (asserted above).
        if !unsafe { ioctl(&file, ENUM_FRAMEINTERVALS, &mut interval) } {
            break;
        }
        let (numerator, denominator) = (interval.intervals[0], interval.intervals[1]);
        // Discrete intervals are listed one by one; ranges lead with their minimum
        // interval, whose reciprocal is the fastest rate either way.
        if numerator > 0 && f64::from(denominator) / f64::from(numerator) >= 23.5 {
            return true;
        }
        if interval.kind != FRMIVAL_DISCRETE {
            break;
        }
    }
    false
}

/// Windows' ranking: fitting sizes by pixel count, larger ones below every fitting one
/// (smallest first); a slow format loses to any normal one of its group.
fn pick(sizes: &BTreeMap<(u32, u32), bool>, want: (u32, u32)) -> Option<(u32, u32)> {
    let mut best: Option<((u32, u32), i64)> = None;
    for (&size, &fast) in sizes {
        let pixels = i64::from(size.0) * i64::from(size.1);
        let fits = size.0 <= want.0 && size.1 <= want.1;
        let mut score = if fits { pixels } else { -pixels };
        if !fast {
            score -= 1 << 40;
        }
        if !fits {
            score -= 1 << 36;
        }
        if best.as_ref().is_none_or(|(_, top)| score > *top) {
            best = Some((size, score));
        }
    }
    best.map(|(size, _)| size)
}

// ---- Capture ---------------------------------------------------------------------------

/// A running camera. Dropping it stops reading and releases the device.
pub(crate) struct Camera {
    halt: Arc<AtomicBool>,
}
impl Drop for Camera {
    fn drop(&mut self) {
        self.halt.store(true, Ordering::Release);
    }
}

/// Copy one BGRA sample of exactly `want` into `data` as top-down rows, opaque.
fn copy(sample: &gst::Sample, want: (u32, u32), data: &mut Vec<u8>) -> bool {
    let Some(caps) = sample.caps() else { return false };
    let Ok(info) = video::VideoInfo::from_caps(caps) else { return false };
    if info.format() != video::VideoFormat::Bgra || (info.width(), info.height()) != want {
        return false;
    }
    let Some(buffer) = sample.buffer() else { return false };
    if buffer.size() > MAX_RAW_BYTES {
        return false;
    }
    let Ok(frame) = video::VideoFrameRef::from_buffer_ref_readable(buffer, &info) else {
        return false;
    };
    let stride = usize::try_from(frame.plane_stride()[0]).unwrap_or(0);
    let row = want.0 as usize * 4;
    let (Ok(source), height) = (frame.plane_data(0), want.1 as usize) else {
        return false;
    };
    if stride < row || source.len() < stride * height {
        return false;
    }
    data.resize(row * height, 0);
    for (target, source_row) in data.chunks_exact_mut(row).zip(source.chunks(stride)) {
        target.copy_from_slice(&source_row[..row]);
        // BGRA's fourth byte may be padding; the preview treats it as alpha.
        for pixel in target.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
    }
    true
}

impl Camera {
    /// Open the camera and start reading. Returns once its first picture arrives (or
    /// failed to, within a few seconds).
    pub(crate) fn start(
        id: u64,
        want: (u32, u32),
        outputs: Outputs,
    ) -> Result<Self, &'static str> {
        let node = find(id)?;
        let halt = Arc::new(AtomicBool::new(false));
        let stopping = halt.clone();
        let (opened_send, opened) = std::sync::mpsc::sync_channel::<Result<(), &'static str>>(1);
        std::thread::Builder::new()
            .name("rustcord-camera".into())
            .spawn(move || {
                run(node, want, outputs, &stopping, opened_send);
            })
            .map_err(|_| UNAVAILABLE)?;
        opened
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| OPEN_FAILED)??;
        Ok(Self { halt })
    }
}

/// The capture thread: `v4l2src ! <scale/convert> ! videorate ! BGRA ! appsink`, handing
/// pictures to the shared encoder queue until stopped, cancelled or stalled.
fn run(
    node: Node,
    want: (u32, u32),
    outputs: Outputs,
    stopping: &AtomicBool,
    opened: SyncSender<Result<(), &'static str>>,
) {
    let Outputs { frames, recycle, stop, pending, cancel } = outputs;
    let mut signalled = false;
    let fail = |signalled: &mut bool, stop: &AtomicBool, reason: &'static str| {
        if !*signalled {
            *signalled = true;
            let _ = opened.try_send(Err(reason));
        }
        stop.store(true, Ordering::Release);
    };
    if gst::init().is_err()
        || !["v4l2src", "videorate", "appsink"]
            .iter()
            .all(|&name| gst::ElementFactory::find(name).is_some())
    {
        fail(&mut signalled, &stop, UNAVAILABLE);
        return;
    }
    // One-pass scale+convert where GStreamer has it (1.22+), as in the screen pipeline.
    let convert = if gst::ElementFactory::find("videoconvertscale").is_some() {
        "videoconvertscale add-borders=true"
    } else if gst::ElementFactory::find("videoscale").is_some()
        && gst::ElementFactory::find("videoconvert").is_some()
    {
        "videoscale add-borders=true ! videoconvert"
    } else {
        fail(&mut signalled, &stop, UNAVAILABLE);
        return;
    };
    let description = format!(
        "v4l2src device=/dev/video{} ! {convert} ! videorate ! \
         video/x-raw,format=BGRA,width={},height={},framerate={FPS}/1 ! \
         appsink name=sink sync=false async=false max-buffers=1 drop=true enable-last-sample=false wait-on-eos=false",
        node.number, want.0, want.1
    );
    let Some(pipeline) = gst::parse::launch(&description)
        .ok()
        .and_then(|element| element.downcast::<gst::Pipeline>().ok())
    else {
        fail(&mut signalled, &stop, UNAVAILABLE);
        return;
    };
    pipeline.use_clock(Some(&gst::SystemClock::obtain()));
    let sink = pipeline
        .by_name("sink")
        .and_then(|element| element.downcast::<app::AppSink>().ok());
    let Some(sink) = sink else {
        fail(&mut signalled, &stop, UNAVAILABLE);
        return;
    };
    if pipeline.set_state(gst::State::Playing).is_err() {
        fail(&mut signalled, &stop, OPEN_FAILED);
        return;
    }
    let bus = pipeline.bus();
    let mut last = Instant::now();
    while !stopping.load(Ordering::Acquire) && !cancel.load(Ordering::Acquire) {
        let failed = bus.as_ref().is_some_and(|bus| {
            bus.timed_pop_filtered(
                gst::ClockTime::ZERO,
                &[gst::MessageType::Error, gst::MessageType::Eos],
            )
            .is_some()
        });
        let sample = sink.try_pull_sample(gst::ClockTime::from_mseconds(100));
        let Some(sample) = sample else {
            if failed || last.elapsed() >= STALL {
                log::warn!("voice camera: {READ_FAILED}");
                let reason = if signalled { READ_FAILED } else { OPEN_FAILED };
                fail(&mut signalled, &stop, reason);
                break;
            }
            continue;
        };
        last = Instant::now();
        if pending.swap(true, Ordering::AcqRel) {
            continue;
        }
        let mut data = recycle.try_recv().unwrap_or_default();
        if !copy(&sample, want, &mut data) {
            pending.store(false, Ordering::Release);
            continue;
        }
        if !signalled {
            signalled = true;
            let _ = opened.try_send(Ok(()));
        }
        let frame = RawFrame {
            width: want.0,
            height: want.1,
            stride: want.0 as usize * 4,
            data,
        };
        match frames.try_send(frame) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => pending.store(false, Ordering::Release),
            Err(TrySendError::Disconnected(_)) => break,
        }
    }
    if !signalled {
        let _ = opened.try_send(Err(OPEN_FAILED));
    }
    // Joins the streaming threads and frees the device before returning.
    let _ = pipeline.set_state(gst::State::Null);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picking_prefers_fitting_fast_sizes() {
        let sizes: BTreeMap<(u32, u32), bool> = [
            ((1920, 1080), true),
            ((1280, 720), true),
            ((1280, 720), true),
            ((640, 480), true),
            ((640, 360), false),
        ]
        .into_iter()
        .collect();
        assert_eq!(pick(&sizes, (1280, 720)), Some((1280, 720)));
        assert_eq!(pick(&sizes, (800, 600)), Some((640, 480)));
        assert_eq!(pick(&sizes, (320, 240)), Some((640, 480)));
        assert_eq!(pick(&BTreeMap::new(), (1280, 720)), None);
    }

    /// Listing runs off-camera (CI has none); on a desktop with a webcam this lists it
    /// and says what `size` chose. `cargo test -p voice --lib -- --ignored --nocapture camera_linux`
    #[test]
    #[ignore]
    fn lists_cameras() {
        assert!(devices().is_ok());
        assert_eq!(size(1, (1280, 720)).err(), Some(NOT_FOUND));
        for device in devices().unwrap() {
            eprintln!(
                "camera: {} [{:?}] size {:?}",
                device.name,
                device.id,
                size(device.id, (1280, 720))
            );
        }
    }

    /// Capture one real picture (run by hand on a desktop with a webcam):
    /// `cargo test -p voice --lib --release -- --ignored --nocapture camera_linux_frame`
    #[test]
    #[ignore]
    fn camera_linux_frame() {
        let device = devices().unwrap().into_iter().next().expect("a camera");
        let want = size(device.id, (1280, 720)).unwrap();
        let (frames_send, frames) = std::sync::mpsc::sync_channel(1);
        let (_recycle_send, recycle) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let _camera = Camera::start(
            device.id,
            want,
            Outputs {
                frames: frames_send,
                recycle,
                stop: stop.clone(),
                pending: Arc::new(AtomicBool::new(false)),
                cancel: Arc::new(AtomicBool::new(false)),
            },
        )
        .unwrap();
        let frame = frames.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!((frame.width, frame.height), want);
        assert_eq!(frame.data.len(), want.0 as usize * want.1 as usize * 4);
        assert!(!stop.load(Ordering::Acquire));
    }
}
