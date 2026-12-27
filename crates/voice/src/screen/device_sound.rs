//! The sound of a capture card or camera shared in a stream: the sound input that belongs to
//! the same device, as 48 kHz stereo. Windows says which input that is (both carry the
//! device's container id, which is what Discord's desktop app goes by); where it doesn't,
//! and on Linux, the names tell: "Digital Audio Interface (Game Capture HD60 X)" is the
//! card "Game Capture HD60 X".

use crate::screen::AudioChunk;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use tokio::sync::mpsc::Sender;

/// Interleaved samples in one chunk: 20 ms of 48 kHz stereo.
const CHUNK: usize = 960 * 2;

/// A running capture. Dropping it stops it.
pub(super) struct DeviceSound {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl DeviceSound {
    /// Capture the sound of camera `id` (as [`super::camera::devices`] lists it) while `ready`.
    /// An error when the device has none of its own.
    pub(super) fn start(
        id: u64,
        send: Sender<AudioChunk>,
        ready: Arc<AtomicBool>,
        epoch: Arc<AtomicU64>,
    ) -> Result<Self, &'static str> {
        let (stop, stopped) = mpsc::channel::<()>();
        let (opened_send, opened) = mpsc::sync_channel(1);
        // A thread of its own: the capture's thread keeps the COM apartment it has.
        let thread = std::thread::Builder::new()
            .name("rustcord-device-sound".into())
            .spawn(move || {
                let stream = open(id, Output::new(send, ready, epoch));
                let failed = stream.is_err();
                let _ = opened_send.send(stream.as_ref().map(|_| ()).map_err(|error| *error));
                if !failed {
                    // Until the share is over (the other end goes with it).
                    let _ = stopped.recv();
                }
                drop(stream);
            })
            .map_err(|_| "the sound's thread could not start")?;
        let sound = Self {
            stop: Some(stop),
            thread: Some(thread),
        };
        opened
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| "the device's sound input did not open")??;
        Ok(sound)
    }
}

impl Drop for DeviceSound {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn open(id: u64, output: Output) -> Result<cpal::Stream, &'static str> {
    let host = cpal::default_host();
    let input = input_of(&host, id).ok_or("the device has no sound input of its own")?;
    if is_call_microphone(&host, &input) {
        // (A webcam's: your voice is in the call already, and would be heard twice.)
        return Err("its sound input is the microphone of the call");
    }
    let config = config(&input)?;
    let stream_config = crate::audio::input_stream_config(&config);
    let capture = Capture {
        left: crate::mic::Resampler::new(config.sample_rate()),
        right: crate::mic::Resampler::new(config.sample_rate()),
        waiting: Vec::with_capacity(8),
        output,
    };
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => stream::<f32>(&input, stream_config, capture),
        cpal::SampleFormat::I16 => stream::<i16>(&input, stream_config, capture),
        cpal::SampleFormat::I32 => stream::<i32>(&input, stream_config, capture),
        cpal::SampleFormat::U16 => stream::<u16>(&input, stream_config, capture),
        _ => Err("the device's sound format is not supported"),
    }?;
    stream.play().map_err(|_| "the device's sound could not start")?;
    log::info!(
        "go live: sharing the device's own sound ({} Hz, {} ch)",
        config.sample_rate(),
        config.channels()
    );
    Ok(stream)
}

/// Stereo at 48 kHz where the device has it, else as a microphone would be opened.
fn config(input: &cpal::Device) -> Result<cpal::SupportedStreamConfig, &'static str> {
    use cpal::SampleFormat::{F32, I16, I32, U16};
    let stereo = input.supported_input_configs().ok().and_then(|configs| {
        configs
            .take(64)
            .filter(|c| c.channels() == 2 && matches!(c.sample_format(), F32 | I16 | I32 | U16))
            .find_map(|c| c.try_with_sample_rate(48_000))
    });
    stereo.map_or_else(|| crate::audio::input_config(input), Ok)
}

