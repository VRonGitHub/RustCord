//! Inline audio attachment player (one track at a time, like Discord), and Discord's own
//! sounds: the call cues (mute, deafen, join, leave…) and the message sound.

mod output;

use std::sync::Mutex;
use rodio::source::SeekError;
use rodio::{ChannelCount, Decoder, Player as Sink, SampleRate, Source};
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn is_audio(filename: &str, content_type: Option<&str>) -> bool {
    if content_type.is_some_and(|c| c.starts_with("audio/")) {
        return true;
    }
    let f = filename.to_ascii_lowercase();
    [".mp3", ".wav", ".ogg", ".flac", ".m4a", ".aac"].iter().any(|e| f.ends_with(e))
}

/// Decode audio bytes. A damaged file can make the decoder panic (an MP3 cut off
/// right after its first frame does), which would close RustCord here.
fn decode(bytes: Arc<[u8]>) -> Result<Contained<Decoder<Cursor<Arc<[u8]>>>>, String> {
    crate::net_images::survive_panic("sound", || {
        let source = decoder(bytes)?;
        // (It panics here too, over a rate of 0.)
        match source.sample_rate() {
            rate if rate > MAX_RATE => Err(format!("{rate} samples a second")),
            _ => Ok(Contained::new(source)),
        }
    })
}

/// More samples a second than any sound has. (rodio divides a second by them.)
const MAX_RATE: SampleRate = SampleRate::new(768_000).expect("not 0");

/// Symphonia can't always sniff a bare MP3 (no ID3 tag, which
/// is how Discord serves soundboard sounds), so retry with format hints.
/// always pass byte length + seekable so duration + seeking work on MP3s
fn decoder(bytes: Arc<[u8]>) -> Result<Decoder<Cursor<Arc<[u8]>>>, String> {
    if bytes.is_empty() {
        return Err("empty audio file".into());
    }

    let len = bytes.len() as u64;
    let mut last_err = String::new();

    // prefer the builder path so we always have byte_len + seekable.
    for hint in [None, Some("mp3"), Some("ogg"), Some("wav"), Some("flac"), Some("m4a"), Some("aac")] {
        let mut builder = Decoder::builder()
            .with_data(Cursor::new(bytes.clone()))
            .with_byte_len(len)
            .with_seekable(true);

        if let Some(h) = hint {
            builder = builder.with_hint(h);
        }

        match builder.build() {
            Ok(d) => return Ok(d),
            Err(e) => last_err = e.to_string(),
        }
    }

    // last resort (should almost never hit)
    Decoder::new(Cursor::new(bytes)).map_err(|e| {
        if last_err.is_empty() {
            e.to_string()
        } else {
            format!("{e} (also tried hints: {last_err})")
        }
    })
}

/// A file ready to play. Ogg Opus (Discord's voice messages and some soundboard
/// sounds) goes through the calls' libopus, as rodio has no Opus; everything
/// else through rodio.
fn open(bytes: Arc<[u8]>) -> Result<Box<dyn Source + Send>, String> {
    match voice::OggOpus::new(&bytes) {
        Some(stream) => Ok(Box::new(OpusSource::new(stream))),
        None => decode(bytes).map(|d| Box::new(d) as Box<dyn Source + Send>),
    }
}

/// A file played over and over, read anew each time round. (rodio's own loop
/// keeps every sample of it: 80 MB for a song of four minutes.)
struct Loop {
    bytes: Arc<[u8]>,
    now: Box<dyn Source + Send>,
}

impl Iterator for Loop {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if let Some(sample) = self.now.next() {
            return Some(sample);
        }
        self.now = open(self.bytes.clone()).ok()?;
        self.now.next()
    }
}

impl Source for Loop {
    fn current_span_len(&self) -> Option<usize> {
        self.now.current_span_len()
    }

    fn channels(&self) -> ChannelCount {
        self.now.channels()
    }

    fn sample_rate(&self) -> SampleRate {
        self.now.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// A sound that ends where its decoder panics. It plays on the audio thread,
/// which the panic would end, and every new one after it, as the sound stays in
/// the mixer: RustCord's sounds would be gone until it is started again.
struct Contained<S> {
    source: S,
    broken: bool,
}

impl<S> Contained<S> {
    fn new(source: S) -> Self {
        Self { source, broken: false }
    }

    /// What `read` gives; nothing once the decoder has panicked.
    fn read<T>(&mut self, read: impl FnOnce(&mut S) -> Option<T>) -> Option<T> {
        if self.broken {
            return None;
        }
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(&mut self.source))).unwrap_or_else(|_| {
            self.broken = true;
            log::warn!("audio: the decoder crashed in the middle of a sound, which ends there");
            None
        })
    }

    /// What the decoder says about its sound, which can change on the way;
    /// `otherwise` where it panics over that.
    fn ask<T>(&self, about: impl FnOnce(&S) -> T, otherwise: T) -> T {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| about(&self.source))).unwrap_or(otherwise)
    }
}

impl<S: Source> Iterator for Contained<S> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        self.read(S::next)
    }
}

impl<S: Source> Source for Contained<S> {
    fn current_span_len(&self) -> Option<usize> {
        if self.broken {
            Some(0)
        } else {
            self.source.current_span_len()
        }
    }

    fn channels(&self) -> ChannelCount {
        self.ask(S::channels, ChannelCount::MIN)
    }

    fn sample_rate(&self) -> SampleRate {
        self.ask(S::sample_rate, MAX_RATE).min(MAX_RATE)
    }

    fn total_duration(&self) -> Option<Duration> {
        self.source.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.read(|source| Some(source.try_seek(pos))).unwrap_or(Err(SeekError::NotSupported { underlying_source: "a damaged sound" }))
    }
}

/// An Ogg Opus file, decoded a packet at a time as it plays.
struct OpusSource {
    stream: voice::OggOpus,
    channels: ChannelCount,
    /// The decoded packet being played, and the next sample of it.
    samples: Vec<f32>,
    at: usize,
}

