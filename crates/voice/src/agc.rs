//! Automatic gain control for the microphone, like Discord's (on in its Voice Isolation
//! profile, off in Studio).
//!
//! A quiet microphone is raised toward a steady speech level before noise suppression,
//! which otherwise mistakes soft speech for noise and turns it down further. The gain only
//! adapts while you speak (a voiced frame well above the background), never attenuates, and a
//! limiter keeps peaks under -1 dBFS. Between words the gain holds, so room noise is not
//! pumped up in the pauses.
use crate::Frame;

/// The speech level (20 ms RMS, dBFS) the gain aims for. Speech ends up within
/// a few dB of what WebRTC's own gain control (AGC2) makes of it.
const TARGET_DB: f32 = -25.0;
/// The most a quiet microphone is raised.
const MAX_GAIN_DB: f32 = 30.0;
/// Gain changes per 20 ms frame of speech: up 10 dB/s, down 30 dB/s; the first second
/// of speech in a call converges at 50 dB/s.
const RISE_DB: f32 = 0.2;
const FALL_DB: f32 = 0.6;
const START_DB: f32 = 1.0;
const START_FRAMES: u32 = 50;
/// A frame counts as speech this far above the background, and never below this level.
const SPEECH_ABOVE_FLOOR_DB: f32 = 10.0;
const QUIETEST_SPEECH_DB: f32 = -65.0;
/// ... and only from the third such frame in a row (60 ms): a vowel lasts, while a ringing
/// key strike or a stretch of noise that happens to look pitched is over by then.
const VOICED_FRAMES: u8 = 3;
/// How fast the background estimate rises again after it dropped (5 dB/s).
const FLOOR_RISE_DB: f32 = 0.1;
/// Limiter ceiling: -1 dBFS.
const PEAK: f32 = 0.891;
/// The limiter looks at 2.5 ms at a time and turns down over the 2.5 ms before a peak.
const BLOCK: usize = 120;
/// ... and lets go again at 40 dB/s (0.1 dB a block): faster is heard as a rattle.
const RELEASE: f32 = 1.0116;

pub(crate) struct Agc {
    gain_db: f32,
    /// The linear gain the last frame ended on, so gain changes ramp instead of stepping.
    applied: f32,
    /// What the limiter takes off that at the end of the last frame (1.0: nothing).
    limit: f32,
    speech_db: Option<f32>,
    floor_db: f32,
    speech_frames: u32,
    /// Frames in a row that looked like a voice.
    voiced_frames: u8,
}

impl Default for Agc {
    fn default() -> Self {
        Self {
            gain_db: 0.0,
            applied: 1.0,
            limit: 1.0,
            speech_db: None,
            floor_db: -60.0,
            speech_frames: 0,
            voiced_frames: 0,
        }
    }
}

impl Agc {
    /// Raises `frame` in place; returns the gain it ended on, in dB.
    pub fn apply(&mut self, frame: &mut Frame) -> f32 {
        let level = crate::activity::level_db(frame);
        self.floor_db = level.min(self.floor_db + FLOOR_RISE_DB);
        let voice = level > QUIETEST_SPEECH_DB && level > self.floor_db + SPEECH_ABOVE_FLOOR_DB && voiced(frame);
        self.voiced_frames = if voice { self.voiced_frames.saturating_add(1) } else { 0 };
        if self.voiced_frames >= VOICED_FRAMES {
            let speech = self.speech_db.map_or(level, |speech| speech + (level - speech) * 0.05);
            self.speech_db = Some(speech);
            let step = if self.speech_frames < START_FRAMES { START_DB } else { RISE_DB };
            self.speech_frames = self.speech_frames.saturating_add(1);
            let wanted = (TARGET_DB - speech).clamp(0.0, MAX_GAIN_DB);
            self.gain_db += (wanted - self.gain_db).clamp(-FALL_DB.max(step), step);
        }
        let start = std::mem::replace(&mut self.applied, 10f32.powf(self.gain_db / 20.0));
        let end = self.applied;
        if start != 1.0 || end != 1.0 {
            let step = (end - start) / frame.len() as f32;
            for (index, sample) in frame.iter_mut().enumerate() {
                *sample *= start + step * index as f32;
            }
        }
        self.limit(frame);
        20.0 * (end * self.limit).log10()
    }