/// The sound input of camera `id`.
fn input_of(host: &cpal::Host, id: u64) -> Option<cpal::Device> {
    let inputs: Vec<cpal::Device> = host.input_devices().ok()?.take(64).collect();
    #[cfg(target_os = "windows")]
    if let Some(device) = super::camera::container(id) {
        let same = |input: &&cpal::Device| {
            let endpoint = input.id().ok().map(|id| id.to_string());
            endpoint.and_then(|endpoint| super::camera::sound_container(&endpoint)) == Some(device)
        };
        if let Some(input) = inputs.iter().find(same) {
            return Some(input.clone());
        }
    }
    let name = super::camera::devices().ok()?.into_iter().find(|device| device.id == id)?.name;
    inputs.into_iter().find(|input| belongs(&crate::audio::label(input), &name))
}

/// Whether the sound input called `input` is the video device `video`'s: one's name holds
/// the other's, whatever words the system puts round it.
fn belongs(input: &str, video: &str) -> bool {
    let plain = |name: &str| -> String {
        let plain: String = name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
        // "Live Gamer Ultra-Video" has "Live Gamer Ultra-Audio".
        plain.trim_end_matches("video").trim_end_matches("audio").to_owned()
    };
    let inner = input.rsplit_once('(').map_or(input, |(_, inner)| inner.trim_end_matches(')'));
    let (video, input, inner) = (plain(video), plain(input), plain(inner));
    // (A short name such as "Cam" would be part of too many.)
    video.len() >= 5 && (input.contains(&video) || (inner.len() >= 5 && video.contains(&inner)))
}

/// The microphone you speak with in the call: chosen in Voice & Video, or the system's.
fn is_call_microphone(host: &cpal::Host, input: &cpal::Device) -> bool {
    let id = |device: &cpal::Device| device.id().ok().map(|id| id.to_string());
    let chosen = crate::settings::wanted_devices().0;
    let microphone = chosen.or_else(|| host.default_input_device().as_ref().and_then(id));
    microphone.is_some() && microphone == id(input)
}

fn stream<T>(
    input: &cpal::Device,
    config: cpal::StreamConfig,
    mut capture: Capture,
) -> Result<cpal::Stream, &'static str>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let channels = usize::from(config.channels).max(1);
    let mut reported = false;
    input
        .build_input_stream(
            config,
            move |data: &[T], _| {
                crate::timer::Realtime::for_this_thread("device sound");
                for frame in data.chunks_exact(channels) {
                    let left = crate::audio::sanitize(frame[0].to_sample::<f32>());
                    let right = frame.get(1).map_or(left, |right| crate::audio::sanitize(right.to_sample::<f32>()));
                    capture.frame(left, right);
                }
            },
            move |error| {
                if crate::audio::is_fatal_error(&error) && !std::mem::replace(&mut reported, true) {
                    log::warn!("go live: the device's sound stopped: {error}");
                }
            },
            None,
        )
        .map_err(|_| "the device's sound input could not be opened")
}

/// The device's rate to 48 kHz, both sides alike.
struct Capture {
    left: Option<crate::mic::Resampler>,
    right: Option<crate::mic::Resampler>,
    /// The left side's samples while the right side's are worked out: few at a time.
    waiting: Vec<f32>,
    output: Output,
}

impl Capture {
    fn frame(&mut self, left: f32, right: f32) {
        let (Some(to_left), Some(to_right)) = (&mut self.left, &mut self.right) else {
            self.output.push(left, right);
            return;
        };
        self.waiting.clear();
        to_left.process(left, |sample| self.waiting.push(sample));
        let mut left = self.waiting.iter();
        to_right.process(right, |sample| {
            if let Some(left) = left.next() {
                self.output.push(*left, sample);
            }
        });
    }
}

/// 20 ms chunks to the share, while it is ready for them.
struct Output {
    send: Sender<AudioChunk>,
    ready: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    chunk: Vec<f32>,
    /// The generation the chunk's first sample was captured under.
    started: u64,
}

impl Output {
    fn new(send: Sender<AudioChunk>, ready: Arc<AtomicBool>, epoch: Arc<AtomicU64>) -> Self {
        Self {
            send,
            ready,
            epoch,
            chunk: Vec::with_capacity(CHUNK),
            started: 0,
        }
    }

