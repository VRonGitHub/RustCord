// RustCord: Go Live capture on Linux, through the desktop's ScreenCast portal and PipeWire.
//
// The portal is the only way to capture a Wayland desktop and works on X11 desktops too.
// The person picks the screen or window in the desktop's own dialog, so the share picker
// offers a single entry and the dialog opens when the share starts (`source_size`). The
// portal session waits there until `Capture::start` takes it, and its pictures arrive as
// shared-memory BGRx/RGBx buffers, copied once into the encoder's recycled buffers.
//! Linux screen capture: one ScreenCast portal session and one PipeWire stream per share.
#[path = "audio_linux.rs"]
mod audio;
pub(crate) use audio::{playing as audio_apps, set_shared_apps as set_audio_apps};

use super::{AudioChunk, MAX_RAW_BYTES, MAX_SHARE_HEIGHT, MAX_SHARE_WIDTH, NativeSource, RawFrame, Settings, SourceId};
use pipewire as pw;
use pw::spa;
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    mpsc::{self, Receiver, SyncSender},
};
use std::time::{Duration, Instant};

/// The picker's only entry: the desktop's dialog chooses the screen or window.
const PORTAL_SOURCE: SourceId = SourceId::Display(1);
/// How long the person may take in the desktop's dialog.
const CHOICE_TIMEOUT: Duration = Duration::from_secs(180);
/// How long PipeWire may take to agree on a picture format once a source is chosen.
const FORMAT_TIMEOUT: Duration = Duration::from_secs(10);
const NO_PORTAL: &str =
    "Screen sharing needs the desktop's ScreenCast portal (xdg-desktop-portal with a KDE, GNOME or wlroots backend)";

/// A session opened by `source_size`, waiting for its share's capture to start.
static PENDING: Mutex<Option<Session>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn sources() -> Result<Vec<NativeSource>, &'static str> {
    Ok(vec![NativeSource {
        id: PORTAL_SOURCE,
        name: "Screen or window…".into(),
    }])
}

/// Opens the desktop's dialog and waits for the chosen source's picture size. The session
/// is kept for the share that asked (blocking: call it off the UI thread).
pub(crate) fn source_size(id: SourceId) -> Result<(u32, u32), &'static str> {
    if id != PORTAL_SOURCE {
        return Err("Unknown screen source");
    }
    // A selection whose share never started is abandoned.
    drop(lock(&PENDING).take());
    let session = Session::open()?;
    let size = session.size;
    *lock(&PENDING) = Some(session);
    Ok(size)
}

pub(crate) struct Outputs {
    pub frames: SyncSender<RawFrame>,
    pub recycle: Receiver<Vec<u8>>,
    /// System audio (everything but RustCord), when the share asked for it.
    pub audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    /// Secure stream media (gates system audio).
    pub ready: Arc<AtomicBool>,
    pub audio_epoch: Arc<AtomicU64>,
    /// Set by capture when the source closes or fails.
    pub stop: Arc<AtomicBool>,
    /// A frame the encoder has not taken yet; capture skips frames meanwhile.
    pub pending: Arc<AtomicBool>,
    /// RustCord: the share's frame rate, which a retune changes while it runs.
    pub fps: Arc<AtomicU32>,
}

/// The running capture of one share. Dropping it ends the PipeWire stream and the portal
/// session (the desktop's "sharing" indicator goes away).
pub(crate) struct Capture {
    _audio: Option<audio::Audio>,
    _session: Session,
}

impl Capture {
    pub(crate) fn start(settings: Settings, outputs: Outputs) -> Result<Self, &'static str> {
        if settings.source != PORTAL_SOURCE || settings.fps == 0 {
            return Err("Invalid screen capture settings");
        }
        let session = lock(&PENDING)
            .take()
            .ok_or("The screen selection was lost; start sharing again")?;
        let Outputs {
            frames,
            recycle,
            audio,
            ready,
            audio_epoch,
            stop,
            pending,
            fps,
        } = outputs;
        let ended = session.shared.ended.load(Ordering::Acquire);
        *lock(&session.shared.sink) = Some(Sink {
            frames,
            recycle,
            stop: stop.clone(),
            pending,
            fps,
            next_frame: Instant::now(),
        });
        if ended {
            stop.store(true, Ordering::Release);
        }
        // A share without its audio still shows the picture, as on Windows.
        let audio = audio.and_then(|send| audio::Audio::start(send, ready, audio_epoch).ok());
        Ok(Self {
            _audio: audio,
            _session: session,
        })
    }
}