    /// Keeps peaks under [`PEAK`] without a step in the gain, which is heard as a crackle.
    fn limit(&mut self, frame: &mut Frame) {
        let mut most = [1.0f32; 960 / BLOCK];
        for (most, block) in most.iter_mut().zip(frame.as_chunks::<BLOCK>().0) {
            let peak = block.iter().filter(|sample| sample.is_finite()).fold(0.0f32, |peak, sample| peak.max(sample.abs()));
            *most = (PEAK / peak.max(PEAK)).min(1.0);
        }
        if self.limit == 1.0 && most.iter().all(|most| *most == 1.0) {
            return;
        }
        for (index, block) in frame.as_chunks_mut::<BLOCK>().0.iter_mut().enumerate() {
            let next = most.get(index + 1).copied().unwrap_or(1.0);
            let end = (self.limit * RELEASE).min(most[index]).min(next);
            let step = (end - self.limit) / BLOCK as f32;
            for (i, sample) in block.iter_mut().enumerate() {
                // (Clamped: a peak in a frame's first 2.5 ms comes without warning.)
                *sample = (*sample * (self.limit + step * i as f32)).clamp(-PEAK, PEAK);
            }
            self.limit = end;
        }
    }
}

/// Pitched and mostly low, not a burst, as the send gate of Voice Isolation asks of a voice
/// (`settings.rs`). A fan that runs when the call begins or a key strike is as far above
/// the background as speech is, so the level alone can't tell them apart.
fn voiced(frame: &Frame) -> bool {
    let (crest, low, periodic) = crate::settings::voice_features(frame);
    periodic && low > 0.3 && crest < 0.6
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 200 Hz tone with `level_db` RMS.
    fn tone(level_db: f32, offset: usize) -> Frame {
        let amplitude = 10f32.powf(level_db / 20.0) * std::f32::consts::SQRT_2;
        std::array::from_fn(|i| {
            amplitude * (2.0 * std::f32::consts::PI * 200.0 * (offset + i) as f32 / 48_000.0).sin()
        })
    }

    #[test]
    fn quiet_speech_is_raised_to_the_target() {
        let mut agc = Agc::default();
        let mut gain = 0.0;
        // Three seconds of speech at -40 dBFS over a -70 dBFS room.
        for n in 0..150 {
            let mut frame = if n % 10 == 9 { tone(-70.0, n * 960) } else { tone(-40.0, n * 960) };
            gain = agc.apply(&mut frame);
        }
        assert!((gain - 15.0).abs() < 1.0, "raised by about 15 dB: {gain}");
        let mut frame = tone(-40.0, 0);
        agc.apply(&mut frame);
        let level = crate::activity::level_db(&frame);
        assert!((level - TARGET_DB).abs() < 1.5, "speech near the target: {level}");
    }

    #[test]
    fn background_alone_is_not_raised() {
        let mut agc = Agc::default();
        let mut gain = 0.0;
        for n in 0..500 {
            gain = agc.apply(&mut tone(-62.0, n * 960));
        }
        assert!(gain < 1.0, "steady room noise is not speech: {gain}");
    }

    /// Noise with `level_db` RMS (the same every run).
    fn noise(level_db: f32, seed: &mut u32) -> Frame {
        let amplitude = 10f32.powf(level_db / 20.0) * 3f32.sqrt();
        std::array::from_fn(|_| {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            amplitude * ((*seed >> 8) as f32 / 8_388_608.0 - 1.0)
        })
    }

    #[test]
    fn a_fan_running_from_the_first_frame_is_not_raised() {
        let mut agc = Agc::default();
        let mut seed = 1;
        let mut gain = 0.0f32;
        // Ten seconds of a fan at -45 dBFS, there before the call began.
        for _ in 0..500 {
            gain = gain.max(agc.apply(&mut noise(-45.0, &mut seed)));
        }
        assert!(gain < 1.0, "a fan is not speech: {gain}");
    }

    #[test]
    fn a_rumbling_fan_running_from_the_first_frame_is_not_raised() {
        let mut agc = Agc::default();
        let mut seed = 1;
        let mut gain = 0.0f32;
        let mut last = 0.0;
        // The same fan through a low-pass filter (about 400 Hz): mostly low, like a voice.
        for _ in 0..500 {
            let mut frame = noise(-20.0, &mut seed);
            for sample in &mut frame {
                last += 0.05 * (*sample - last);
                *sample = last;
            }
            gain = gain.max(agc.apply(&mut frame));
        }
        assert!(gain < 1.0, "a fan is not speech: {gain}");
    }

    #[test]
    fn key_strikes_that_ring_are_not_raised() {
        let mut agc = Agc::default();
        let mut seed = 1;
        let mut gain = 0.0f32;
        // A strike every 140 ms that leaves the desk ringing at 200 Hz for some 15 ms.
        for n in 0..500 {
            let mut frame = noise(-62.0, &mut seed);
            if n % 7 == 0 {
                for (i, sample) in frame.iter_mut().enumerate() {
                    let t = i as f32 / 48_000.0;
                    *sample += 0.1 * (2.0 * std::f32::consts::PI * 200.0 * t).sin() * (-t / 0.015).exp();
                }
            }
            gain = gain.max(agc.apply(&mut frame));
        }
        assert!(gain < 1.0, "typing is not speech: {gain}");
    }

    #[test]
    fn a_quiet_voice_in_syllables_is_raised() {
        let mut agc = Agc::default();
        let mut seed = 1;
        let mut gain = 0.0;
        // 120 Hz with overtones at about -40 dBFS, 200 ms on and 100 ms off, over a -65 dBFS room.
        for n in 0..300 {
            let mut frame = noise(-65.0, &mut seed);
            if n % 15 < 10 {
                for (i, sample) in frame.iter_mut().enumerate() {
                    let phase = 2.0 * std::f32::consts::PI * 120.0 * (n * 960 + i) as f32 / 48_000.0;
                    *sample += 0.01 * (phase.sin() + 0.6 * (2.0 * phase).sin() + 0.4 * (3.0 * phase).sin() + 0.2 * (5.0 * phase).sin());
                }
            }
            gain = agc.apply(&mut frame);
        }
        assert!((10.0..20.0).contains(&gain), "raised by about 15 dB: {gain}");
    }

    #[test]
    fn key_strikes_in_a_quiet_room_are_not_raised() {
        let mut agc = Agc::default();
        let mut seed = 1;
        let mut gain = 0.0f32;
        // A strike every 140 ms: a burst of noise that has died away after 5 ms.
        for n in 0..500 {
            let mut frame = noise(-62.0, &mut seed);
            if n % 7 == 0 {
                let strike = noise(-10.0, &mut seed);
                for (i, (sample, strike)) in frame.iter_mut().zip(strike).enumerate() {
                    *sample += strike * (-(i as f32) / 96.0).exp();
                }
            }
            gain = gain.max(agc.apply(&mut frame));
        }
        assert!(gain < 1.0, "typing is not speech: {gain}");
    }

    #[test]
    fn loud_speech_is_untouched_and_peaks_are_limited() {
        let mut agc = Agc::default();
        for n in 0..100 {
            let mut frame = tone(-12.0, n * 960);
            let before = frame;
            assert_eq!(agc.apply(&mut frame), 0.0);
            assert_eq!(frame, before);
        }
        // A raised quiet voice followed by a shout: the shout stays under the ceiling.
        let mut agc = Agc::default();
        for n in 0..150 {
            agc.apply(&mut tone(-40.0, n * 960));
        }
        let mut shout = tone(-6.0, 0);
        agc.apply(&mut shout);
        assert!(shout.iter().all(|sample| sample.abs() <= PEAK + 1e-4));
    }

    #[test]
    fn the_limiter_never_steps_the_gain() {
        let mut agc = Agc::default();
        for n in 0..150 {
            agc.apply(&mut tone(-40.0, n * 960));
        }
        // A shout, and the quiet voice again. The gain between two samples is output / input.
        let mut last: Option<f32> = None;
        for n in 150..170 {
            let before = tone(if n < 155 { -14.0 } else { -40.0 }, n * 960);
            let mut after = before;
            agc.apply(&mut after);
            for (before, after) in before.iter().zip(after) {
                assert!(after.abs() <= PEAK);
                // (Not where it is clamped, or too close to zero to tell.)
                if before.abs() < 0.002 || after.abs() > PEAK * 0.98 {
                    last = None;
                    continue;
                }
                let gain = 20.0 * (after / before).log10();
                assert!(last.is_none_or(|last| (gain - last).abs() < 0.3), "{last:?} -> {gain}");
                last = Some(gain);
            }
        }
    }
}
