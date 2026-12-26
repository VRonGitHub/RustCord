//! Pitch-preserving playback for attachments and the sound of a video.

use rodio::{source::SeekError, ChannelCount, SampleRate, Source};
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Speed(u16);

impl Speed {
    pub const ALL: [Self; 7] = [Self(50), Self(75), Self(100), Self(120), Self(150), Self(200), Self(300)];

    pub fn factor(self) -> f64 {
        f64::from(self.0) / 100.0
    }
}

impl Default for Speed {
    fn default() -> Self {
        Self(100)
    }
}

pub struct Playback {
    speed: AtomicU16,
    micros: AtomicU64,
    /// Video seeks invalidate the read-ahead as well as the decoder queue.
    pub generation: AtomicU64,
}

impl Default for Playback {
    fn default() -> Self {
        Self { speed: Speed::default().0.into(), micros: 0.into(), generation: 0.into() }
    }
}

impl Playback {
    pub fn speed(&self) -> Speed {
        Speed(self.speed.load(Ordering::Relaxed))
    }

    pub fn set_speed(&self, speed: Speed) {
        self.speed.store(speed.0, Ordering::Relaxed);
    }

    pub fn position(&self) -> Duration {
        Duration::from_micros(self.micros.load(Ordering::Relaxed))
    }
}

/// Waveform similarity overlap-add. Each 20 ms output block advances the
/// input by 10–60 ms, independent of the best matching splice point.
pub struct Tempo<S> {
    source: S,
    control: Arc<Playback>,
    generation: u64,
    input: Vec<f32>,
    output: Vec<f32>,
    tail: Vec<f32>,
    index: usize,
    frames: u64,
    hundredths: usize,
}

impl<S: Source> Tempo<S> {
    pub fn new(source: S, control: Arc<Playback>) -> Self {
        Self { source, control, generation: 0, input: Vec::new(), output: Vec::new(), tail: Vec::new(), index: 0, frames: 0, hundredths: 0 }
    }

    fn refill(&mut self) -> bool {
        let generation = self.control.generation.load(Ordering::Relaxed);
        if self.generation != generation {
            self.input.clear();
            self.output.clear();
            self.tail.clear();
            self.index = 0;
            self.hundredths = 0;
            self.generation = generation;
        }
        let channels = self.channels().get() as usize;
        let rate = self.sample_rate().get() as usize;
        let hop = (rate / 50).clamp(1, 3840);
        let speed = self.control.speed().0 as usize;
        let overlap = if speed == 100 { 0 } else { hop / 2 };
        let advance = hop * speed + self.hundredths;
        let needed = (hop + 2 * overlap).max(advance.div_ceil(100)) * channels;
        self.input.extend(self.source.by_ref().take(needed.saturating_sub(self.input.len())));
        let available = self.input.len() / channels;
        if available == 0 {
            return false;
        }
        let count = hop.min((available * 100 - self.hundredths).div_ceil(speed));
        let search = overlap.min(available.saturating_sub(count + overlap));
        // Match on a sparse set of frames to keep the audio callback short.
        // Use the same offset and crossfade for every channel.
        let mut offset = 0;
        if search > 0 && self.tail.len() == overlap * channels {
            let mut best = f32::INFINITY;
            for start in 0..=search {
                let mut error = 0.0;
                for frame in (0..overlap).step_by((overlap / 32).max(1)) {
                    for channel in 0..channels {
                        let i = frame * channels + channel;
                        let delta = self.input[start * channels + i] - self.tail[i];
                        error += delta * delta;
                    }
                }
                if error < best {
                    best = error;
                    offset = start;
                }
            }
        }
        self.output.clear();
        let block = &self.input[offset * channels..available * channels];
        self.output.extend(block.iter().copied().cycle().take(count * channels));
        for (i, (out, prev)) in self.output.iter_mut().zip(&self.tail).enumerate() {
            let weight = i / channels;
            *out = prev + (*out - prev) * (weight as f32 / (self.tail.len() / channels) as f32);
        }
        self.tail.clear();
        if block.len() >= (count + overlap) * channels {
            self.tail.extend_from_slice(&block[count * channels..(count + overlap) * channels]);
        }
        let consumed = available.min(advance / 100);
        self.input.drain(..consumed * channels);
        self.hundredths = advance % 100;
        self.frames += consumed as u64;
        self.index = 0;
        true
    }
}

impl<S: Source> Iterator for Tempo<S> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let sought = self.generation != self.control.generation.load(Ordering::Relaxed)
            && self.index.is_multiple_of(self.channels().get() as usize);
        if (sought || self.index == self.output.len()) && !self.refill() {
            return None;
        }
        let sample = self.output[self.index];
        self.index += 1;
        if self.index == self.output.len() {
            let micros = self.frames * 1_000_000 / u64::from(self.sample_rate().get());
            self.control.micros.store(micros, Ordering::Relaxed);
        }
        Some(sample)
    }
}

impl<S: Source> Source for Tempo<S> {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        self.source.channels()
    }

    fn sample_rate(&self) -> SampleRate {
        self.source.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.source.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.source.try_seek(pos)?;
        self.input.clear();
        self.output.clear();
        self.tail.clear();
        self.index = 0;
        self.hundredths = 0;
        self.frames = (pos.as_secs_f64() * f64::from(self.sample_rate().get())).round() as u64;
        self.control.micros.store(pos.as_micros() as u64, Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;

    fn source(channels: u16, samples: Vec<f32>) -> Tempo<SamplesBuffer> {
        let file = SamplesBuffer::new(channels.try_into().unwrap(), 44_100.try_into().unwrap(), samples);
        Tempo::new(file, Arc::default())
    }

    #[test]
    fn all_speeds_keep_the_pitch_channels_and_duration_in_step() {
        let data: Vec<f32> = (0..44_100).flat_map(|i| [0.25, if i % 147 < 70 { 0.5 } else { -0.5 }]).collect();
        for speed in Speed::ALL {
            let file = source(2, data.clone());
            file.control.set_speed(speed);
            let samples: Vec<_> = file.collect();
            assert_eq!(samples.len(), (44_100.0 / speed.factor()).ceil() as usize * 2);
            if speed == Speed::default() {
                assert_eq!(samples, data);
            }
            assert!(samples.chunks_exact(2).all(|s| s[0] == 0.25));
            let changes = samples[1..].windows(3).step_by(2).filter(|s| s[0] < 0.0 && s[2] >= 0.0).count();
            assert!((changes as f64 * speed.factor() - 300.0).abs() < 5.0);
        }
    }

    #[test]
    fn speed_changes_and_seeks_use_the_original_files_timeline() {
        let mut file = source(1, [vec![0.25; 22_050], vec![0.5; 22_050]].concat());
        assert_eq!(file.by_ref().take(8_820).count(), 8_820);
        file.control.set_speed(Speed::ALL[5]);
        assert_eq!(file.by_ref().take(4_410).count(), 4_410);
        assert_eq!(file.control.position(), Duration::from_millis(400));
        file.try_seek(Duration::from_millis(750)).unwrap();
        assert_eq!(file.control.position(), Duration::from_millis(750));
        assert_eq!(file.next(), Some(0.5));
        assert_eq!(file.count() + 1, 5_513);
    }
}
