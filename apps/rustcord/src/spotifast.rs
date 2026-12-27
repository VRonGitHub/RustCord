//! Listen Along through Spotifast (https://spotifast.rocks), a Spotify player
//! of its own. Spotify refuses to start a song there for another app, but
//! Spotifast takes commands from this computer: running its program again
//! with one hands it to the copy already open.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long one command may take (it answers in about 0.1 s).
const ANSWER: Duration = Duration::from_secs(4);
/// How long the song may take to start.
const START: Duration = Duration::from_secs(8);
/// How far from their position still counts as together.
const TOGETHER_MS: u64 = 2_500;

/// What Spotifast is playing: `now-playing --raw`.
#[derive(Clone, Debug, PartialEq)]
struct Playing {
    playing: bool,
    /// The title, artists and album.
    song: String,
    position_ms: u64,
    duration_ms: u64,
}

/// Its answer, tab-separated: state, title, artists, album, position,
/// duration, then more that isn't needed here. `None` when nothing plays.
fn parse(line: &str) -> Option<Playing> {
    let mut parts = line.trim_end().splitn(7, '\t');
    let playing = parts.next()? == "playing";
    let song = [parts.next()?, parts.next()?, parts.next()?].join("\t");
    Some(Playing { playing, song, position_ms: parts.next()?.parse().ok()?, duration_ms: parts.next()?.parse().ok()? })
}

/// Whether the song asked for has started, going by what played `before`: it's
/// another one, or the same one from its start again.
fn started(before: Option<&Playing>, now: &Playing) -> bool {
    now.playing && before.is_none_or(|b| b.song != now.song || now.position_ms < b.position_ms)
}

/// Where to move to, in whole seconds, for a song they are `at_ms` into:
/// `None` when it's there already, or their song is over.
fn seek_to(now: &Playing, at_ms: u64) -> Option<u64> {
    (at_ms < now.duration_ms && at_ms.abs_diff(now.position_ms) > TOGETHER_MS).then_some((at_ms + 500) / 1000)
}

/// Spotify's IDs are letters and digits; nothing else becomes a command.
fn is_id(track: &str) -> bool {
    !track.is_empty() && track.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// One command to the Spotifast at `exe`, and its answer.
fn ask(exe: &Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new(exe);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().ok()?;
    let start = Instant::now();
    // (The answer is one short line: it fits the pipe while this waits.)
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if start.elapsed() < ANSWER => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    std::io::read_to_string(child.stdout.take()?).ok()
}

/// Have the Spotifast that's open play `track` from `position_ms`. `false`
/// when none is, or it didn't. Waits for the song to start, so not for the
/// window's thread.
pub fn play(track: &str, position_ms: u64) -> bool {
    let since = Instant::now();
    if !is_id(track) {
        return false;
    }
    let Some(exe) = crate::games::running_path(&["spotifast.exe", "spotifast"]) else { return false };
    let exe = Path::new(&exe);
    let now = || ask(exe, &["now-playing", "--raw"]).and_then(|line| parse(&line));
    let before = now();
    if ask(exe, &["play-uri", &format!("spotify:track:{track}")]).is_none() {
        log::info!("spotifast: open, but it didn't take the song");
        return false;
    }
    // It shows the song before it can be moved in it: look again after.
    let (mut playing, mut moves) = (false, 0);
    while since.elapsed() < START {
        std::thread::sleep(Duration::from_millis(300));
        let Some(now) = now() else { continue };
        playing |= started(before.as_ref(), &now);
        // (Playing for real once it has moved on from its start.)
        if !playing || now.position_ms == 0 {
            continue;
        }
        match seek_to(&now, position_ms + since.elapsed().as_millis() as u64) {
            Some(seconds) if moves < 4 => {
                moves += 1;
                ask(exe, &["seek-to", &seconds.to_string()]);
            }
            _ => break,
        }
    }
    log::info!("spotifast: song started: {playing}, moved {moves} times, {} ms", since.elapsed().as_millis());
    playing
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(song: &str, position_ms: u64) -> Playing {
        Playing { playing: true, song: format!("{song}\tArtist\tAlbum"), position_ms, duration_ms: 180_000 }
    }

    #[test]
    fn its_answer_is_read() {
        let line = "playing\tSong\tArtist\tAlbum\t61000\t180000\t80\toff\toff\thttps://i.scdn.co/image/a\tno\tSpotifast\r\n";
        assert_eq!(parse(line), Some(at("Song", 61_000)));
        assert!(!parse("paused\tSong\tArtist\tAlbum\t0\t180000\t80\toff\toff\t\tno\tSpotifast").unwrap().playing);
        for nothing in ["stopped", "", "playing\tSong", "playing\tSong\tArtist\tAlbum\tsoon\t180000"] {
            assert_eq!(parse(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn a_song_has_started_once_it_is_another_or_begins_again() {
        let before = at("Mine", 60_000);
        assert!(!started(Some(&before), &at("Mine", 60_300)), "still mine");
        assert!(started(Some(&before), &at("Theirs", 0)));
        assert!(started(Some(&before), &at("Mine", 200)), "the same song, from its start");
        assert!(started(None, &at("Theirs", 0)));
        assert!(!started(None, &Playing { playing: false, ..at("Theirs", 0) }), "not playing yet");
    }

    #[test]
    fn it_moves_to_where_they_are_only_when_that_is_elsewhere() {
        let now = at("Theirs", 500);
        assert_eq!(seek_to(&now, 61_400), Some(61));
        assert_eq!(seek_to(&now, 61_600), Some(62));
        assert_eq!(seek_to(&now, 2_000), None, "together already");
        assert_eq!(seek_to(&now, 180_000), None, "their song is over");
        assert_eq!(seek_to(&at("Theirs", 90_000), 30_000), Some(30), "backwards too");
    }

    #[test]
    fn only_an_id_becomes_a_command() {
        assert!(is_id("06BeeZaS4YArThfTMu80QS"));
        for not in ["", "a b", "a:b", "--help", "../x"] {
            assert!(!is_id(not), "{not:?}");
        }
    }
}
