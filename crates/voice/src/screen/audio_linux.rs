// RustCord: Go Live system audio on Linux, through PipeWire.
//
// Like the Windows process loopback, this shares what the computer plays except RustCord's
// own process tree, so the call is never echoed back into the stream. Every application's
// playback stream (a `Stream/Output/Audio` node) gets a capture stream of its own, which
// PipeWire converts to 48 kHz stereo float; a 10 ms timer mixes them into the share's
// audio chunks. Applications that start or stop playing are followed as they come and go.
//! Linux system-audio capture for Go Live: every other application's playback, mixed.
use crate::screen::{AudioChunk, MAX_AUDIO_SAMPLES};
use pipewire as pw;
use pw::spa;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use std::time::Duration;
use tokio::sync::mpsc::Sender;

const RATE: u32 = 48_000;
const CHANNELS: usize = 2;
/// One mix: 10 ms of stereo.
const MIX_SAMPLES: usize = RATE as usize / 100 * CHANNELS;
const MIX_INTERVAL: Duration = Duration::from_millis(10);
/// At most this much of one application is held back (late timer, a burst): older
/// samples are dropped rather than delaying the stream.
const MAX_QUEUED: usize = RATE as usize / 5 * CHANNELS;
/// Applications captured at once; a desktop with more players than this is unusual.
const MAX_APPS: usize = 32;

/// RustCord: the applications a share's audio includes, by name; `None` is everything.
/// Read on every mix, so a change applies to a running share at once.
static SHARED_APPS: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

pub(crate) fn set_shared_apps(apps: Option<Vec<String>>) {
    *SHARED_APPS.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = apps;
}

fn shared(name: &str) -> bool {
    SHARED_APPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_none_or(|apps| apps.iter().any(|app| app == name))
}

/// The other applications playing sound now, by name, for choosing what a share includes
/// (blocking, a PipeWire round trip).
pub(crate) fn playing() -> Vec<String> {
    std::thread::Builder::new()
        .name("rustcord-audio-apps".into())
        .spawn(|| list_playing().unwrap_or_default())
        .ok()
        .and_then(|thread| thread.join().ok())
        .unwrap_or_default()
}

fn list_playing() -> Result<Vec<String>, pw::Error> {
    pw::init();
    let main_loop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;
    let names: Rc<RefCell<Vec<String>>> = Rc::default();
    let _registry = registry
        .add_listener_local()
        .global({
            let names = names.clone();
            move |global| {
                let Some(props) = global.props else { return };
                if global.type_ != pw::types::ObjectType::Node
                    || props.get(*pw::keys::MEDIA_CLASS) != Some("Stream/Output/Audio")
                {
                    return;
                }
                let Some(name) = app_name(props) else { return };
                // RustCord's own playback (the call) is never shared.
                let mut names = names.borrow_mut();
                if !name.to_lowercase().contains("rustcord") && !names.iter().any(|known| known == name) {
                    names.push(name.to_owned());
                }
            }
        })
        .register();
    let pending = core.sync(0)?;
    let _core = core
        .add_listener_local()
        .done({
            let main_loop = main_loop.downgrade();
            move |id, seq| {
                if id == pw::core::PW_ID_CORE
                    && seq == pending
                    && let Some(main_loop) = main_loop.upgrade()
                {
                    main_loop.quit();
                }
            }
        })
        .register();
    main_loop.run();
    let mut names = names.take();
    names.sort_by_key(|name| name.to_lowercase());
    Ok(names)
}

/// What the person knows an application as.
fn app_name(props: &spa::utils::dict::DictRef) -> Option<&str> {
    props
        .get(*pw::keys::APP_NAME)
        .or_else(|| props.get(*pw::keys::NODE_NAME))
        .filter(|name| !name.is_empty())
}