impl OpusSource {
    fn new(stream: voice::OggOpus) -> Self {
        let channels = ChannelCount::new(stream.channels()).expect("Ogg Opus has one or two channels");
        Self { stream, channels, samples: Vec::new(), at: 0 }
    }
}

impl Iterator for OpusSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.at == self.samples.len() {
            self.at = 0;
            if !self.stream.decode_next(&mut self.samples) {
                return None;
            }
        }
        self.at += 1;
        Some(self.samples[self.at - 1])
    }
}

impl Source for OpusSource {
    /// One span to the end: the channels and rate never change.
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> SampleRate {
        const RATE: SampleRate = SampleRate::new(voice::OPUS_RATE).expect("48 kHz");
        RATE
    }

    fn total_duration(&self) -> Option<Duration> {
        Some(self.stream.duration())
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.stream.seek(pos);
        self.samples.clear();
        self.at = 0;
        Ok(())
    }
}

/// A voice message's `waveform` (base64 loudness bytes) as `bars` heights from 0 to 1, the
/// way Discord draws it: each bar is the average of its stretch, and a waveform with fewer
/// values than bars leaves the last bars empty.
pub fn waveform_bars(waveform: &str, bars: usize) -> Vec<f32> {
    use base64::Engine;
    let levels = base64::engine::general_purpose::STANDARD.decode(waveform).unwrap_or_default();
    if levels.len() <= bars {
        let mut heights: Vec<f32> = levels.iter().map(|&l| f32::from(l) / 255.0).collect();
        heights.resize(bars, 0.0);
        return heights;
    }
    let per_bar = levels.len() as f64 / bars as f64;
    let mut from = 0;
    (1..=bars)
        .map(|i| {
            let to = ((i as f64 * per_bar).round() as usize).min(levels.len());
            let stretch = &levels[from..to];
            from = to;
            stretch.iter().map(|&l| f32::from(l)).sum::<f32>() / (stretch.len().max(1) as f32 * 255.0)
        })
        .collect()
}

pub struct Playing {
    pub url: String,
    sink: Sink,
    position: Arc<Mutex<Position>>,
    pub duration: Option<Duration>,
}

// Player::try_seek waits for the device callback, which may have stopped.
// Pass just the latest request to the decoder instead, even while paused.
#[derive(Default)]
struct Position {
    at: Duration,
    seek: Option<Duration>,
}

impl Playing {
    fn position(&self) -> Duration {
        let pos = self.position.lock().unwrap_or_else(|e| e.into_inner());
        pos.seek.unwrap_or(pos.at)
    }
}

/// The speakers are let go this long after the last sound stopped: an open
/// output keeps an audio thread mixing silence for as long as it is open.
const OUTPUT_IDLE: Duration = Duration::from_secs(30);
/// Downloaded audio files kept, in all (besides the one playing).
const CACHE_BYTES: usize = 32 << 20;

#[derive(Default)]
pub struct AudioPlayer {
    output: Option<output::Output>,
    /// Sounds started and left to play out (cues, the soundboard): kept to
    /// know when the output falls quiet.
    effects: Vec<(Option<u64>, Sink)>,
    /// Since when nothing has played (see [`OUTPUT_IDLE`]).
    quiet_since: Option<Instant>,
    /// A track that sat paused when the speakers were closed: (url, where it
    /// was, its length). It shows there and plays on from there.
    parked: Option<(String, Duration, Option<Duration>)>,
    pub current: Option<Playing>,
    /// Downloaded files by URL.
    pub cache: HashMap<String, Arc<[u8]>>,
    /// URL RustCord is downloading in order to play it.
    pub waiting_for: Option<String>,
    /// Where to begin a track whose waveform was clicked before it was playing.
    pub start_at: Option<(String, f32)>,
    /// The volume and mute a player opens with: the last ones set in any
    /// player (Discord web's `MediaPlayerVolume`, kept in prefs).
    pub remembered: MediaVolume,
    /// Each player's own volume and mute by URL, taken from `remembered` when
    /// the player is first shown. As on Discord, muting one of several files
    /// leaves the others as they were. (Filled while drawing, hence the cell.)
    players: std::cell::RefCell<HashMap<String, MediaVolume>>,
    /// Discord's own sounds by their name in Discord's client ("user_join"…),
    /// downloaded from Discord once and kept in the cache folder.
    cue_sounds: HashMap<&'static str, Arc<[u8]>>,
    /// The looping call sound (outgoing "calling" or incoming "ringing").
    ring: Option<(Ring, Sink)>,
}

/// A call sound that goes on until it is told to stop.
#[derive(Clone)]
pub struct Ring {
    pub cue: Cue,
    /// A file of your own in its place.
    pub own: Option<Arc<[u8]>>,
}

impl PartialEq for Ring {
    fn eq(&self, other: &Self) -> bool {
        self.cue == other.cue
            && match (&self.own, &other.own) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            }
    }
}

/// Whether RustCord can play a file, and why not.
pub fn playable(bytes: Arc<[u8]>) -> Result<(), String> {
    open(bytes).map(drop)
}

/// Whose effect a message sound of your own is: nobody's (no account is 0).
const OWN_SOUND: u64 = 0;
/// And a spoken line's (no account is 1 either).
const SPOKEN: u64 = 1;

/// The sounds Discord's client plays, when it plays them. They are Discord's own files,
/// fetched from Discord (`discord.com/assets`) once and cached; they are not part of
/// RustCord, and nothing else stands in for them: until a file has arrived, that cue is
/// silent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cue {
    Mute,
    Unmute,
    Deafen,
    Undeafen,
    /// You joined a call (Discord plays the same sound as for someone else joining).
    Join,
    /// You left (or lost) the call: Discord's "disconnect".
    Leave,
    /// Push to Talk's key went down / up while you're unmuted in a call.
    PttStart,
    PttStop,
    /// Someone else joined the call you're in.
    UserJoin,
    UserLeave,
    /// You were moved to another voice channel.
    UserMoved,
    /// Someone in your call (or you) went live / stopped.
    StreamStarted,
    StreamEnded,
    /// A viewer joined / left the stream you're in.
    StreamUserJoined,
    StreamUserLeft,
    /// Looping: you're calling someone who hasn't answered yet.
    Calling,
    /// Looping: someone is calling you.
    Ringing,
    /// A DM or a mention arrived: Discord's default "message1".
    Message,
}

