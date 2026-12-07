//! Decode Ogg Opus files to 48 kHz PCM: Discord's voice messages and many
//! soundboard sounds come this way, and rodio's decoders have no Opus. Ogg
//! pages are parsed here (no checksum check: the file comes over TLS from
//! Discord's CDN) and the packets go through the same libopus the calls use.

use opus2::{Channels, Decoder};
use std::time::Duration;

/// Longest sound [`decode_ogg_opus`] decodes (Discord caps soundboard sounds at 5.2 s).
const MAX_SECONDS: usize = 30;

/// Frames decoded and thrown away before a seek's target, so the decoder has settled (80 ms).
const PRE_ROLL: u64 = 3840;

/// An Ogg Opus file as interleaved 48 kHz f32 samples, decoded as they're read
/// (a voice message runs to minutes: all of it at once would be far too big).
pub struct OggOpus {
    packets: Vec<Vec<u8>>,
    next: usize,
    decoder: Decoder,
    channels: usize,
    pre_skip: u64,
    gain: f32,
    /// Frames in the whole file, the pre-skip included.
    frames: u64,
    buf: Vec<f32>,
    pos: usize,
    len: usize,
    /// Samples still to drop (the pre-skip, or a seek's pre-roll).
    skip: u64,
}

impl OggOpus {
    /// None if this isn't an Ogg Opus file RustCord can play (one or two channels).
    pub fn open(bytes: &[u8]) -> Option<Self> {
        let mut packets = ogg_packets(bytes)?;
        let head = packets.first()?;
        if head.len() < 19 || &head[..8] != b"OpusHead" || !packets.get(1)?.starts_with(b"OpusTags") {
            return None;
        }
        let (layout, channels) = match head[9] {
            1 => (Channels::Mono, 1usize),
            2 => (Channels::Stereo, 2usize),
            _ => return None,
        };
        let pre_skip = u64::from(u16::from_le_bytes([head[10], head[11]]));
        let gain_db = i16::from_le_bytes([head[16], head[17]]) as f32 / 256.0;
        packets.drain(..2);
        packets.retain(|p| !p.is_empty() && frames_in(p) > 0);
        let frames = packets.iter().map(|p| frames_in(p)).sum();
        let decoder = Decoder::new(48_000, layout).ok()?;
        Some(Self { packets, next: 0, decoder, channels, pre_skip, gain: 10f32.powf(gain_db / 20.0), frames, buf: vec![0.0; 5760 * channels], pos: 0, len: 0, skip: pre_skip * channels as u64 })
    }

    pub fn channels(&self) -> u16 {
        self.channels as u16
    }

    pub fn duration(&self) -> Duration {
        Duration::from_micros(self.frames.saturating_sub(self.pre_skip) * 1_000_000 / 48_000)
    }

    /// Carry on from `to`.
    pub fn seek(&mut self, to: Duration) -> Result<(), opus2::Error> {
        let target = ((to.as_micros() * 48_000 / 1_000_000) as u64).saturating_add(self.pre_skip);
        let from = target.saturating_sub(PRE_ROLL);
        let (mut next, mut start) = (0, 0);
        while let Some(n) = self.packets.get(next).map(|p| frames_in(p)) {
            if start + n > from {
                break;
            }
            start += n;
            next += 1;
        }
        self.decoder.reset_state()?;
        self.next = next;
        (self.pos, self.len) = (0, 0);
        self.skip = target.saturating_sub(start) * self.channels as u64;
        Ok(())
    }
}

impl Iterator for OggOpus {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        loop {
            if self.pos < self.len {
                self.pos += 1;
                if self.skip > 0 {
                    self.skip -= 1;
                    continue;
                }
                return Some(self.buf[self.pos - 1] * self.gain);
            }
            let packet = self.packets.get(self.next)?;
            self.next += 1;
            // A broken packet ends the sound there.
            let frames = self.decoder.decode_float(packet, &mut self.buf, false).ok()?;
            (self.pos, self.len) = (0, frames * self.channels);
        }
    }
}

fn frames_in(packet: &[u8]) -> u64 {
    opus2::packet::get_nb_samples(packet, 48_000).map_or(0, |n| n as u64)
}

/// `(channels, interleaved 48 kHz f32 samples)` of a short sound, or None as [`OggOpus::open`].
pub fn decode_ogg_opus(bytes: &[u8]) -> Option<(u16, Vec<f32>)> {
    let stream = OggOpus::open(bytes)?;
    let channels = stream.channels();
    Some((channels, stream.take(MAX_SECONDS * 48_000 * usize::from(channels)).collect()))
}