/// The running capture. Dropping it stops capture and joins its thread.
pub(crate) struct Audio {
    quit: pw::channel::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Audio {
    pub(crate) fn start(
        send: Sender<AudioChunk>,
        ready: Arc<AtomicBool>,
        epoch: Arc<AtomicU64>,
    ) -> Result<Self, &'static str> {
        let (quit, quit_receive) = pw::channel::channel();
        let (started_send, started) = mpsc::channel();
        let output = Output { send, ready, epoch };
        let thread = std::thread::Builder::new()
            .name("rustcord-stream-audio".into())
            .spawn(move || {
                if run(output, quit_receive, &started_send).is_err() {
                    let _ = started_send.send(false);
                }
            })
            .map_err(|_| "Could not start system audio capture")?;
        let audio = Self {
            quit,
            thread: Some(thread),
        };
        if started.recv() != Ok(true) {
            return Err("Could not connect to PipeWire for system audio");
        }
        Ok(audio)
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        let _ = self.quit.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The share's side: where mixed chunks go, and when they may.
struct Output {
    send: Sender<AudioChunk>,
    /// Secure stream media.
    ready: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
}

impl Output {
    fn push(&self, samples: &[f32]) {
        if samples.is_empty()
            || samples.len() > MAX_AUDIO_SAMPLES
            || !self.ready.load(Ordering::Acquire)
        {
            return;
        }
        let epoch = self.epoch.load(Ordering::Acquire);
        // Reserve first: a stalled transport must not allocate for dropped chunks.
        if let Ok(permit) = self.send.try_reserve() {
            let samples = samples
                .iter()
                .map(|&sample| if sample.is_finite() { sample.clamp(-1.0, 1.0) } else { 0.0 })
                .collect();
            permit.send(AudioChunk { samples, epoch });
        }
    }
}

/// One captured application.
struct App {
    name: String,
    queue: Rc<RefCell<VecDeque<f32>>>,
    _listener: pw::stream::StreamListener<()>,
    // After the listener: the stream disconnects when dropped.
    _stream: pw::stream::StreamRc,
}

fn run(
    output: Output,
    quit: pw::channel::Receiver<()>,
    started: &mpsc::Sender<bool>,
) -> Result<(), pw::Error> {
    pw::init();
    let main_loop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;
    let _quit = quit.attach(main_loop.loop_(), {
        let main_loop = main_loop.downgrade();
        move |()| {
            if let Some(main_loop) = main_loop.upgrade() {
                main_loop.quit();
            }
        }
    });

    let apps: Rc<RefCell<HashMap<u32, App>>> = Rc::default();
    // Playback nodes bound for their full properties: the registry's summary of a node
    // carries no process id, its info does.
    let nodes: Rc<RefCell<HashMap<u32, (pw::node::Node, pw::node::NodeListener)>>> = Rc::default();
    let own = std::process::id();
    let _registry = registry
        .add_listener_local()
        .global({
            let apps = apps.clone();
            let nodes = nodes.clone();
            let core = core.downgrade();
            let registry = registry.downgrade();
            move |global| {
                if global.type_ != pw::types::ObjectType::Node
                    || global
                        .props
                        .and_then(|props| props.get(*pw::keys::MEDIA_CLASS))
                        != Some("Stream/Output/Audio")
                {
                    return;
                }
                let (Some(registry), Some(serial)) = (
                    registry.upgrade(),
                    global.props.and_then(|props| props.get("object.serial")),
                ) else {
                    return;
                };
                if nodes.borrow().len() >= MAX_APPS {
                    return;
                }
                let Ok(node) = registry.bind::<pw::node::Node, _>(global) else { return };
                let id = global.id;
                let serial = serial.to_owned();
                let listener = node
                    .add_listener_local()
                    .info({
                        let apps = apps.clone();
                        let core = core.upgrade().map(|core| core.downgrade());
                        move |info| {
                            let pid = info
                                .props()
                                .and_then(|props| props.get(*pw::keys::APP_PROCESS_ID))
                                .and_then(|pid| pid.parse::<u32>().ok());
                            // Without a process the source is unknown (it could be the
                            // call itself), and RustCord's own playback is the call.
                            if !pid.is_some_and(|pid| pid != 0 && !descends_from(pid, own)) {
                                return;
                            }
                            let Some(core) = core.as_ref().and_then(|core| core.upgrade()) else {
                                return;
                            };
                            let mut apps = apps.borrow_mut();
                            if apps.contains_key(&id) {
                                return;
                            }
                            let name = info
                                .props()
                                .and_then(app_name)
                                .unwrap_or_default()
                                .to_owned();
                            if let Ok(app) = capture(&core, &serial, name) {
                                apps.insert(id, app);
                            }
                        }
                    })
                    .register();
                nodes.borrow_mut().insert(id, (node, listener));
            }
        })
        .global_remove({
            let apps = apps.clone();
            let nodes = nodes.clone();
            move |id| {
                apps.borrow_mut().remove(&id);
                nodes.borrow_mut().remove(&id);
            }
        })
        .register();

    let mix = RefCell::new(vec![0.0f32; MIX_SAMPLES]);
    let timer = main_loop.loop_().add_timer({
        let apps = apps.clone();
        move |expirations| {
            let mut mix = mix.borrow_mut();
            // A late timer catches up, but never by more than the queues hold.
            for _ in 0..expirations.clamp(1, 20) {
                mix.fill(0.0);
                let mut audible = false;
                for app in apps.borrow().values() {
                    let mut queue = app.queue.borrow_mut();
                    if !shared(&app.name) {
                        // Left out of the share: its sound is discarded, not delayed.
                        queue.clear();
                        continue;
                    }
                    let count = queue.len().min(MIX_SAMPLES) & !1;
                    for (out, sample) in mix.iter_mut().zip(queue.drain(..count)) {
                        *out += sample;
                    }
                    audible |= count > 0;
                }
                if audible {
                    output.push(&mix);
                }
            }
        }
    });
    let _ = timer.update_timer(Some(MIX_INTERVAL), Some(MIX_INTERVAL));

    let _ = started.send(true);
    main_loop.run();
    // Streams and proxies before the core they belong to.
    apps.borrow_mut().clear();
    nodes.borrow_mut().clear();
    Ok(())
}

/// A capture stream on one application's playback, converted to 48 kHz stereo float.
fn capture(core: &pw::core::CoreRc, serial: &str, name: String) -> Result<App, pw::Error> {
    let stream = pw::stream::StreamRc::new(
        core.clone(),
        "rustcord-go-live-audio",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
            "target.object" => serial,
            // Follow this application only; never fall back to a microphone.
            *pw::keys::NODE_DONT_RECONNECT => "true",
            // Listening must not keep a paused player's graph running.
            *pw::keys::NODE_PASSIVE => "true",
        },
    )?;
    let queue: Rc<RefCell<VecDeque<f32>>> = Rc::default();
    let listener = stream
        .add_local_listener_with_user_data(())
        .process({
            let queue = queue.clone();
            move |stream, ()| {
                let Some(mut buffer) = stream.dequeue_buffer() else { return };
                let Some(data) = buffer.datas_mut().first_mut() else { return };
                let (offset, size) = (data.chunk().offset() as usize, data.chunk().size() as usize);
                let Some(bytes) = data.data().and_then(|bytes| bytes.get(offset..offset + size))
                else {
                    return;
                };
                let mut queue = queue.borrow_mut();
                queue.extend(
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|sample| f32::from_le_bytes(*sample)),
                );
                let excess = queue.len().saturating_sub(MAX_QUEUED) & !1;
                queue.drain(..excess);
            }
        })
        .register()?;

    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(RATE);
    info.set_channels(CHANNELS as u32);
    let mut position = [0; spa::sys::SPA_AUDIO_MAX_CHANNELS as usize];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
    position[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
    info.set_position(position);
    let format = spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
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
        None,
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
        &mut [pod],
    )?;
    Ok(App {
        name,
        queue,
        _listener: listener,
        _stream: stream,
    })
}