impl Cue {
    pub const ALL: [Cue; 17] = [
        Cue::Mute,
        Cue::Unmute,
        Cue::Deafen,
        Cue::Undeafen,
        Cue::Join,
        Cue::Leave,
        Cue::PttStart,
        Cue::PttStop,
        Cue::UserJoin,
        Cue::UserLeave,
        Cue::UserMoved,
        Cue::StreamStarted,
        Cue::StreamEnded,
        Cue::StreamUserJoined,
        Cue::StreamUserLeft,
        Cue::Calling,
        Cue::Ringing,
    ];

    /// The voice cues above and the default message sound.
    pub const FILES: [Cue; 18] = {
        let mut files = [Cue::Message; 18];
        let mut i = 0;
        while i < Cue::ALL.len() {
            files[i] = Cue::ALL[i];
            i += 1;
        }
        files
    };

    /// Discord's sound for this cue: its name in Discord's client and its file under
    /// `discord.com/assets` (read from Discord web's bundle, 2026-11-15).
    fn asset(self) -> (&'static str, &'static str) {
        match self {
            Cue::Mute => ("mute", "2d3b4ba32c34c862"),
            Cue::Unmute => ("unmute", "e74c4a06134a20e4"),
            Cue::Deafen => ("deafen", "529ff198eac567af"),
            Cue::Undeafen => ("undeafen", "b150f03c89944403"),
            Cue::Join | Cue::UserJoin => ("user_join", "b135ff6c8e091b43"),
            Cue::Leave => ("disconnect", "dd0911025fe00b2e"),
            // (Read from Discord web's bundle, 2026-12-18.)
            Cue::PttStart => ("ptt_start", "f5c8ec31889c5317"),
            Cue::PttStop => ("ptt_stop", "34b5969be3a063ba"),
            Cue::UserLeave => ("user_leave", "7b9a183742515fc2"),
            Cue::UserMoved => ("user_moved", "4003230e4086b680"),
            Cue::StreamStarted => ("stream_started", "abe52a3c92953edb"),
            Cue::StreamEnded => ("stream_ended", "cbff07b5a83e0321"),
            Cue::StreamUserJoined => ("stream_user_joined", "3d2af2764581bb2e"),
            Cue::StreamUserLeft => ("stream_user_left", "24ae9dc0184bd570"),
            Cue::Calling => ("call_calling", "5146737af413d88e"),
            Cue::Ringing => ("call_ringing", "c2a7111bb44b8da0"),
            Cue::Message => ("message1", "3ed22d14f3c30bc4"),
        }
    }

    pub fn url(self) -> String {
        format!("https://discord.com/assets/{}.mp3", self.asset().1)
    }

    /// How loud Discord plays it at `output` (the output volume, 1.0 = 100 %):
    /// the ringing loops at the output volume, every other sound at 0.4 of it,
    /// never above full volume (web bundle: `useSound` and message notifications
    /// play at 0.4, `Sound` sets `min(outputVolume / 100 * volume, 1)`).
    pub fn gain(self, output: f32) -> f32 {
        let base = match self {
            Cue::Calling | Cue::Ringing => 1.0,
            _ => 0.4,
        };
        (output * base).clamp(0.0, 1.0)
    }

    /// Discord's name for the sound ("mute", "user_join"…): the key it's switched off by.
    pub fn name(self) -> &'static str {
        self.asset().0
    }

    /// What Discord's sound list calls it.
    pub fn label(self) -> &'static str {
        crate::i18n::tr(match self {
            Cue::Mute => "Mute",
            Cue::Unmute => "Unmute",
            Cue::Deafen => "Deafen",
            Cue::Undeafen => "Undeafen",
            Cue::Join | Cue::UserJoin => "User Join",
            Cue::Leave => "Voice Disconnected",
            Cue::PttStart => "PTT Activate",
            Cue::PttStop => "PTT Deactivate",
            Cue::UserLeave => "User Leave",
            Cue::UserMoved => "User Moved",
            Cue::StreamStarted => "Stream Started",
            Cue::StreamEnded => "Stream Stopped",
            Cue::StreamUserJoined => "Viewer Join",
            Cue::StreamUserLeft => "Viewer Leave",
            Cue::Calling => "Outgoing Ring",
            Cue::Ringing => "Incoming Ring",
            Cue::Message => "Message",
        })
    }

    // Both message sounds share the same volume control.
    fn sounds() -> impl Iterator<Item = (&'static str, String)> {
        Cue::FILES.into_iter().map(|c| (c.name(), c.url()))
            .chain(std::iter::once(("message3", "https://discord.com/assets/4f53c2f31ea0cdd8.mp3".to_owned())))
    }

    pub fn from_url(url: &str) -> Option<&'static str> {
        Self::sounds().find(|(_, u)| u == url).map(|(name, _)| name)
    }
}

fn sound_file(name: &str) -> Option<std::path::PathBuf> {
    crate::paths::cache_dir().map(|d| d.join("sounds").join(format!("{name}.mp3")))
}

/// A media player's volume: where its slider is (0 to 1) and whether it's
/// muted. Discord web plays it at slider^2.8 of full volume (its
/// perceptual curve, `w` in its bundle), so the slider's middle is quiet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MediaVolume {
    pub level: f32,
    pub muted: bool,
}

impl Default for MediaVolume {
    fn default() -> Self {
        MediaVolume { level: 1.0, muted: false }
    }
}

/// Discord's slider-to-volume curve: slider^2.8.
pub fn amplitude(level: f32) -> f32 {
    let p = level.clamp(0.0, 1.0);
    if p <= 0.0 {
        0.0
    } else {
        p.powf(2.8)
    }
}

impl MediaVolume {
    /// What the sound is multiplied by.
    pub fn gain(self) -> f32 {
        if self.muted {
            0.0
        } else {
            amplitude(self.level)
        }
    }

