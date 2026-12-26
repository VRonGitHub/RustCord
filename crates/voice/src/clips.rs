//! Clips: the last moments of your own stream, kept in memory while Clips is on and written
//! to a file when you ask for one.
//!
//! Nothing is encoded for it a second time: it keeps the pictures as they were sent, and the
//! sound of the stream, your microphone and the other people in the call as the packets they
//! came in, which are only mixed when a clip is saved. Somebody who hasn't allowed their voice
//! in Clips is never kept.

use crate::mp4::{Movie, Picture, PACKET, PICTURE_RATE, RATE};
use crate::video_codec::nals;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Discord's voice flags (op 18), as in the voice state's `flags`.
pub const CLIPS_ENABLED: u64 = 1;
pub const ALLOW_VOICE_RECORDING: u64 = 1 << 1;

/// A clip starts at a keyframe, so one is asked for when the last is older than this.
const KEYFRAME_EVERY: Duration = Duration::from_secs(10);
/// The most memory the pictures may take, whatever the length asked for.
const MOST_BYTES: usize = if cfg!(test) { 1024 * 1024 } else { 384 * 1024 * 1024 };
/// Sound that comes this much off its place (in packets) starts afresh there.
const LOOSE: i64 = 6;
const SHORTEST: Duration = Duration::from_secs(1);
/// Opus spends this on a clip's sound (bits per second).
const SOUND_BITS: i32 = 128_000;

/// Whose sound a packet is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Source {
    /// What the stream shares.
    Stream,
    Me,
    User(u64),
}

struct Shot {
    at: Instant,
    data: Arc<[u8]>,
    key: bool,
}

struct Packet {
    at: Instant,
    source: Source,
    opus: Arc<[u8]>,
}

#[derive(Default)]
struct Buffer {
    /// The number of the stream being kept; 0 while there is none.
    streaming: u64,
    streams: u64,
    shots: VecDeque<Shot>,
    bytes: usize,
    /// The picture format of `shots`: a new one starts the clip over.
    sps: Vec<u8>,
    size: (u32, u32),
    sound: VecDeque<Packet>,
    /// People in the call who allow their voice in Clips.
    allowed: HashSet<u64>,
}

/// How many seconds to keep; 0 while Clips is off.
static LENGTH: AtomicU32 = AtomicU32::new(0);
static BUFFER: LazyLock<Mutex<Buffer>> = LazyLock::new(Default::default);

fn buffer() -> MutexGuard<'static, Buffer> {
    BUFFER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A clip that was saved.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub seconds: f64,
    pub width: u32,
    pub height: u32,
    /// The other people heard in it.
    pub people: Vec<u64>,
}

/// Keep the last `seconds` of your streams, or (0) nothing: what was kept is let go at once.
pub fn keep(seconds: u32) {
    LENGTH.store(seconds, Ordering::Release);
    if seconds == 0 {
        buffer().clear();
    }
}

fn length() -> Option<Duration> {
    Some(Duration::from_secs(LENGTH.load(Ordering::Acquire).into())).filter(|d| !d.is_zero())
}

pub(crate) fn on() -> bool {
    length().is_some()
}

/// Whether there is something to save.
pub fn ready() -> bool {
    on() && buffer().shots.len() > 1
}

/// A stream of yours, kept for as long as this lives. Voices are kept only while there is one.
pub(crate) struct Stream(u64);

impl Stream {
    pub fn new() -> Self {
        Self(buffer().begin())
    }

    /// A picture (`size` big) as it's sent. Says whether a keyframe is due.
    pub fn picture(&self, data: &[u8], key: bool, at: Instant, size: (u32, u32)) -> bool {
        let Some(length) = length() else { return false };
        let mut b = buffer();
        b.streaming == self.0 && b.picture(data, key, at, size, length)
    }