/// Whether `pid` is `own` or one of its descendants (RustCord's web views play sound too).
fn descends_from(mut pid: u32, own: u32) -> bool {
    for _ in 0..16 {
        if pid == own {
            return true;
        }
        let Some(parent) = parent_of(pid) else { return false };
        if parent <= 1 {
            return false;
        }
        pid = parent;
    }
    false
}

fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name may contain spaces and parentheses: fields follow the last ')'.
    let fields = &stat[stat.rfind(')')? + 2..];
    fields.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_process_is_excluded() {
        assert!(descends_from(std::process::id(), std::process::id()));
        assert!(!descends_from(1, std::process::id()));
    }

    /// Needs a desktop session with something playing: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn captures_other_applications() {
        let (send, mut receive) = tokio::sync::mpsc::channel(64);
        let audio = Audio::start(send, Arc::new(AtomicBool::new(true)), Arc::default())
            .expect("PipeWire");
        std::thread::sleep(Duration::from_secs(2));
        drop(audio);
        let mut samples = 0;
        let mut peak = 0.0f32;
        while let Ok(chunk) = receive.try_recv() {
            samples += chunk.samples.len();
            peak = chunk.samples.iter().fold(peak, |peak, sample| peak.max(sample.abs()));
        }
        println!("captured {samples} samples, peak {peak}");
        assert!(samples > 0 && peak > 0.0);
    }

    /// Needs a desktop session with something playing: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn lists_playing_applications() {
        let apps = playing();
        println!("playing: {apps:?}");
        assert!(!apps.is_empty());
        assert!(apps.iter().all(|app| !app.to_lowercase().contains("rustcord")));
    }

    #[test]
    fn parent_is_read_from_proc() {
        let parent = parent_of(std::process::id()).expect("own parent");
        assert!(parent > 0);
        assert!(!descends_from(parent, std::process::id()));
    }
}