    /// Silent: muted, or the slider at the bottom (Discord's crossed-out speaker).
    pub fn silent(self) -> bool {
        self.muted || self.level <= 0.0
    }
}

pub struct TrackState {
    pub playing: bool,
    pub loading: bool,
    pub position: Duration,
    pub duration: Option<Duration>,
}

impl AudioPlayer {
    /// A player whose files open at `remembered`.
    pub fn with_volume(remembered: MediaVolume) -> Self {
        AudioPlayer { remembered, ..Default::default() }
    }

    pub fn state(&self, url: &str) -> TrackState {
        let loading = self.waiting_for.as_deref() == Some(url);
        match self.current.as_ref().filter(|p| p.url == url) {
            Some(p) if !p.sink.empty() => TrackState {
                playing: !p.sink.is_paused(),
                loading,
                position: p.position(),
                duration: p.duration,
            },
            Some(p) => TrackState { playing: false, loading, position: Duration::ZERO, duration: p.duration },
            None => match self.parked.as_ref().filter(|(u, _, _)| u == url) {
                Some(&(_, position, duration)) => TrackState { playing: false, loading, position, duration },
                None => TrackState { playing: false, loading, position: Duration::ZERO, duration: None },
            },
        }
    }

    pub fn is_playing(&self) -> bool {
        self.current.as_ref().is_some_and(|p| !p.sink.empty() && !p.sink.is_paused())
    }

    /// Start playing `url` from bytes. Errors are human-readable.
    pub fn start(&mut self, url: &str, bytes: Arc<[u8]>) -> Result<(), String> {
        self.waiting_for = None;
        if let Some(old) = self.current.take() {
            old.sink.stop();
        }

        let output = self.open_output();

        let source = open(bytes).map_err(|e| crate::i18n::trf("Can't play this file: {e}", &[("e", &e)]))?;
        let duration = source.total_duration();

        let sink = Sink::connect_new(&output);
        sink.set_volume(self.volume(url).gain());
        let seek = self.parked.take().filter(|(u, _, _)| u == url).map(|(_, at, _)| at);
        let position = Arc::new(Mutex::new(Position { at: Duration::ZERO, seek }));
        let read = position.clone();
        sink.append(source.track_position().periodic_access(Duration::from_millis(5), move |source| {
            let seek = read.lock().unwrap_or_else(|e| e.into_inner()).seek.take();
            if let Some(at) = seek {
                let _ = source.try_seek(at);
            }
            read.lock().unwrap_or_else(|e| e.into_inner()).at = source.get_pos();
        }));
        sink.play();

        self.current = Some(Playing {
            url: url.to_string(),
            sink,
            position,
            duration,
        });
        if let Some((_, fraction)) = self.start_at.take().filter(|(u, _)| u == url) {
            self.seek(url, fraction);
        }
        // The track switched from may have been the one over budget.
        self.trim_cache(None);
        Ok(())
    }

    /// Only hand over the video decoder once the speakers are ready.
    pub fn video_sink(&mut self) -> Option<Sink> {
        let output = self.output.get_or_insert_with(output::Output::default);
        output.refresh();
        if !output.available() {
            return None;
        }
        let sink = Sink::connect_new(&output.mixer);
        sink.pause();
        Some(sink)
    }

    /// Remember a downloaded audio file. Only the last few are kept: each
    /// is the whole file, and they used to pile up for the whole session.
    pub fn remember(&mut self, url: String, bytes: Arc<[u8]>) {
        let new = url.clone();
        self.cache.insert(url, bytes);
        self.trim_cache(Some(&new));
    }

    /// Over three files or [`CACHE_BYTES`]: keep only the one playing (or
    /// parked) and `new` (about to play, however big).
    fn trim_cache(&mut self, new: Option<&str>) {
        let kept: usize = self.cache.values().map(|b| b.len()).sum();
        if self.cache.len() <= 3 && kept <= CACHE_BYTES {
            return;
        }
        let playing = self.current.as_ref().map(|p| p.url.as_str()).or(self.parked.as_ref().map(|(u, _, _)| u.as_str()));
        let keep = |u: &str| Some(u) == playing || Some(u) == new;
        self.cache.retain(|u, _| keep(u));
    }

    /// Play/pause. Returns `Some(url)` if the bytes still need downloading.
    pub fn toggle(&mut self, url: &str) -> Result<Option<String>, String> {
        if let Some(p) = self.current.as_ref().filter(|p| p.url == url && !p.sink.empty()) {
            if p.sink.is_paused() {
                p.sink.play();
            } else {
                p.sink.pause();
            }
            return Ok(None);
        }
        match self.cache.get(url).cloned() {
            Some(bytes) => self.start(url, bytes).map(|_| None),
            None => {
                self.waiting_for = Some(url.to_string());
                Ok(Some(url.to_string()))
            }
        }
    }

    pub fn seek(&mut self, url: &str, fraction: f32) {
        let fraction = fraction.clamp(0.0, 1.0);
        // Parked (the speakers closed while it sat paused): it moves there
        // and stays paused, as a paused track does.
        if let Some((_, at, Some(d))) = self.parked.as_mut().filter(|(u, _, _)| u == url) {
            *at = d.mul_f32(fraction);
            return;
        }

        // track already ended: the sink is empty and seeking it does nothing, so start it again first (same as pressing play on a finished track)
        let ended = self.current.as_ref().is_some_and(|p| p.url == url && p.sink.empty());
        if ended {
            if let Some(bytes) = self.cache.get(url).cloned() {
                let _ = self.start(url, bytes);
            }
        }

        if let Some(p) = self.current.as_ref().filter(|p| p.url == url) {
            if let Some(d) = p.duration {
                p.position.lock().unwrap_or_else(|e| e.into_inner()).seek = Some(d.mul_f32(fraction));
            }
        }
    }

    /// The volume of the player for `url`.
    pub fn volume(&self, url: &str) -> MediaVolume {
        let mut players = self.players.borrow_mut();
        if let Some(v) = players.get(url) {
            return *v;
        }
        // (Kept for the last few hundred players only; the ones on screen
        // start again from the remembered volume.)
        if players.len() >= 256 {
            players.clear();
        }
        players.insert(url.to_string(), self.remembered);
        self.remembered
    }