    pub fn sound(&self, opus: &[u8], at: Instant) {
        let Some(length) = length() else { return };
        let mut b = buffer();
        if b.streaming == self.0 {
            b.sound(Source::Stream, opus, at, length);
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        buffer().end(self.0);
    }
}

/// A new call: nobody in it has allowed anything yet.
pub(crate) fn new_call() {
    buffer().allowed.clear();
}

/// What Discord says about someone's voice (op 18).
pub(crate) fn flags(user: u64, flags: u64) {
    buffer().set_flags(user, flags);
}

pub(crate) fn left(user: u64) {
    buffer().allowed.remove(&user);
}

/// A packet of your microphone's or of somebody's voice.
pub(crate) fn sound(source: Source, opus: &[u8], at: Instant) {
    let Some(length) = length() else { return };
    buffer().sound(source, opus, at, length);
}

/// Write the last moments to `path`, a new file. Takes as long as writing it does.
pub fn save(path: &Path) -> Result<Saved, String> {
    let length = length().ok_or("Clips is off")?;
    // Only the list is copied while the stream waits; the pictures are shared.
    let clip = buffer().take(Instant::now(), length)?;
    clip.save(path)
}

impl Clip {
    fn save(self, path: &Path) -> Result<Saved, String> {
        let (movie, people) = self.movie()?;
        write_new(path, &movie)?;
        Ok(Saved { seconds: movie.length as f64 / RATE as f64, width: movie.width.into(), height: movie.height.into(), people })
    }
}

fn write_new(path: &Path, movie: &Movie) -> Result<(), String> {
    let file = std::fs::File::create_new(path).map_err(|e| e.to_string())?;
    movie.write(&mut std::io::BufWriter::new(file)).inspect_err(|_| {
        if let Err(e) = std::fs::remove_file(path) {
            log::warn!("clips: the unfinished file couldn't be removed: {e}");
        }
    })
}

fn read(path: &Path) -> Result<Movie, String> {
    let file = std::fs::read(path).map_err(|e| e.to_string())?;
    Movie::read(&file).ok_or_else(|| "This isn't a clip RustCord can edit".into())
}

/// The part of the clip in `from` between two moments (seconds), written to the new file `to`.
pub fn trim(from: &Path, to: &Path, start: f64, end: f64) -> Result<f64, String> {
    let samples = |seconds: f64| (seconds.max(0.0) * RATE as f64) as u64;
    let cut = read(from)?.trim(samples(start), samples(end))?;
    write_new(to, &cut)?;
    Ok(cut.length as f64 / RATE as f64)
}

/// How long a clip is, and its picture `at` a moment: width, height and RGBA.
pub fn still(path: &Path) -> Result<(f64, usize, usize, Vec<u8>), String> {
    use openh264::formats::YUVSource;
    let movie = read(path)?;
    let mut first = Vec::new();
    for nal in [&movie.sps[..], &movie.pps[..]] {
        first.extend_from_slice(&[0, 0, 0, 1]);
        first.extend_from_slice(nal);
    }
    let mut rest = &movie.pictures[0].data[..];
    while let Some((size, after)) = rest.split_at_checked(4) {
        let size = u32::from_be_bytes([size[0], size[1], size[2], size[3]]) as usize;
        let (nal, after) = after.split_at_checked(size).ok_or("The clip's picture is damaged")?;
        first.extend_from_slice(&[0, 0, 0, 1]);
        first.extend_from_slice(nal);
        rest = after;
    }
    let mut decoder = openh264::decoder::Decoder::new().map_err(|e| e.to_string())?;
    let shown = match decoder.decode(&first).map_err(|e| e.to_string())? {
        Some(picture) => {
            let (w, h) = picture.dimensions();
            let mut out = vec![0; w * h * 4];
            picture.write_rgba8(&mut out);
            Some((w, h, out))
        }
        None => None,
    };
    let (w, h, out) = shown.ok_or("The clip's picture can't be read")?;
    Ok((movie.length as f64 / RATE as f64, w, h, out))
}

impl Buffer {
    fn begin(&mut self) -> u64 {
        self.clear();
        self.streams += 1;
        self.streaming = self.streams;
        self.streams
    }

    /// Stream `id` is over. (Moved to another server, a stream ends after the next one began.)
    fn end(&mut self, id: u64) {
        if self.streaming == id {
            self.clear();
            self.streaming = 0;
        }
    }

