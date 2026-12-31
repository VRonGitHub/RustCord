//! Keep the players on a mixer of their own. Replacing the device must not
//! discard the video decoder's one receiver, a paused track or the ringing loop.

use rodio::{ChannelCount, DeviceSinkBuilder, DeviceSinkError, MixerDeviceSink, SampleRate, Source};
use rodio::cpal::{self, traits::{DeviceTrait, HostTrait}};
use rodio::mixer::{Mixer, MixerSource};
use std::sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}};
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

pub(super) struct Output {
    pub mixer: Mixer,
    source: Arc<Mutex<MixerSource>>,
    device: Option<MixerDeviceSink>,
    id: Option<String>,
    reads: Arc<AtomicU64>,
    last_read: Instant,
    check: Instant,
    /// Why the speakers couldn't be opened the last time (said once in the log).
    trouble: Option<String>,
}

impl Default for Output {
    fn default() -> Self {
        let (mixer, source) = rodio::mixer::mixer(CHANNELS, RATE);
        let now = Instant::now();
        Self {
            mixer, source: Arc::new(Mutex::new(source)), device: None, id: None,
            reads: Arc::default(), last_read: now, check: now, trouble: None,
        }
    }
}

impl Output {
    pub fn available(&self) -> bool {
        self.device.is_some()
    }

    pub fn refresh(&mut self) -> Duration {
        let now = Instant::now();
        if self.check > now {
            return self.check - now;
        }
        self.check = now + CHECK;
        let id = default_id();
        if self.reads.swap(0, Ordering::Relaxed) != 0 {
            self.last_read = now;
        }
        // A failed device lookup alone is no reason to interrupt healthy playback.
        if self.device.is_some() && now.duration_since(self.last_read) < STALLED
            && (id.is_none() || id == self.id)
        {
            return CHECK;
        }
        self.device = None;
        match open_speakers() {
            Ok(mut device) => {
                if self.trouble.take().is_some() {
                    log::info!("audio: the speakers are back");
                }
                device.log_on_drop(false);
                self.reads = Arc::default();
                device.mixer().add(Feed {
                    source: self.source.clone(), reads: self.reads.clone(), samples: [0.0; 192], at: 192,
                });
                self.device = Some(device);
                self.id = id;
                self.last_read = now;
            }
            Err(e) => {
                let why = e.to_string();
                if self.trouble.as_ref() != Some(&why) {
                    log::warn!("audio: the speakers can't be opened: {why}");
                    self.trouble = Some(why);
                }
            }
        }
        CHECK
    }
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
    let feed = || Feed { source: output.source.clone(), reads: output.reads.clone(), samples: [0.0; 192], at: 192 };
    let mut first = feed();
    assert!(first.by_ref().take(192).all(|x| x == 0.0));
    output.mixer.add(rodio::buffer::SamplesBuffer::new(CHANNELS, RATE, (0..384).map(|i| i as f32).collect::<Vec<_>>()));
    assert_eq!(first.nth(191), Some(191.0));
    drop(first);
    assert_eq!(feed().next(), Some(192.0));
}