    /// Changing the mixer explicitly overrides individual players, including
    /// those drawn earlier in the chat and the track currently playing.
    pub fn mix_media(&mut self, level: f32) {
        self.players.get_mut().clear();
        let level = level.clamp(0.0, 1.0);
        self.remembered = MediaVolume {
            level: if level > 0.0 { level } else { self.remembered.level },
            muted: level <= 0.0,
        };
        if let Some(p) = &self.current {
            p.sink.set_volume(self.remembered.gain());
        }
    }

    /// Mute or unmute the player for `url` (only that one).
    pub fn toggle_mute(&mut self, url: &str) {
        let mut v = self.volume(url);
        v.muted = !v.silent();
        // Unmuted at the bottom of the slider: back up, or nothing would play.
        if !v.muted && v.level <= 0.0 {
            v.level = if self.remembered.level > 0.0 { self.remembered.level } else { 1.0 };
        }
        self.set_player_volume(url, v);
    }

    /// The slider of the player for `url` moved to `level`: moving it
    /// unmutes, as on Discord.
    pub fn set_level(&mut self, url: &str, level: f32) {
        self.set_player_volume(url, MediaVolume { level: level.clamp(0.0, 1.0), muted: false });
    }

    fn set_player_volume(&mut self, url: &str, v: MediaVolume) {
        // The next player opens like this one (a slider pulled to the bottom
        // is remembered as muted, keeping the last real volume).
        self.remembered = MediaVolume { level: if v.level > 0.0 { v.level } else { self.remembered.level }, muted: v.silent() };
        self.players.get_mut().insert(url.to_string(), v);
        if let Some(p) = self.current.as_ref().filter(|p| p.url == url) {
            p.sink.set_volume(v.gain());
        }
    }

    /// Play a soundboard sound (fire and forget; several may overlap).
    pub fn play_effect(&mut self, bytes: Arc<[u8]>, volume: f32) {
        self.play_user_effect(bytes, volume, None);
    }

    /// Keep a soundboard sound's sender so muting them stops it immediately.
    pub fn play_user_effect(&mut self, bytes: Arc<[u8]>, volume: f32, user: Option<u64>) -> Option<Duration> {
        let output = self.open_output();
        match open(bytes.clone()) {
            Ok(source) => {
                let sink = Sink::connect_new(&output);
                sink.set_volume(volume.clamp(0.0, 2.0));
                let duration = source.total_duration().unwrap_or(Duration::from_secs(2));
                sink.append(source);
                self.effects.push((user, sink));
                Some(duration)
            }
            Err(e) => {
                let magic: String = bytes.iter().take(12).map(|b| if b.is_ascii_graphic() { *b as char } else { '.' }).collect();
                log::warn!("soundboard: can't decode the sound ({} bytes, starts {magic:?}): {e}", bytes.len());
                None
            }
        }
    }

    /// Stop only this person's soundboard effects, preserving cues and other users.
    pub fn stop_user_effects(&mut self, user: u64) {
        self.effects.retain(|(sender, sink)| {
            if *sender == Some(user) {
                sink.stop();
                false
            } else {
                true
            }
        });
    }

    /// Load Discord's cached sounds; returns the URLs of those still to download.
    pub fn load_cues(&mut self) -> Vec<String> {
        let mut missing = Vec::new();
        for (name, url) in Cue::sounds() {
            if self.cue_sounds.contains_key(name) {
                continue;
            }
            match sound_file(name).and_then(|p| std::fs::read(p).ok()).filter(|b| b.len() > 256) {
                Some(bytes) => {
                    self.cue_sounds.insert(name, Arc::from(bytes));
                }
                None if !missing.contains(&url) => missing.push(url),
                None => {}
            }
        }
        missing
    }