    fn set_flags(&mut self, user: u64, flags: u64) {
        if flags & ALLOW_VOICE_RECORDING != 0 {
            self.allowed.insert(user);
        } else {
            self.allowed.remove(&user);
            self.sound.retain(|p| p.source != Source::User(user));
        }
    }

    fn clear(&mut self) {
        self.shots = VecDeque::new();
        self.sound = VecDeque::new();
        self.bytes = 0;
        self.sps.clear();
    }

    fn picture(&mut self, data: &[u8], key: bool, at: Instant, size: (u32, u32), length: Duration) -> bool {
        if self.streaming == 0 {
            return false;
        }
        if key && let Some(sps) = nals(data).find(|n| n[0] & 31 == 7) && self.sps != sps {
            // Another size or format can't follow in the same file.
            self.shots.clear();
            self.bytes = 0;
            self.sps = sps.to_vec();
            self.size = size;
        }
        if self.shots.is_empty() && !key {
            return true;
        }
        self.bytes += data.len();
        self.shots.push_back(Shot { at, data: data.into(), key });
        // The oldest run of pictures goes once the clip can start at the next keyframe.
        while let Some(next) = self.shots.iter().skip(1).position(|s| s.key).map(|i| i + 1) {
            if at.saturating_duration_since(self.shots[next].at) < length && self.bytes <= MOST_BYTES {
                break;
            }
            self.bytes -= self.shots.drain(..next).map(|s| s.data.len()).sum::<usize>();
        }
        if self.bytes > MOST_BYTES {
            // No keyframe to go on from: it starts again at the next one, asked for now.
            (self.shots, self.bytes) = (VecDeque::new(), 0);
            return true;
        }
        let first = self.shots[0].at;
        while self.sound.front().is_some_and(|p| p.at + Duration::from_millis(200) < first) {
            self.sound.pop_front();
        }
        self.shots.iter().rev().find(|s| s.key).is_none_or(|s| at.saturating_duration_since(s.at) >= KEYFRAME_EVERY)
    }

    fn sound(&mut self, source: Source, opus: &[u8], at: Instant, length: Duration) {
        if self.streaming == 0 || matches!(source, Source::User(user) if !self.allowed.contains(&user)) {
            return;
        }
        self.sound.push_back(Packet { at, source, opus: opus.into() });
        // (A stream whose picture stands still sends none for a while.)
        while self.sound.front().is_some_and(|p| p.at + length + 2 * KEYFRAME_EVERY < at) {
            self.sound.pop_front();
        }
    }

    fn take(&self, now: Instant, length: Duration) -> Result<Clip, String> {
        let nothing = "Nothing to clip yet: clips are made while you're streaming";
        let first = self.shots.front().ok_or(nothing)?.at;
        let start = now.checked_sub(length).map_or(first, |s| s.max(first));
        if now.saturating_duration_since(start) < SHORTEST {
            return Err(nothing.into());
        }
        let key = self.shots.iter().rposition(|s| s.key && s.at <= start).unwrap_or(0);
        Ok(Clip {
            size: self.size,
            start,
            end: now,
            shots: self.shots.iter().skip(key).map(|s| (s.at, s.data.clone(), s.key)).collect(),
            sound: self.sound.iter().filter(|p| p.at + Duration::from_millis(100) >= start).map(|p| (p.at, p.source, p.opus.clone())).collect(),
        })
    }
}

/// What a clip is made of.
struct Clip {
    size: (u32, u32),
    start: Instant,
    end: Instant,
    shots: Vec<(Instant, Arc<[u8]>, bool)>,
    sound: Vec<(Instant, Source, Arc<[u8]>)>,
}

fn ticks(from: Instant, to: Instant, rate: u64) -> u64 {
    (to.saturating_duration_since(from).as_nanos() * u128::from(rate) / 1_000_000_000) as u64
}

impl Clip {
    fn movie(&self) -> Result<(Movie, Vec<u64>), String> {
        let first = &self.shots.first().ok_or("There is no picture to save yet")?.1;
        let set = |kind: u8| nals(first).find(|n| n[0] & 31 == kind).map(<[u8]>::to_vec).ok_or("The stream's picture can't be saved");
        let (sps, pps) = (set(7)?, set(8)?);
        let (width, height) = (self.size.0 as u16, self.size.1 as u16);
        let begun = self.shots[0].0;
        let mut pictures = Vec::with_capacity(self.shots.len());
        for (i, (at, data, key)) in self.shots.iter().enumerate() {
            // (Counted from the first picture each time, so that rounding doesn't add up.)
            let next = self.shots.get(i + 1).map_or(self.end, |n| n.0);
            let ticks = (ticks(begun, next, PICTURE_RATE) - ticks(begun, *at, PICTURE_RATE)).max(1) as u32;
            let mut sample = Vec::with_capacity(data.len());
            // Parameter sets are in the index, and delimiters have no place in a file.
            for nal in nals(data).filter(|n| !matches!(n[0] & 31, 7..=9)) {
                sample.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                sample.extend_from_slice(nal);
            }
            pictures.push(Picture { data: sample.into(), ticks, key: *key });
        }
        let length = ticks(self.start, self.end, RATE);
        let (sound, pre_skip, people) = self.mix(length)?;
        let movie = Movie { width, height, sps, pps, pictures, picture_skip: ticks(begun, self.start, PICTURE_RATE), sound, sound_skip: pre_skip.into(), pre_skip, length };
        Ok((movie, people))
    }