/// Where the PipeWire thread delivers pictures once the share has started.
struct Sink {
    frames: SyncSender<RawFrame>,
    recycle: Receiver<Vec<u8>>,
    stop: Arc<AtomicBool>,
    pending: Arc<AtomicBool>,
    fps: Arc<AtomicU32>,
    next_frame: Instant,
}

/// State shared between the PipeWire thread and the share.
#[derive(Default)]
struct Shared {
    /// The negotiated picture size, once PipeWire agreed on a format.
    size: Mutex<Option<(u32, u32)>>,
    size_changed: Condvar,
    sink: Mutex<Option<Sink>>,
    /// The stream ended: the person stopped sharing from the desktop, or the source closed.
    ended: AtomicBool,
}

impl Shared {
    fn end(&self) {
        self.ended.store(true, Ordering::Release);
        if let Some(sink) = lock(&self.sink).as_ref() {
            sink.stop.store(true, Ordering::Release);
        }
        // Wake a size wait so it fails at once instead of timing out.
        self.size_changed.notify_all();
    }
}

struct Session {
    shared: Arc<Shared>,
    size: (u32, u32),
    // Field order is drop order: the stream ends before the portal session closes.
    _pipewire: PipeWire,
    _portal: Portal,
}

impl Session {
    fn open() -> Result<Self, &'static str> {
        let (portal, started) = Portal::open()?;
        let shared = Arc::new(Shared::default());
        let pipewire = PipeWire::start(started.fd, started.node, shared.clone())?;
        let size = {
            let deadline = Instant::now() + FORMAT_TIMEOUT;
            let mut size = lock(&shared.size);
            while size.is_none() && !shared.ended.load(Ordering::Acquire) {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                size = shared
                    .size_changed
                    .wait_timeout(size, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            *size
        }
        .ok_or("The chosen screen or window sent no picture")?;
        Ok(Self {
            shared,
            size,
            _pipewire: pipewire,
            _portal: portal,
        })
    }
}

/// What the portal hands over once the person has chosen a source.
struct Started {
    fd: std::os::fd::OwnedFd,
    node: u32,
}

/// The portal session, kept on its own thread until dropped.
struct Portal {
    close: mpsc::Sender<()>,
}

impl Portal {
    fn open() -> Result<(Self, Started), &'static str> {
        let (result_send, result) = mpsc::channel();
        let (close, closed) = mpsc::channel();
        std::thread::Builder::new()
            .name("rustcord-screencast".into())
            .spawn(move || {
                if let Err(error) = run_portal(&result_send, &closed) {
                    let _ = result_send.send(Err(error));
                }
            })
            .map_err(|_| "Could not start screen capture")?;
        let started = result
            .recv_timeout(CHOICE_TIMEOUT)
            .map_err(|_| "No screen or window was chosen")??;
        Ok((Self { close }, started))
    }
}

impl Drop for Portal {
    fn drop(&mut self) {
        // The thread closes the session; not joined, a D-Bus call must not hold up the share.
        let _ = self.close.send(());
    }
}