    /// A sound arrived from Discord: use it from now on and keep it on disk.
    pub fn cue_downloaded(&mut self, name: &'static str, bytes: Arc<[u8]>) {
        if decode(bytes.clone()).is_err() {
            log::warn!("voice cue: Discord's {} sound didn't decode; it stays silent", name);
            return;
        }
        if let Some(path) = sound_file(name) {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, &bytes[..]);
        }
        self.cue_sounds.insert(name, bytes);
    }

    /// The mixer sounds go through, opening the speakers in the background
    /// if they aren't open yet. Never waits for the sound server: a cue that
    /// arrives before the device is ready simply starts once it opens.
    fn open_output(&mut self) -> rodio::mixer::Mixer {
        let output = self.output.get_or_insert_with(output::Output::default);
        output.refresh();
        output.mixer.clone()
    }

    /// Play one of Discord's sounds on the system's default speakers. Independent of the
    /// call's own audio, so a deafen cue is heard even though the call just went silent.
    /// Silent until Discord's file has been downloaded.
    /// `volume`: the output volume (1.0 = 100 %).
    pub fn cue(&mut self, cue: Cue, volume: f32) {
        self.play_cue(cue.name(), cue.gain(volume));
    }

    pub fn message(&mut self, reading: bool, volume: f32) {
        self.play_cue(if reading { "message3" } else { Cue::Message.name() }, Cue::Message.gain(volume));
    }

    fn play_cue(&mut self, name: &str, volume: f32) {
        if volume <= 0.0 {
            return;
        }
        let Some(decoder) = self.cue_sounds.get(name).cloned().and_then(|bytes| decode(bytes).ok()) else { return };
        let output = self.open_output();
        let sink = Sink::connect_new(&output);
        sink.set_volume(volume);
        sink.append(decoder);
        self.effects.push((None, sink));
    }

    /// A message sound of your own: its first ten seconds, in place of the
    /// one still playing. `volume`: as it should be heard.
    pub fn own_sound(&mut self, bytes: Arc<[u8]>, volume: f32) {
        if volume <= 0.0 {
            return;
        }
        let Ok(source) = open(bytes) else { return };
        let output = self.open_output();
        let sink = Sink::connect_new(&output);
        sink.set_volume(volume);
        sink.append(source.take_duration(Duration::from_secs(10)));
        if let Some(i) = self.effects.iter().position(|(user, _)| *user == Some(OWN_SOUND)) {
            self.effects.remove(i).1.stop();
        }
        self.effects.push((Some(OWN_SOUND), sink));
    }

    /// A spoken line, after the ones still being said: left out when enough of
    /// them wait already.
    pub fn say(&mut self, wav: Arc<[u8]>, volume: f32) {
        let volume = volume.clamp(0.0, 2.0);
        let Ok(source) = open(wav) else { return };
        if let Some((_, sink)) = self.effects.iter().find(|(user, sink)| *user == Some(SPOKEN) && !sink.empty()) {
            sink.set_volume(volume);
            if sink.len() <= crate::narrator::WAITING {
                sink.append(source);
            }
            return;
        }
        let output = self.open_output();
        let sink = Sink::connect_new(&output);
        sink.set_volume(volume);
        sink.append(source);
        self.effects.push((Some(SPOKEN), sink));
    }

    /// The looping call sound that should be playing now (`None`: silence). Cheap to call
    /// every frame; a sound that hasn't been downloaded yet starts once it has.
    pub fn set_ring(&mut self, ring: Option<Ring>, volume: f32) {
        if let Some((now, sink)) = self.ring.as_ref().filter(|(now, _)| Some(now) == ring.as_ref()) {
            // Still ringing: follow a volume change.
            let gain = now.cue.gain(volume);
            if sink.volume() != gain {
                sink.set_volume(gain);
            }
            return;
        }
        if let Some((_, sink)) = self.ring.take() {
            sink.stop();
        }
        let Some(ring) = ring else { return };
        let Some(bytes) = ring.own.clone().or_else(|| self.cue_sounds.get(ring.cue.asset().0).cloned()) else { return };
        let Ok(now) = open(bytes.clone()) else { return };
        let output = self.open_output();
        let sink = Sink::connect_new(&output);
        sink.set_volume(ring.cue.gain(volume));
        sink.append(Loop { bytes, now });
        self.ring = Some((ring, sink));
    }

    /// Whether a call sound goes on.
    pub fn rings(&self) -> bool {
        self.ring.is_some()
    }

    /// Close the speakers once nothing has played for [`OUTPUT_IDLE`]
    /// (`others`: something else plays through them, a video's sound, or a
    /// call is on and its sounds come often). The next sound opens them
    /// again. A track left paused is parked: it still shows where it was,
    /// and plays on from there. Returns how long until it should be looked
    /// at again.
    pub fn release_idle_output(&mut self, others: bool) -> Option<Duration> {
        self.effects.retain(|(_, s)| !s.empty());
        let playing = self.current.as_ref().is_some_and(|p| !p.sink.empty() && !p.sink.is_paused());
        let output = self.output.as_mut()?;
        // A cue queued before the speakers opened only counts while they are
        // open; otherwise it must not keep a soundless output alive for good.
        let busy = others || playing || self.ring.is_some()
            || (output.available() && !self.effects.is_empty()) || self.waiting_for.is_some();
        if busy {
            self.quiet_since = None;
            return Some(output.refresh());
        }
        let quiet = self.quiet_since.get_or_insert_with(Instant::now).elapsed();
        if quiet < OUTPUT_IDLE {
            return Some(OUTPUT_IDLE - quiet);
        }
        if let Some(p) = self.current.take_if(|p| !p.sink.empty()) {
            // Paused: parked here, and played on from here (see `start`).
            let at = p.position();
            self.parked = Some((p.url, at, p.duration));
        }
        self.effects.clear();
        self.output = None;
        self.quiet_since = None;
        log::info!("audio: quiet for {} s, speakers closed", OUTPUT_IDLE.as_secs());
        None
    }
}

/// The longest a sound sent through the mic can be: Discord's soundboard
/// sounds are at most 5.2 s.
const MIC_SOUND_MAX_SECONDS: u32 = 10;

/// A soundboard file made ready for the call's microphone (the MicSoundboard
/// plugin): decoded whole, mono, 48 kHz, `gain` applied. Runs before the
/// sound plays, off the audio threads, so the audio worker only adds it.
pub fn mic_sound(bytes: Arc<[u8]>, gain: f32) -> Result<Vec<f32>, String> {
    let mut source = open(bytes)?;
    let (channels, rate) = (source.channels(), source.sample_rate());
    let most = (MIC_SOUND_MAX_SECONDS * rate.get()) as usize * usize::from(channels.get());
    let mut samples = Vec::new();
    // Sample by sample, one span at a time: a file whose format changes part
    // way (rare) is cut there.
    let mut left = source.current_span_len();
    while samples.len() < most {
        if left == Some(0) {
            if source.channels() != channels || source.sample_rate() != rate {
                break;
            }
            left = source.current_span_len().filter(|n| *n > 0);
        }
        let Some(sample) = source.next() else { break };
        samples.push(sample);
        if let Some(n) = left.as_mut() {
            *n = n.saturating_sub(1);
        }
    }
    Ok(to_mono_48k(&samples, usize::from(channels.get()), rate.get(), gain))
}

/// Interleaved samples (`channels` to a frame, `rate` frames a second) as
/// mono 48 kHz times `gain`: the channels averaged, the rate changed by
/// linear interpolation. Samples that aren't numbers become silence.
pub fn to_mono_48k(samples: &[f32], channels: usize, rate: u32, gain: f32) -> Vec<f32> {
    let channels = channels.max(1);
    let mono: Vec<f32> = samples.chunks_exact(channels).map(|frame| frame.iter().map(|s| if s.is_finite() { *s } else { 0.0 }).sum::<f32>() / channels as f32 * gain).collect();
    let target = voice::OPUS_RATE;
    if rate == target || rate == 0 || mono.len() < 2 {
        return mono;
    }
    // Where each output sample falls in the input, in input samples.
    let step = f64::from(rate) / f64::from(target);
    let len = ((mono.len() - 1) as f64 / step) as usize + 1;
    (0..len)
        .map(|i| {
            let at = i as f64 * step;
            let first = at as usize;
            let next = mono.get(first + 1).copied().unwrap_or(mono[first]);
            mono[first] + (next - mono[first]) * (at - first as f64) as f32
        })
        .collect()
}