    /// Every source's packets decoded in their places, added up and encoded as one track.
    fn mix(&self, length: u64) -> Result<(Vec<Arc<[u8]>>, u16, Vec<u64>), String> {
        use opus2::{Application, Bitrate, Channels, Decoder, Encoder};
        if self.sound.is_empty() {
            return Ok(Default::default());
        }
        let failed = |e: opus2::Error| e.to_string();
        let mut encoder = Encoder::new(RATE as u32, Channels::Stereo, Application::Audio).map_err(failed)?;
        encoder.set_bitrate(Bitrate::Bits(SOUND_BITS)).map_err(failed)?;
        let pre_skip = encoder.get_lookahead().map_err(failed)? as u16;
        let slots = (length + u64::from(pre_skip)).div_ceil(PACKET) as usize;
        let mut places: Vec<Vec<usize>> = vec![Vec::new(); slots];
        let mut next: HashMap<Source, i64> = HashMap::new();
        for (i, (at, source, _)) in self.sound.iter().enumerate() {
            let came = ticks(self.start, *at, RATE) as i64 / PACKET as i64;
            // Packets come unevenly but belong 20 ms apart; a longer gap was a silence.
            let place = next.get(source).copied().filter(|n| (came - n).abs() <= LOOSE).unwrap_or(came);
            next.insert(*source, place + 1);
            if let Some(slot) = places.get_mut(place as usize) {
                slot.push(i);
            }
        }
        let mut decoders: HashMap<Source, Decoder> = HashMap::new();
        let mut people = BTreeSet::new();
        // One packet can hold up to 120 ms: what's past this slot waits for the next.
        const SPAN: usize = PACKET as usize * 2;
        let (mut mixed, mut decoded, mut encoded) = (vec![0f32; SPAN * 7], vec![0f32; SPAN * 6], [0u8; 1500]);
        let mut out = Vec::with_capacity(slots);
        for slot in places {
            for i in slot {
                let (_, source, opus) = &self.sound[i];
                let decoder = match decoders.entry(*source) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => e.insert(Decoder::new(RATE as u32, Channels::Stereo).map_err(failed)?),
                };
                // (A damaged packet is a moment of silence, as in the call.)
                let Ok(n) = decoder.decode_float(opus, &mut decoded, false) else { continue };
                mixed.iter_mut().zip(&decoded[..n * 2]).for_each(|(m, d)| *m += d);
                if let Source::User(user) = source {
                    people.insert(*user);
                }
            }
            mixed[..SPAN].iter_mut().for_each(|m| *m = m.clamp(-1.0, 1.0));
            let n = encoder.encode_float(&mixed[..SPAN], &mut encoded).map_err(failed)?;
            out.push(Arc::from(&encoded[..n]));
            mixed.copy_within(SPAN.., 0);
            let end = mixed.len() - SPAN;
            mixed[end..].fill(0.0);
        }
        Ok((out, pre_skip, people.into_iter().collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn buffer() -> Buffer {
        let mut b = Buffer::default();
        b.begin();
        b
    }
    /// An access unit that is only as real as its NAL headers.
    fn unit(key: bool, sps: u8) -> Vec<u8> {
        if key { vec![0, 0, 0, 1, 0x67, 66, 0, sps, 0, 0, 0, 1, 0x68, 1, 0, 0, 0, 1, 0x65, 9] } else { vec![0, 0, 0, 1, 0x41, 9] }
    }

    /// An encoder that never makes another keyframe mustn't fill the memory.
    #[test]
    fn its_memory_is_bounded_without_keyframes_too() {
        let (mut b, start) = (buffer(), Instant::now());
        let mut wanted = false;
        for i in 0..40u32 {
            let mut data = unit(i == 0, 30);
            data.resize(100_000, 1);
            wanted = b.picture(&data, i == 0, start + SECOND * i / 10, (4, 2), SECOND * 30);
            assert!(b.bytes <= MOST_BYTES && b.bytes == b.shots.iter().map(|s| s.data.len()).sum::<usize>(), "{i}: {}", b.bytes);
        }
        assert!(wanted && b.shots.is_empty());
        assert!(!b.picture(&unit(true, 30), true, start + SECOND * 5, (4, 2), SECOND * 30) && b.shots.len() == 1);
    }

    #[test]
    fn it_keeps_the_length_asked_for_from_a_keyframe() {
        let (mut b, start) = (buffer(), Instant::now());
        for i in 0..60u32 {
            b.picture(&unit(i % 5 == 0, 30), i % 5 == 0, start + SECOND * i, (4, 2), SECOND * 12);
            b.sound(Source::Me, &[1], start + SECOND * i, SECOND * 12);
        }
        // Second 59 less 12 is 47: the keyframe before it is second 45's.
        assert!(b.shots[0].key && b.shots[0].at == start + SECOND * 45);
        assert_eq!(b.bytes, b.shots.iter().map(|s| s.data.len()).sum::<usize>());
        assert_eq!(b.sound[0].at, start + SECOND * 45);
        let clip = b.take(start + SECOND * 59, SECOND * 12).unwrap();
        assert_eq!((clip.start, clip.shots.len()), (start + SECOND * 47, 15));
    }

    #[test]
    fn a_keyframe_is_due_every_ten_seconds() {
        let (mut b, start) = (buffer(), Instant::now());
        assert!(b.picture(&unit(false, 30), false, start, (4, 2), SECOND * 30), "nothing can start here");
        assert!(b.shots.is_empty());
        assert!(!b.picture(&unit(true, 30), true, start, (4, 2), SECOND * 30));
        assert!(!b.picture(&unit(false, 30), false, start + SECOND * 9, (4, 2), SECOND * 30));
        assert!(b.picture(&unit(false, 30), false, start + SECOND * 10, (4, 2), SECOND * 30));
    }

    #[test]
    fn a_new_picture_size_starts_over() {
        let (mut b, start) = (buffer(), Instant::now());
        for (i, sps) in [30, 30, 40].into_iter().enumerate() {
            b.picture(&unit(true, sps), true, start + SECOND * i as u32, (4, 2), SECOND * 30);
        }
        assert_eq!((b.shots.len(), b.bytes), (1, 20));
    }

    #[test]
    fn only_voices_that_allow_it_are_kept_and_only_while_streaming() {
        let (mut b, now) = (buffer(), Instant::now());
        b.allowed.insert(7);
        for source in [Source::User(7), Source::User(8), Source::Me, Source::Stream] {
            b.sound(source, &[1], now, SECOND);
        }
        assert_eq!(b.sound.iter().map(|p| p.source).collect::<Vec<_>>(), [Source::User(7), Source::Me, Source::Stream]);
        b.end(b.streaming);
        b.sound(Source::Me, &[1], now, SECOND);
        b.picture(&unit(true, 30), true, now, (4, 2), SECOND);
        assert!(b.sound.is_empty() && b.shots.is_empty());
    }

    #[test]
    fn a_stream_that_ends_late_leaves_the_next_one_alone() {
        let (mut b, now) = (Buffer::default(), Instant::now());
        let old = b.begin();
        let new = b.begin();
        b.picture(&unit(true, 30), true, now, (4, 2), SECOND);
        b.end(old);
        assert_eq!((b.streaming, b.shots.len()), (new, 1));
        b.end(new);
        assert_eq!((b.streaming, b.shots.len()), (0, 0));
    }

    /// The whole way: a voice taken back is gone, and the file made has its picture, its length and its sound in place.
    #[test]
    fn a_saved_clip_can_be_read_shown_and_trimmed() {
        use openh264::encoder::{Encoder, EncoderConfig, FrameType};
        use openh264::formats::YUVBuffer;
        let dir = std::env::temp_dir().join(format!("rustcord-clips-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, short) = (dir.join("clip.mp4"), dir.join("short.mp4"));

        let begun = Instant::now().checked_sub(Duration::from_secs(4)).unwrap();
        let (mut b, length) = (buffer(), SECOND * 3);
        b.set_flags(7, ALLOW_VOICE_RECORDING);
        b.set_flags(8, ALLOW_VOICE_RECORDING);
        b.set_flags(9, CLIPS_ENABLED);
        let mut h264 = Encoder::with_api_config(openh264::OpenH264API::from_source(), EncoderConfig::new()).unwrap();
        for i in 0..80u32 {
            if i % 20 == 0 {
                h264.force_intra_frame();
            }
            let mut yuv = vec![(i * 3) as u8; 320 * 180];
            yuv.resize(320 * 180 * 3 / 2, 128);
            let made = h264.encode(&YUVBuffer::from_vec(yuv, 320, 180)).unwrap();
            let key = matches!(made.frame_type(), FrameType::IDR);
            b.picture(&made.to_vec(), key, begun + Duration::from_millis(50) * i, (320, 180), length);
        }
        let mut opus = opus2::Encoder::new(48_000, opus2::Channels::Stereo, opus2::Application::Audio).unwrap();
        let tone: Vec<f32> = (0..960).flat_map(|i| [(i as f32 * 0.0576).sin() * 0.3; 2]).collect();
        for i in 0..200u32 {
            let packet = opus.encode_vec_float(&tone, 1500).unwrap();
            for user in [7, 8, 9] {
                b.sound(Source::User(user), &packet, begun + Duration::from_millis(20) * i, length);
            }
        }
        b.set_flags(8, 0);
        let saved = b.take(Instant::now(), length).unwrap().save(&file).unwrap();
        assert_eq!((saved.width, saved.height, &saved.people[..]), (320, 180, &[7][..]));
        assert!((2.99..3.01).contains(&saved.seconds), "{}", saved.seconds);
        assert!(b.take(Instant::now(), length).unwrap().save(&file).is_err(), "never over another file");
        let (seconds, w, h, rgba) = still(&file).unwrap();
        assert!((seconds - saved.seconds).abs() < 0.01 && (w, h, rgba.len()) == (320, 180, 320 * 180 * 4));
        assert!((0.99..1.01).contains(&trim(&file, &short, 1.0, 2.0).unwrap()));
        let cut = read(&short).unwrap();
        assert!(cut.pictures.len() >= 20 && cut.pictures.len() <= 41 && cut.sound.len() >= 50, "{} {}", cut.pictures.len(), cut.sound.len());
        // Heard where it was: the tone is in the middle of the cut, from the one voice left.
        let mut decoder = opus2::Decoder::new(48_000, opus2::Channels::Stereo).unwrap();
        let mut heard = vec![0f32; 960 * 2];
        for packet in &cut.sound[..30] {
            assert_eq!(decoder.decode_float(packet, &mut heard, false).unwrap(), 960);
        }
        let loud = heard.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((0.2..0.5).contains(&loud), "{loud}");
        if let Some(copy) = std::env::var_os("RUSTCORD_TEST_CLIP") {
            std::fs::copy(&file, std::path::Path::new(&copy).join("clip.mp4")).unwrap();
            std::fs::copy(&short, std::path::Path::new(&copy).join("short.mp4")).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