    fn push(&mut self, left: f32, right: f32) {
        if self.chunk.is_empty() {
            self.started = self.epoch.load(Ordering::Acquire);
        }
        self.chunk.extend([left, right]);
        if self.chunk.len() < CHUNK {
            return;
        }
        // Nobody may hear it yet, or the share changed meanwhile: these 20 ms are dropped.
        let wanted = self.ready.load(Ordering::Acquire) && self.started == self.epoch.load(Ordering::Acquire);
        if let Some(room) = wanted.then(|| self.send.try_reserve().ok()).flatten() {
            room.send(AudioChunk {
                samples: self.chunk.clone(),
                epoch: self.started,
            });
        }
        self.chunk.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cards_sound_is_found_by_its_name() {
        let same = [
            ("Digital Audio Interface (Game Capture HD60 X)", "Game Capture HD60 X"),
            ("Digital Audio Interface (2- Game Capture HD60 X)", "Game Capture HD60 X"),
            ("HDMI (Live Gamer Ultra-Audio)", "Live Gamer Ultra-Video"),
            ("Digitale Audioschnittstelle (USB3. 0 capture)", "USB3. 0 capture"),
            ("Cam Link 4K, USB Audio", "Cam Link 4K"),
            ("Microphone (C920 HD Pro)", "C920 HD Pro Webcam"),
        ];
        for (input, video) in same {
            assert!(belongs(input, video), "{input} belongs to {video}");
        }
        let others = [
            ("Microphone (HyperX Cloud II)", "Game Capture HD60 X"),
            ("Microphone (Realtek Audio)", "USB Video"),
            ("Microphone (Webcam)", "Cam"),
            ("Line (Audio)", "Integrated Camera"),
        ];
        for (input, video) in others {
            assert!(!belongs(input, video), "{input} is not {video}'s");
        }
    }

    #[test]
    fn sound_leaves_in_chunks_of_20_ms_once_the_share_is_ready() {
        let (send, mut receive) = tokio::sync::mpsc::channel(4);
        let ready = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(3));
        let mut capture = Capture {
            left: None,
            right: None,
            waiting: Vec::new(),
            output: Output::new(send, ready.clone(), epoch.clone()),
        };
        let second = |capture: &mut Capture, frames: usize| {
            for _ in 0..frames {
                capture.frame(0.25, -0.5);
            }
        };
        second(&mut capture, 960);
        assert!(receive.try_recv().is_err(), "nobody may hear it yet");
        ready.store(true, Ordering::Release);
        second(&mut capture, 959);
        assert!(receive.try_recv().is_err());
        second(&mut capture, 1);
        let chunk = receive.try_recv().unwrap();
        assert_eq!((chunk.samples.len(), chunk.epoch), (CHUNK, 3));
        assert_eq!(chunk.samples[..4], [0.25, -0.5, 0.25, -0.5]);
        // A chunk begun before a change is not sent after it.
        second(&mut capture, 10);
        epoch.store(4, Ordering::Release);
        second(&mut capture, 950);
        assert!(receive.try_recv().is_err());
    }

    #[test]
    fn a_44100_hz_card_keeps_its_two_sides() {
        let (send, mut receive) = tokio::sync::mpsc::channel(64);
        let mut capture = Capture {
            left: crate::mic::Resampler::new(44_100),
            right: crate::mic::Resampler::new(44_100),
            waiting: Vec::new(),
            output: Output::new(send, Arc::new(AtomicBool::new(true)), Arc::default()),
        };
        for _ in 0..44_100 / 2 {
            capture.frame(0.5, -0.25);
        }
        let mut chunks = 0;
        while let Ok(chunk) = receive.try_recv() {
            chunks += 1;
            for side in chunk.samples.chunks_exact(2) {
                assert!((side[0] - 0.5).abs() < 0.01 && (side[1] + 0.25).abs() < 0.01, "{side:?}");
            }
        }
        // Half a second is 25 chunks (the last one may still be filling).
        assert!((24..=25).contains(&chunks), "{chunks} chunks");
    }
}