pub fn fmt_time(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soundboard_mute_stops_only_the_selected_users_effects() {
        let (mixer, _source) = rodio::mixer::mixer(ChannelCount::new(2).unwrap(), SampleRate::new(48_000).unwrap());
        let mut audio = AudioPlayer::default();
        for user in [Some(7), Some(8), None, Some(7)] {
            audio.effects.push((user, Sink::connect_new(&mixer)));
        }
        audio.stop_user_effects(7);
        assert_eq!(audio.effects.iter().map(|(user, _)| *user).collect::<Vec<_>>(), [Some(8), None]);
    }

    #[test]
    fn a_damaged_file_cant_be_played_and_nothing_else_happens() {
        // An MP3 with nothing but the frame that describes it.
        let mut mp3 = vec![0xff, 0xfb, 0x90, 0x00];
        mp3.resize(4 + 32, 0);
        mp3.extend(b"Info");
        mp3.resize(417, 0);
        assert!(playable(mp3.into()).is_err());

        // And a WAV file with a rate no sound has.
        let wav = |rate: u32| {
            let mut file = b"RIFF\x34\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
            file.extend(rate.to_le_bytes());
            file.extend(rate.wrapping_mul(2).to_le_bytes());
            file.extend(b"\x02\0\x10\0data\x10\0\0\0");
            file.extend([1; 16]);
            playable(file.into())
        };
        assert_eq!(wav(48_000), Ok(()));
        assert!(wav(0).is_err() && wav(4_000_000_000).is_err());
    }

    #[test]
    fn a_sound_that_breaks_in_the_middle_ends_alone() {
        struct Breaks(u32);
        impl Iterator for Breaks {
            type Item = f32;
            fn next(&mut self) -> Option<f32> {
                self.0 += 1;
                assert!(self.0 <= 100, "(meant to panic)");
                Some(0.25)
            }
        }
        impl Source for Breaks {
            fn current_span_len(&self) -> Option<usize> {
                None
            }
            fn channels(&self) -> ChannelCount {
                ChannelCount::new(2).unwrap()
            }
            fn sample_rate(&self) -> SampleRate {
                assert!(self.0 <= 100, "(meant to panic)");
                SampleRate::new(48_000).unwrap()
            }
            fn total_duration(&self) -> Option<Duration> {
                None
            }
        }
        let mut broken = Contained::new(Breaks(100));
        assert_eq!((broken.next(), broken.next(), broken.current_span_len()), (None, None, Some(0)));
        assert_eq!(broken.sample_rate(), MAX_RATE);

        let (channels, rate) = (Breaks(0).channels(), Breaks(0).sample_rate());
        let (mixer, heard) = rodio::mixer::mixer(channels, rate);
        mixer.add(Contained::new(Breaks(0)));
        mixer.add(rodio::buffer::SamplesBuffer::new(channels, rate, vec![0.5; 300]));
        let heard: Vec<f32> = heard.collect();
        assert_eq!(heard.len(), 300);
        assert!(heard[..100].iter().all(|s| *s == 0.75) && heard[100..].iter().all(|s| *s == 0.5));
    }

    #[test]
    fn a_waveform_is_drawn_with_as_many_bars_as_fit() {
        // base64 of [0, 255, 51, 102]
        assert_eq!(waveform_bars("AP8zZg==", 4), [0.0, 1.0, 0.2, 0.4]);
        assert_eq!(waveform_bars("AP8zZg==", 2), [0.5, 0.3], "the average of each stretch");
        assert_eq!(waveform_bars("AP8zZg==", 3), [0.0, 0.6, 0.4], "stretches split where Discord splits them");
        assert_eq!(waveform_bars("AP8zZg==", 6), [0.0, 1.0, 0.2, 0.4, 0.0, 0.0], "a short waveform ends early");
        assert_eq!(waveform_bars("not base64!", 3), [0.0; 3]);
        assert_eq!(waveform_bars("", 3), [0.0; 3]);
    }

    #[test]
    fn sounds_play_as_loud_as_in_discord() {
        // Notification and voice sounds at 0.4 of the output volume, the ringing at all of it.
        assert_eq!(Cue::Message.gain(1.0), 0.4);
        assert_eq!(Cue::Mute.gain(0.5), 0.2);
        assert_eq!(Cue::Ringing.gain(1.0), 1.0);
        // An output volume above 100 % never plays them above full volume.
        assert_eq!(Cue::UserJoin.gain(2.0), 0.8);
        assert_eq!(Cue::Calling.gain(2.0), 1.0);
        assert_eq!(Cue::Leave.gain(0.0), 0.0);
    }

    #[test]
    fn every_sound_is_one_of_discords_files() {
        for cue in Cue::FILES {
            let hash = cue.asset().1;
            assert!(hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()), "{cue:?}");
            assert!(cue.url().starts_with("https://discord.com/assets/") && cue.url().ends_with(".mp3"));
            assert_eq!(Cue::from_url(&cue.url()), Some(cue.name()));
        }
        assert_eq!(Cue::FILES[..Cue::ALL.len()], Cue::ALL);
        assert_eq!(Cue::from_url(&Cue::Message.url()), Some("message1"));
        assert_eq!(Cue::from_url("https://discord.com/assets/4f53c2f31ea0cdd8.mp3"), Some("message3"));
        assert_eq!(Cue::from_url("https://discord.com/assets/other.mp3"), None);
    }

    /// Equal to within float rounding.
    fn close(got: &[f32], want: &[f32]) -> bool {
        got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-6)
    }

    #[test]
    fn mic_sounds_are_mono_48k_at_their_volume() {
        // Mono at 48 kHz: only the volume changes.
        assert!(close(&to_mono_48k(&[0.5, -0.5, 1.0], 1, 48_000, 0.5), &[0.25, -0.25, 0.5]));
        // Stereo: each frame's channels averaged.
        assert!(close(&to_mono_48k(&[0.2, 0.4, -1.0, 1.0, 0.6, 0.6], 2, 48_000, 1.0), &[0.3, 0.0, 0.6]));
        assert!(close(&to_mono_48k(&[0.2, 0.4, 0.9], 2, 48_000, 1.0), &[0.3]), "a broken last frame is left out");
        // Not numbers: silence.
        assert!(close(&to_mono_48k(&[f32::NAN, 0.5, f32::INFINITY], 1, 48_000, 1.0), &[0.0, 0.5, 0.0]));
        // 24 kHz up to 48: twice as many samples, the new ones half way between.
        assert!(close(&to_mono_48k(&[0.0, 1.0, 0.0], 1, 24_000, 1.0), &[0.0, 0.5, 1.0, 0.5, 0.0]));
        // 96 kHz down to 48: every other sample.
        assert!(close(&to_mono_48k(&[0.1, 0.2, 0.3, 0.4, 0.5], 1, 96_000, 1.0), &[0.1, 0.3, 0.5]));
        // 44.1 kHz: one second is one second at 48 kHz.
        let second = to_mono_48k(&vec![0.1; 44_100], 1, 44_100, 1.0);
        assert!((second.len() as i64 - 48_000).abs() <= 1, "{}", second.len());
        assert!(second.iter().all(|s| (*s - 0.1).abs() < 1e-6));
        // Stereo 44.1 kHz with a volume.
        let both = to_mono_48k(&[0.4, 0.0].repeat(441), 2, 44_100, 0.5);
        assert!((both.len() as i64 - 480).abs() <= 1 && both.iter().all(|s| (*s - 0.1).abs() < 1e-6));
        assert!(to_mono_48k(&[], 2, 44_100, 1.0).is_empty());
    }

    /// A WAV file in memory: `channels` × `rate` 16-bit samples of `value`.
    fn wav(channels: u16, rate: u32, frames: usize, value: i16) -> Vec<u8> {
        let data = frames * usize::from(channels) * 2;
        let mut w = Vec::with_capacity(44 + data);
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data as u32).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&channels.to_le_bytes());
        w.extend_from_slice(&rate.to_le_bytes());
        w.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        w.extend_from_slice(&(channels * 2).to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(data as u32).to_le_bytes());
        for _ in 0..frames * usize::from(channels) {
            w.extend_from_slice(&value.to_le_bytes());
        }
        w
    }

    #[test]
    fn a_sound_file_is_decoded_for_the_mic() {
        // Half a second of stereo at 44.1 kHz, at half scale.
        let bytes: Arc<[u8]> = Arc::from(wav(2, 44_100, 22_050, 16_384));
        let samples = mic_sound(bytes, 0.5).expect("decodes");
        assert!((samples.len() as i64 - 24_000).abs() <= 1, "{}", samples.len());
        assert!(samples.iter().all(|s| (*s - 0.25).abs() < 1e-3), "volume applied");
        // Longer than ten seconds: cut there.
        let long: Arc<[u8]> = Arc::from(wav(1, 8_000, 8_000 * 12, 100));
        let cut = mic_sound(long, 1.0).expect("decodes").len() as i64;
        assert!((cut - 48_000 * 10).abs() <= 6, "{cut}");
        assert!(mic_sound(Arc::from(&b"not a sound"[..]), 1.0).is_err());
    }

    /// Decoding a 5 s soundboard-sized sound for the mic (stereo 44.1 kHz):
    /// `cargo test -p rustcord --release -- --ignored --nocapture mic_sound_decode_cost`.
    #[test]
    #[ignore]
    fn mic_sound_decode_cost() {
        let bytes: Arc<[u8]> = Arc::from(wav(2, 44_100, 44_100 * 5, 8_000));
        let start = Instant::now();
        let rounds = 20u32;
        for _ in 0..rounds {
            std::hint::black_box(mic_sound(bytes.clone(), 1.0).expect("decodes"));
        }
        println!("mic sound: a 5 s stereo 44.1 kHz WAV decoded in {:?}", start.elapsed() / rounds);
    }

    #[test]
    fn mixer_reaches_existing_players_and_keeps_the_last_audible_level() {
        let mut audio = AudioPlayer::default();
        audio.set_level("one", 0.7);
        audio.toggle_mute("two");
        audio.mix_media(0.4);
        assert_eq!(audio.volume("one"), MediaVolume { level: 0.4, muted: false });
        assert_eq!(audio.volume("two"), audio.volume("three"));
        audio.mix_media(0.0);
        assert_eq!(audio.volume("one"), MediaVolume { level: 0.4, muted: true });
    }

    #[test]
    fn each_player_keeps_its_own_volume() {
        let mut a = AudioPlayer::with_volume(MediaVolume { level: 0.8, muted: false });
        // Muting one of a message's files leaves the others as they were.
        assert!(!a.volume("two.mp3").muted);
        a.toggle_mute("one.mp3");
        assert!(a.volume("one.mp3").muted);
        assert!(!a.volume("two.mp3").muted, "a player already shown keeps its own state");
        a.set_level("two.mp3", 0.5);
        assert!(a.volume("one.mp3").muted);
        assert_eq!(a.volume("two.mp3"), MediaVolume { level: 0.5, muted: false });
        // A player opened next starts where the last change left off.
        assert_eq!(a.volume("three.mp3"), MediaVolume { level: 0.5, muted: false });
        // The slider pulled to the bottom: silent, remembered as muted at the last real level.
        a.set_level("two.mp3", 0.0);
        assert!(a.volume("two.mp3").silent());
        assert_eq!(a.remembered, MediaVolume { level: 0.5, muted: true });
        a.toggle_mute("two.mp3");
        assert_eq!(a.volume("two.mp3"), MediaVolume { level: 0.5, muted: false });
        // Discord's curve: half way up is about 14 % of full volume.
        assert!((MediaVolume { level: 0.5, muted: false }.gain() - 0.1436).abs() < 0.001);
    }
}