/// Runs one ScreenCast session: select, start (the desktop's dialog), open the PipeWire
/// remote, then hold the session until `closed` fires or its sender is dropped.
fn run_portal(
    result: &mpsc::Sender<Result<Started, &'static str>>,
    closed: &mpsc::Receiver<()>,
) -> Result<(), &'static str> {
    use ashpd::desktop::{
        PersistMode,
        screencast::{CursorMode, Screencast, SourceType},
    };
    use pollster::block_on;
    let proxy = block_on(Screencast::new()).map_err(|_| NO_PORTAL)?;
    let session = block_on(proxy.create_session()).map_err(|_| NO_PORTAL)?;
    let started = (|| {
        // The cursor drawn into the pictures, as Discord shares it, where the desktop can.
        let cursor = match block_on(proxy.available_cursor_modes()) {
            Ok(modes) if modes.contains(CursorMode::Embedded) => CursorMode::Embedded,
            _ => CursorMode::Hidden,
        };
        block_on(proxy.select_sources(
            &session,
            cursor,
            SourceType::Monitor | SourceType::Window,
            false,
            None,
            PersistMode::DoNot,
        ))
        .map_err(|_| NO_PORTAL)?;
        let streams = block_on(proxy.start(&session, None))
            .map_err(|_| NO_PORTAL)?
            .response()
            .map_err(|_| "Screen sharing was cancelled")?;
        let node = streams
            .streams()
            .first()
            .ok_or("No screen or window was chosen")?
            .pipe_wire_node_id();
        let fd = block_on(proxy.open_pipe_wire_remote(&session))
            .map_err(|_| "Could not connect to the screen capture")?;
        Ok(Started { fd, node })
    })();
    let ok = started.is_ok();
    if result.send(started).is_ok() && ok {
        let _ = closed.recv();
    }
    let _ = block_on(session.close());
    Ok(())
}

/// The PipeWire stream, on its own thread with its own main loop.
struct PipeWire {
    quit: pw::channel::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl PipeWire {
    fn start(fd: std::os::fd::OwnedFd, node: u32, shared: Arc<Shared>) -> Result<Self, &'static str> {
        let (quit, quit_receive) = pw::channel::channel();
        let (ready_send, ready) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("rustcord-pipewire".into())
            .spawn(move || {
                let result = run_pipewire(fd, node, shared.clone(), quit_receive, &ready_send);
                if result.is_err() {
                    let _ = ready_send.send(Err("Could not connect to the screen capture"));
                }
                // However the loop ended, the share's capture is over.
                shared.end();
            })
            .map_err(|_| "Could not start screen capture")?;
        let pipewire = Self {
            quit,
            thread: Some(thread),
        };
        ready
            .recv()
            .map_err(|_| "Could not connect to the screen capture")??;
        Ok(pipewire)
    }
}

impl Drop for PipeWire {
    fn drop(&mut self) {
        let _ = self.quit.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The negotiated picture format, owned by the stream's callbacks.
#[derive(Default)]
struct Format {
    width: u32,
    height: u32,
    /// Red first (RGBx/RGBA): swapped into the BGRA order the encoder converts from.
    red_first: bool,
}

fn run_pipewire(
    fd: std::os::fd::OwnedFd,
    node: u32,
    shared: Arc<Shared>,
    quit: pw::channel::Receiver<()>,
    ready: &mpsc::Sender<Result<(), &'static str>>,
) -> Result<(), pw::Error> {
    use spa::param::{
        ParamType,
        format::{FormatProperties, MediaSubtype, MediaType},
        format_utils,
        video::{VideoFormat, VideoInfoRaw},
    };
    pw::init();
    let main_loop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main_loop, None)?;
    let core = context.connect_fd_rc(fd, None)?;
    let _quit = quit.attach(main_loop.loop_(), {
        let main_loop = main_loop.downgrade();
        move |()| {
            if let Some(main_loop) = main_loop.upgrade() {
                main_loop.quit();
            }
        }
    });
    let stream = pw::stream::StreamBox::new(
        &core,
        "rustcord-go-live",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )?;
    let on_state = shared.clone();
    let on_format = shared.clone();
    let on_frame = shared;
    let _listener = stream
        .add_local_listener_with_user_data(Format::default())
        .state_changed(move |_, _, _, state| {
            if matches!(state, pw::stream::StreamState::Error(_) | pw::stream::StreamState::Unconnected) {
                on_state.end();
            }
        })
        .param_changed(move |_, format, id, param| {
            let Some(param) = param else { return };
            if id != ParamType::Format.as_raw() {
                return;
            }
            if !matches!(
                format_utils::parse_format(param),
                Ok((MediaType::Video, MediaSubtype::Raw))
            ) {
                return;
            }
            let mut info = VideoInfoRaw::new();
            if info.parse(param).is_err() {
                return;
            }
            let size = info.size();
            *format = Format {
                width: size.width,
                height: size.height,
                red_first: matches!(info.format(), VideoFormat::RGBx | VideoFormat::RGBA),
            };
            *lock(&on_format.size) = Some((size.width, size.height));
            on_format.size_changed.notify_all();
        })
        .process(move |stream, format| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let mut sink = lock(&on_frame.sink);
            let Some(sink) = sink.as_mut() else { return };
            let now = Instant::now();
            // Pace to the share's rate, and skip while the encoder still holds a picture.
            if now + Duration::from_millis(2) < sink.next_frame
                || sink.stop.load(Ordering::Acquire)
                || sink.pending.swap(true, Ordering::AcqRel)
            {
                return;
            }
            let delivered = copy_frame(&mut buffer, format, sink);
            if delivered {
                let interval =
                    Duration::from_secs_f64(1.0 / f64::from(sink.fps.load(Ordering::Acquire).max(1)));
                sink.next_frame = (sink.next_frame + interval).max(now + interval / 2);
            } else {
                sink.pending.store(false, Ordering::Release);
            }
        })
        .register()?;