/// The packets of the first logical stream in an Ogg file.
fn ogg_packets(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut packets = Vec::new();
    let mut current = Vec::new();
    let mut pos = 0usize;
    let mut serial: Option<u32> = None;
    while pos + 27 <= bytes.len() {
        if &bytes[pos..pos + 4] != b"OggS" {
            return if packets.is_empty() { None } else { Some(packets) };
        }
        let page_serial = u32::from_le_bytes(bytes[pos + 14..pos + 18].try_into().ok()?);
        let segments = bytes[pos + 26] as usize;
        let table = pos + 27;
        let mut data = table + segments;
        if data > bytes.len() {
            break;
        }
        let ours = *serial.get_or_insert(page_serial) == page_serial;
        for i in 0..segments {
            let len = bytes[table + i] as usize;
            let end = (data + len).min(bytes.len());
            if ours {
                current.extend_from_slice(&bytes[data..end]);
                if len < 255 {
                    packets.push(std::mem::take(&mut current));
                }
            }
            data = end;
        }
        pos = data;
    }
    (!packets.is_empty()).then_some(packets)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One Ogg page holding `packets` (each under 255 bytes).
    fn page(serial: u32, seq: u32, packets: &[&[u8]]) -> Vec<u8> {
        let mut p = b"OggS".to_vec();
        p.push(0);
        p.push(if seq == 0 { 2 } else { 0 });
        p.extend_from_slice(&0u64.to_le_bytes());
        p.extend_from_slice(&serial.to_le_bytes());
        p.extend_from_slice(&seq.to_le_bytes());
        p.extend_from_slice(&0u32.to_le_bytes());
        p.push(packets.len() as u8);
        for pk in packets {
            p.push(pk.len() as u8);
        }
        for pk in packets {
            p.extend_from_slice(pk);
        }
        p
    }

    /// A mono file of `frames` 20 ms packets, silent for the first half and a tone after.
    fn half_silent(frames: usize) -> Vec<u8> {
        let mut enc = opus2::Encoder::new(48_000, Channels::Mono, opus2::Application::Audio).unwrap();
        let mut head = b"OpusHead".to_vec();
        head.extend_from_slice(&[1, 1]);
        head.extend_from_slice(&312u16.to_le_bytes());
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&[0, 0, 0]);
        let mut file = page(7, 0, &[&head]);
        file.extend(page(7, 1, &[b"OpusTags\0\0\0\0\0\0\0\0"]));
        for f in 0..frames {
            let loud = if f < frames / 2 { 0.0 } else { 0.5 };
            let pcm: Vec<f32> = (0..960).map(|i| ((f * 960 + i) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * loud).collect();
            let mut packet = vec![0u8; 250];
            let n = enc.encode_float(&pcm, &mut packet).unwrap();
            file.extend(page(7, f as u32 + 2, &[&packet[..n]]));
        }
        file
    }

    #[test]
    fn plays_long_files_in_full_and_seeks() {
        // 40 s: a voice message is longer than a soundboard sound may be.
        let file = half_silent(2000);
        let mut stream = OggOpus::open(&file).expect("opens");
        assert_eq!(stream.channels(), 1);
        assert_eq!(stream.duration(), Duration::from_micros((2000 * 960 - 312) * 1_000_000 / 48_000));
        assert_eq!(stream.by_ref().count(), 2000 * 960 - 312);
        stream.seek(Duration::from_secs(30)).unwrap();
        assert!(stream.by_ref().take(960).any(|s| s.abs() > 0.2), "in the tone");
        stream.seek(Duration::from_secs(10)).unwrap();
        assert!(stream.by_ref().take(960).all(|s| s.abs() < 0.05), "back in the silence");
        stream.seek(Duration::from_secs(30)).unwrap();
        assert_eq!(stream.by_ref().count(), 2000 * 960 - 312 - 30 * 48_000);
        stream.seek(Duration::from_secs(99)).unwrap();
        assert_eq!(stream.next(), None);
    }

    #[test]
    fn decodes_an_encoded_ogg_opus_stream() {
        // 100 ms of a 440 Hz tone, encoded with the same libopus.
        let mut enc = opus2::Encoder::new(48_000, Channels::Mono, opus2::Application::Audio).unwrap();
        let mut head = b"OpusHead".to_vec();
        head.extend_from_slice(&[1, 1]);
        head.extend_from_slice(&312u16.to_le_bytes());
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes());
        head.push(0);
        let mut file = page(7, 0, &[&head]);
        file.extend(page(7, 1, &[b"OpusTags\0\0\0\0\0\0\0\0"]));
        let mut seq = 2;
        for f in 0..5 {
            let pcm: Vec<f32> = (0..960).map(|i| ((f * 960 + i) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5).collect();
            let mut packet = vec![0u8; 250];
            let n = enc.encode_float(&pcm, &mut packet).unwrap();
            packet.truncate(n);
            file.extend(page(7, seq, &[&packet]));
            seq += 1;
        }
        let (channels, pcm) = decode_ogg_opus(&file).expect("decodes");
        assert_eq!(channels, 1);
        assert_eq!(pcm.len(), 5 * 960 - 312);
        assert!(pcm.iter().any(|s| s.abs() > 0.2), "the tone survives");
        assert!(decode_ogg_opus(b"ID3\x03 not ogg").is_none());
    }
}
