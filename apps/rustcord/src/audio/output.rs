//! Keep the players on a mixer of their own. Replacing the device must not
//! discard the video decoder's one receiver, a paused track or the ringing loop.
//!
//! The mixer is also all the UI thread ever touches: opening, checking and
//! closing the speakers happens on a worker thread. A sound server that stops
//! answering (PulseAudio's device lookup has no timeout) can then hold up only
//! that thread, never the window or the keyboard.

use rodio::{ChannelCount, DeviceSinkBuilder, DeviceSinkError, MixerDeviceSink, SampleRate, Source};
use rodio::cpal::{self, traits::{DeviceTrait, HostTrait}};
use rodio::mixer::{Mixer, MixerSource};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64, Ordering}};
use std::time::{Duration, Instant};

const CHECK: Duration = Duration::from_secs(1);
/// Speakers that take no sound for this long are opened again. (Bluetooth ones
/// may take a few seconds to start.)
const STALLED: Duration = Duration::from_secs(4);
const CHANNELS: ChannelCount = ChannelCount::new(2).unwrap();
const RATE: SampleRate = SampleRate::new(48_000).unwrap();

fn default_id() -> Option<String> {
    cpal::default_host().default_output_device()?.id().ok().map(|id| id.to_string())
}

/// The system's default speakers. Where they can't be opened just now (a game
/// or a music player has them to itself), rodio's own choice is any other
/// output, say a monitor without speakers, and the sounds of a whole call
/// would go there. On Windows they wait for the right ones instead. (On Linux
/// a sound server's "default" may be missing for good.)
fn open_speakers() -> Result<MixerDeviceSink, DeviceSinkError> {
    if cfg!(windows) {
        DeviceSinkBuilder::from_default_device()?.open_sink_or_fallback()
    } else {
        DeviceSinkBuilder::open_default_sink()
    }
}

/// What the UI and the speaker worker share.
struct Shared {
    source: Arc<Mutex<MixerSource>>,
    reads: Arc<AtomicU64>,
    available: AtomicBool,
    stop: AtomicBool,
}

pub(super) struct Output {
    pub mixer: Mixer,
    shared: Arc<Shared>,
    /// The speaker worker, once there was a reason to open them.
    worker: Option<std::thread::Thread>,
}

impl Default for Output {
    fn default() -> Self {
        let (mixer, source) = rodio::mixer::mixer(CHANNELS, RATE);
        Self {
            mixer,
            shared: Arc::new(Shared {
                source: Arc::new(Mutex::new(source)),
                reads: Arc::default(),
                available: AtomicBool::new(false),
                stop: AtomicBool::new(false),
            }),
            worker: None,
        }
    }
}

impl Output {
    pub fn available(&self) -> bool {
        self.shared.available.load(Ordering::Acquire)
    }

    /// Start opening (or keeping an eye on) the speakers. Never touches the
    /// sound server itself, so it is safe on the UI thread.
    pub fn refresh(&mut self) -> Duration {
        if self.worker.is_none() {
            let shared = self.shared.clone();
            match std::thread::Builder::new()
                .name("audio-output".into())
                .spawn(move || run(shared))
            {
                Ok(handle) => self.worker = Some(handle.thread().clone()),
                Err(e) => log::warn!("audio: can't start the speaker thread: {e}"),
            }
        }
        CHECK
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(thread) = &self.worker {
            thread.unpark();
        }
        // Not joined: it may be waiting on a sound server that never answers.
        // Once that call returns it sees `stop` and lets the device go.
    }
}

/// The speaker worker: one check a second, just as the UI used to do, but off
/// the UI thread. While `open_speakers` or the device lookup blocks, the
/// window keeps painting and taking input.
fn run(shared: Arc<Shared>) {
    let mut device: Option<MixerDeviceSink> = None;
    let mut id: Option<String> = None;
    let mut last_read = Instant::now();
    // Why the speakers couldn't be opened the last time (said once in the log).
    let mut trouble: Option<String> = None;

    loop {
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        let now = Instant::now();
        let id_now = default_id();
        if shared.reads.swap(0, Ordering::Relaxed) != 0 {
            last_read = now;
        }
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        // A failed device lookup alone is no reason to interrupt healthy playback.
        let healthy = device.is_some() && now.duration_since(last_read) < STALLED
            && (id_now.is_none() || id_now == id);
        if !healthy {
            device = None;
            shared.available.store(false, Ordering::Release);
            match open_speakers() {
                Ok(mut opened) => {
                    if trouble.take().is_some() {
                        log::info!("audio: the speakers are back");
                    }
                    opened.log_on_drop(false);
                    shared.reads.store(0, Ordering::Relaxed);
                    opened.mixer().add(Feed {
                        source: shared.source.clone(),
                        reads: shared.reads.clone(),
                        samples: [0.0; 192],
                        at: 192,
                    });
                    device = Some(opened);
                    id = id_now;
                    last_read = Instant::now();
                    shared.available.store(true, Ordering::Release);
                }
                Err(e) => {
                    let why = e.to_string();
                    if trouble.as_ref() != Some(&why) {
                        log::warn!("audio: the speakers can't be opened: {why}");
                        trouble = Some(why);
                    }
                }
            }
        }
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        std::thread::park_timeout(CHECK);
    }
    shared.available.store(false, Ordering::Release);
    drop(device);
}

// Only the audio thread reads the mixer. Lock once per 2 ms, so even a
// driver that closes asynchronously can never read the same samples twice.
struct Feed {
    source: Arc<Mutex<MixerSource>>,
    reads: Arc<AtomicU64>,
    samples: [f32; 192],
    at: usize,
}

impl Iterator for Feed {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.at == self.samples.len() {
            let mut source = self.source.lock().unwrap_or_else(|e| e.into_inner());
            for sample in &mut self.samples {
                *sample = source.next().unwrap_or(0.0);
            }
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.at = 0;
        }
        self.at += 1;
        Some(self.samples[self.at - 1])
    }
}

impl Source for Feed {
    fn current_span_len(&self) -> Option<usize> { None }
    fn channels(&self) -> ChannelCount { CHANNELS }
    fn sample_rate(&self) -> SampleRate { RATE }
    fn total_duration(&self) -> Option<Duration> { None }
}

#[test]
fn a_replacement_device_picks_up_the_same_track() {
    let output = Output::default();
    let feed = || Feed { source: output.shared.source.clone(), reads: output.shared.reads.clone(), samples: [0.0; 192], at: 192 };
    let mut first = feed();
    assert!(first.by_ref().take(192).all(|x| x == 0.0));
    output.mixer.add(rodio::buffer::SamplesBuffer::new(CHANNELS, RATE, (0..384).map(|i| i as f32).collect::<Vec<_>>()));
    assert_eq!(first.nth(191), Some(191.0));
    drop(first);
    assert_eq!(feed().next(), Some(192.0));
}