    let format = pw::spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pw::spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pw::spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        pw::spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA,
        ),
        pw::spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            spa::utils::Rectangle { width: 1920, height: 1080 },
            spa::utils::Rectangle { width: 2, height: 2 },
            spa::utils::Rectangle { width: MAX_SHARE_WIDTH, height: MAX_SHARE_HEIGHT }
        ),
        pw::spa::pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction { num: 60, denom: 1 },
            spa::utils::Fraction { num: 0, denom: 1 },
            spa::utils::Fraction { num: 240, denom: 1 }
        ),
    );
    let bytes = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(format),
    )
    .map_err(|_| pw::Error::CreationFailed)?
    .0
    .into_inner();
    let pod = spa::pod::Pod::from_bytes(&bytes).ok_or(pw::Error::CreationFailed)?;
    stream.connect(
        spa::utils::Direction::Input,
        Some(node),
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
        &mut [pod],
    )?;
    let _ = ready.send(Ok(()));
    main_loop.run();
    Ok(())
}

/// Copy one PipeWire picture into a recycled buffer as tightly packed BGRA and hand it to
/// the encoder. False if nothing was sent (an empty or unreadable buffer, a full queue).
fn copy_frame(buffer: &mut pw::buffer::Buffer<'_>, format: &Format, sink: &mut Sink) -> bool {
    let (width, height) = (format.width, format.height);
    let row_bytes = width as usize * 4;
    let data_len = row_bytes * height as usize;
    if width == 0
        || height == 0
        || width > MAX_SHARE_WIDTH
        || height > MAX_SHARE_HEIGHT
        || data_len > MAX_RAW_BYTES
    {
        return false;
    }
    let Some(data) = buffer.datas_mut().first_mut() else { return false };
    let chunk = data.chunk();
    if chunk.flags().contains(spa::buffer::ChunkFlags::CORRUPTED) || chunk.size() == 0 {
        // The desktop sent no new picture (nothing changed), or a damaged one.
        return false;
    }
    let offset = chunk.offset() as usize;
    let stride = match usize::try_from(chunk.stride()) {
        Ok(stride) if stride >= row_bytes => stride,
        _ => row_bytes,
    };
    let Some(source) = data.data() else { return false };
    let Some(source) = source.get(offset..).filter(|source| {
        source.len() >= stride * (height as usize - 1) + row_bytes
    }) else {
        return false;
    };
    let mut pixels = sink.recycle.try_recv().unwrap_or_default();
    pixels.clear();
    pixels.reserve_exact(data_len);
    for row in source.chunks(stride).take(height as usize) {
        pixels.extend_from_slice(&row[..row_bytes]);
    }
    if format.red_first {
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
    sink.frames
        .try_send(RawFrame {
            width,
            height,
            stride: row_bytes,
            data: pixels,
        })
        .is_ok()
}

