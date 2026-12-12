use super::{enabled_audio_track, enabled_audio_track_at, FrameRows, MediaSrc};
use eframe::egui::ColorImage;
use std::ffi::{c_char, c_int, CStr, CString};

#[repr(C)]
struct RcVideoDec {
    _private: [u8; 0],
}

#[repr(C)]
struct RcAudioDec {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn rc_video_open(
        url: *const c_char,
        bytes: *const u8,
        bytes_len: usize,
        low_latency: c_int,
        max_w: c_int,
        max_h: c_int,
        err_buf: *mut c_char,
        err_len: usize,
    ) -> *mut RcVideoDec;
    fn rc_video_duration_100ns(d: *mut RcVideoDec) -> i64;
    fn rc_video_seek_100ns(
        d: *mut RcVideoDec,
        pos_100ns: i64,
        err_buf: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn rc_video_next_frame(
        d: *mut RcVideoDec,
        out_ts_100ns: *mut i64,
        out_rgba: *mut *const u8,
        out_w: *mut c_int,
        out_h: *mut c_int,
        out_stride: *mut c_int,
        err_buf: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn rc_video_close(d: *mut RcVideoDec);

    fn rc_audio_open(
        url: *const c_char,
        bytes: *const u8,
        bytes_len: usize,
        preferred_stream_idx: c_int,
        preferred_rate: c_int,
        out_channels: *mut c_int,
        out_rate: *mut c_int,
        err_buf: *mut c_char,
        err_len: usize,
    ) -> *mut RcAudioDec;
    fn rc_audio_seek_100ns(
        d: *mut RcAudioDec,
        pos_100ns: i64,
        err_buf: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn rc_audio_next_chunk(
        d: *mut RcAudioDec,
        out_ts_100ns: *mut i64,
        out_pcm: *mut *const f32,
        out_samples: *mut usize,
        err_buf: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn rc_audio_close(d: *mut RcAudioDec);
}

fn err_str(buf: &[c_char]) -> String {
    // SAFETY: `buf` is NUL-terminated by the C shim (or initialized to 0).
    let s = unsafe { CStr::from_ptr(buf.as_ptr()) };
    let text = s.to_string_lossy().trim().to_string();
    if text.is_empty() {
        "unknown media error".to_string()
    } else {
        text
    }
}

fn prepare_src(src: MediaSrc<'_>) -> Result<(Option<CString>, *const u8, usize), String> {
    match src {
        MediaSrc::Bytes(b) => {
            if b.is_empty() {
                return Err("empty video".into());
            }
            Ok((None, b.as_ptr(), b.len()))
        }
        MediaSrc::Url(u) => {
            let c = CString::new(u).map_err(|_| "invalid media address".to_string())?;
            Ok((Some(c), std::ptr::null(), 0))
        }
    }
}

struct VideoDec {
    ptr: *mut RcVideoDec,
}

type DecodedFrame<'a> = (i64, &'a [u8], usize, usize, usize);

impl VideoDec {
    fn open(src: MediaSrc<'_>, low_latency: bool, max_w: i32, max_h: i32) -> Result<Self, String> {
        let (url, bytes_ptr, bytes_len) = prepare_src(src)?;
        let url_ptr = url.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
        let mut err = [0 as c_char; 512];
        // SAFETY: pointers remain valid for the duration of `rc_video_open`;
        // for `MediaSrc::Bytes`, caller keeps the slice alive until `VideoDec` drops.
        let ptr = unsafe {
            rc_video_open(
                url_ptr,
                bytes_ptr,
                bytes_len,
                i32::from(low_latency),
                max_w,
                max_h,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if ptr.is_null() {
            return Err(err_str(&err));
        }
        Ok(Self { ptr })
    }

    fn duration_100ns(&self) -> Option<i64> {
        // SAFETY: `self.ptr` is a valid decoder handle.
        let d = unsafe { rc_video_duration_100ns(self.ptr) };
        (d > 0).then_some(d)
    }

    fn seek_100ns(&mut self, pos: i64) -> Result<(), String> {
        let mut err = [0 as c_char; 512];
        // SAFETY: `self.ptr` is valid and `err` has `err.len()` capacity.
        let rc = unsafe { rc_video_seek_100ns(self.ptr, pos.max(0), err.as_mut_ptr(), err.len()) };
        if rc < 0 {
            Err(err_str(&err))
        } else {
            Ok(())
        }
    }

    fn next_frame(&mut self) -> Result<Option<DecodedFrame<'_>>, String> {
        let mut ts = 0i64;
        let mut rgba: *const u8 = std::ptr::null();
        let mut w: c_int = 0;
        let mut h: c_int = 0;
        let mut stride: c_int = 0;
        let mut err = [0 as c_char; 512];
        // SAFETY: `self.ptr` is valid; output buffer pointers are owned by `self.ptr`
        // until the next decoder call or `rc_video_close`.
        let rc = unsafe {
            rc_video_next_frame(
                self.ptr,
                &mut ts,
                &mut rgba,
                &mut w,
                &mut h,
                &mut stride,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc < 0 {
            return Err(err_str(&err));
        }
        if rc == 0 {
            return Ok(None);
        }
        if rgba.is_null() || w <= 0 || h <= 0 || stride < w * 4 {
            return Err("invalid decoded video frame".into());
        }
        let (w, h, stride) = (w as usize, h as usize, stride as usize);
        let len = stride.checked_mul(h).ok_or("video frame size overflow")?;
        // SAFETY: C shim guarantees `rgba` is valid for `stride * h` bytes until next call.
        let slice = unsafe { std::slice::from_raw_parts(rgba, len) };
        Ok(Some((ts, slice, w, h, stride)))
    }
}

impl Drop for VideoDec {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` was allocated by `rc_video_open` and hasn't been freed.
            unsafe { rc_video_close(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

struct AudioDec {
    ptr: *mut RcAudioDec,
    channels: u16,
    rate: u32,
}

impl AudioDec {
    fn open(src: MediaSrc<'_>, preferred_idx: i32, preferred_rate: i32) -> Result<Option<Self>, String> {
        let (url, bytes_ptr, bytes_len) = prepare_src(src)?;
        let url_ptr = url.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
        let mut channels: c_int = 0;
        let mut rate: c_int = 0;
        let mut err = [0 as c_char; 512];
        // SAFETY: pointers remain valid for `rc_audio_open`; for `MediaSrc::Bytes`,
        // caller keeps the slice alive until `AudioDec` drops.
        let ptr = unsafe {
            rc_audio_open(
                url_ptr,
                bytes_ptr,
                bytes_len,
                preferred_idx,
                preferred_rate,
                &mut channels,
                &mut rate,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if ptr.is_null() {
            // SAFETY: `err` is NUL-terminated by `rc_audio_open`.
            let s = unsafe { CStr::from_ptr(err.as_ptr()) };
            if s.to_bytes().is_empty() {
                return Ok(None);
            }
            return Err(s.to_string_lossy().trim().to_string());
        }
        if channels <= 0 || rate <= 0 {
            // SAFETY: `ptr` was allocated by `rc_audio_open`.
            unsafe { rc_audio_close(ptr) };
            return Err("unexpected audio format".into());
        }
        Ok(Some(Self {
            ptr,
            channels: channels as u16,
            rate: rate as u32,
        }))
    }

    fn seek_100ns(&mut self, pos: i64) -> Result<(), String> {
        let mut err = [0 as c_char; 512];
        // SAFETY: `self.ptr` is valid and `err` has `err.len()` capacity.
        let rc = unsafe { rc_audio_seek_100ns(self.ptr, pos.max(0), err.as_mut_ptr(), err.len()) };
        if rc < 0 {
            Err(err_str(&err))
        } else {
            Ok(())
        }
    }

    fn next_chunk(&mut self) -> Result<Option<(i64, &[f32])>, String> {
        let mut ts = 0i64;
        let mut pcm: *const f32 = std::ptr::null();
        let mut samples: usize = 0;
        let mut err = [0 as c_char; 512];
        // SAFETY: `self.ptr` is valid; `pcm` points into `self.ptr`'s buffer until next call.
        let rc = unsafe {
            rc_audio_next_chunk(
                self.ptr,
                &mut ts,
                &mut pcm,
                &mut samples,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc < 0 {
            return Err(err_str(&err));
        }
        if rc == 0 {
            return Ok(None);
        }
        if samples == 0 || pcm.is_null() {
            return Ok(Some((ts, &[])));
        }
        // SAFETY: C shim guarantees `pcm` holds `samples` `f32` values until next call.
        let slice = unsafe { std::slice::from_raw_parts(pcm, samples) };
        Ok(Some((ts, slice)))
    }
}

impl Drop for AudioDec {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` was allocated by `rc_audio_open` and hasn't been freed.
            unsafe { rc_audio_close(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

/// Preferred MP4/MOV audio track `(stream_index, sample_rate)`, matching Chromium's
/// `tkhd` enabled-track rule.
fn preferred_audio_track(src: MediaSrc<'_>) -> (i32, i32) {
    let target = match src {
        MediaSrc::Bytes(b) => enabled_audio_track(&mut |at, len| {
            Some(b.get(at as usize..)?.iter().take(len).copied().collect())
        }),
        MediaSrc::Url(u) if u.starts_with("https://") || u.starts_with("http://") => {
            enabled_audio_track_at(u)
        }
        MediaSrc::Url(path) => std::fs::File::open(path).ok().and_then(|mut f| {
            use std::io::{Read, Seek};
            enabled_audio_track(&mut |at, len| {
                f.seek(std::io::SeekFrom::Start(at)).ok()?;
                let mut buf = Vec::new();
                (&mut f).take(len as u64).read_to_end(&mut buf).ok()?;
                Some(buf)
            })
        }),
    };
    match target {
        Some((pos, _traks, rate)) => (pos as i32, rate as i32),
        None => (-1, 0),
    }
}

/// An MP4's first frame, made by `scale` (a GIF tile's still).
pub fn mp4_first_frame(
    bytes: &[u8],
    scale: &dyn Fn(&FrameRows) -> ColorImage,
) -> Result<Option<ColorImage>, String> {
    let mut first = None;
    read_frames(
        MediaSrc::Bytes(bytes),
        true,
        // A still is drawn at most a few hundred px wide; converting a 4K
        // upload at full size for it wasted a 33 MB frame.
        (960, 540),
        scale,
        &mut || None,
        &mut |_| {},
        &mut |_, img| {
            first = Some(img);
            false
        },
    )?;
    Ok(first)
}

/// [`super::mp4_frames`] for a player: `seek` is asked before every frame for a
/// position to jump to (100 ns), and `on_duration` is told the clip's length
/// once, when it is known.
pub fn mp4_frames_ctl(
    src: MediaSrc,
    scale: &dyn Fn(&FrameRows) -> ColorImage,
    seek: &mut dyn FnMut() -> Option<i64>,
    on_duration: &mut dyn FnMut(i64),
    on_frame: &mut dyn FnMut(i64, ColorImage) -> bool,
) -> Result<(), String> {
    // The player shows at most 1280x720 (video_player::MAX_W/MAX_H); the
    // converter scales large uploads down there instead of handing Rust a
    // full-size RGBA frame to shrink row by row.
    read_frames(src, false, (1280, 720), scale, seek, on_duration, on_frame)
}

fn read_frames(
    src: MediaSrc,
    low_latency: bool,
    max_size: (i32, i32),
    scale: &dyn Fn(&FrameRows) -> ColorImage,
    seek: &mut dyn FnMut() -> Option<i64>,
    on_duration: &mut dyn FnMut(i64),
    on_frame: &mut dyn FnMut(i64, ColorImage) -> bool,
) -> Result<(), String> {
    let mut dec = VideoDec::open(src, low_latency, max_size.0, max_size.1)?;
    if let Some(dur) = dec.duration_100ns() {
        on_duration(dur);
    }
    loop {
        if let Some(pos) = seek() {
            dec.seek_100ns(pos)?;
        }
        let Some((ts, data, w, h, stride)) = dec.next_frame()? else {
            break;
        };
        let row_bytes = w * 4;
        let row = |y: usize, out: &mut [u8]| {
            if let Some(line) = data.get(y * stride..y * stride + row_bytes) {
                let copy = row_bytes.min(out.len());
                out[..copy].copy_from_slice(&line[..copy]);
            }
        };
        let img = scale(&FrameRows {
            size: [w, h],
            row: &row,
        });
        if !on_frame(ts, img) {
            break;
        }
    }
    drop(dec);
    crate::diagnostics::compact_system_heap();
    Ok(())
}

/// A video's sound, decoded by FFmpeg as it is needed: `on_format` gets
/// `(channels, sample rate)` once, then `on_chunk` each block of interleaved
/// samples, with the time it starts at (100 ns), until it returns false.
/// `seek` is asked before every block for a position to jump to (100 ns); at
/// the end it is polled until it gives one (a replay) or `on_chunk` (called
/// with an empty block) says stop. `Ok(false)`: no audio track.
pub fn mp4_audio_stream(
    src: MediaSrc,
    seek: &mut dyn FnMut() -> Option<i64>,
    on_format: &mut dyn FnMut(u16, u32),
    on_chunk: &mut dyn FnMut(i64, Vec<f32>) -> bool,
) -> Result<bool, String> {
    let (pref_idx, pref_rate) = preferred_audio_track(src);
    let Some(mut dec) = AudioDec::open(src, pref_idx, pref_rate)? else {
        return Ok(false);
    };
    on_format(dec.channels, dec.rate);
    let mut ended = false;
    loop {
        if let Some(pos) = seek() {
            dec.seek_100ns(pos)?;
            ended = false;
        }
        if ended {
            if !on_chunk(0, Vec::new()) {
                return Ok(true);
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
            continue;
        }
        match dec.next_chunk()? {
            None => {
                ended = true;
            }
            Some((ts, pcm)) => {
                if !pcm.is_empty() && !on_chunk(ts, pcm.to_vec()) {
                    return Ok(true);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    struct TempFile(PathBuf);
    impl TempFile {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "rustcord-test-{}-{}-{name}",
                std::process::id(),
                rand::random::<u64>()
            ));
            Self(p)
        }
    }
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn has_ffmpeg() -> bool {
        std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn run_ffmpeg(args: &[&str]) {
        let out = std::process::Command::new("ffmpeg")
            .args(args)
            .output()
            .expect("ffmpeg command failed to spawn");
        assert!(
            out.status.success(),
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn raw_image(frame: &FrameRows) -> ColorImage {
        crate::net_images::rgba_into_image(frame.size, frame.rgba())
    }

    #[test]
    fn decodes_embedded_mp4_frames_first_frame_and_clip() {
        let bytes = include_bytes!("../testdata/video-and-four-audio-tracks-third-enabled.mp4");
        let first = mp4_first_frame(bytes, &raw_image).unwrap().expect("expected first frame");
        assert!(first.width() > 0 && first.height() > 0);

        let mut timestamps = Vec::new();
        mp4_frames_ctl(
            MediaSrc::Bytes(bytes),
            &raw_image,
            &mut || None,
            &mut |_| {},
            &mut |ts, img| {
                assert_eq!(img.size, first.size);
                timestamps.push(ts);
                timestamps.len() < 10
            },
        )
        .unwrap();
        assert!(!timestamps.is_empty());
        assert!(timestamps.windows(2).all(|w| w[0] <= w[1]));

        let clip = super::super::decode_mp4(bytes, (400, 300, 150)).unwrap();
        assert!(clip.len() > 0);
    }

    #[test]
    fn mp4_h264_aac_video_and_audio_seek_duration_and_replay() {
        if !has_ffmpeg() {
            return;
        }
        let tmp = TempFile::new("av.mp4");
        let path_str = tmp.0.to_str().unwrap();
        run_ffmpeg(&[
            "-y",
            "-f", "lavfi", "-i", "testsrc=size=64x48:rate=20:duration=2.0",
            "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100:duration=2.0",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "10",
            "-c:a", "aac", "-movflags", "+faststart",
            path_str,
        ]);

        // Video: duration, initial frames, forward seek, backward seek, EOF.
        let mut duration = None;
        let phase = std::cell::Cell::new(0u8);
        let mut forward_ts = None;
        let mut backward_ts = None;
        let mut total_frames = 0usize;
        mp4_frames_ctl(
            MediaSrc::Url(path_str),
            &raw_image,
            &mut || match phase.get() {
                1 => {
                    phase.set(2);
                    Some(12_000_000) // 1.2 s
                }
                3 => {
                    phase.set(4);
                    Some(2_000_000) // 0.2 s
                }
                _ => None,
            },
            &mut |d| duration = Some(d as f64 / 10_000_000.0),
            &mut |ts, img| {
                assert_eq!(img.size, [64, 48]);
                total_frames += 1;
                if phase.get() == 0 && total_frames >= 3 {
                    phase.set(1);
                } else if phase.get() == 2 {
                    forward_ts = Some(ts as f64 / 10_000_000.0);
                    phase.set(3);
                } else if phase.get() == 4 {
                    backward_ts = Some(ts as f64 / 10_000_000.0);
                    phase.set(5);
                }
                true
            },
        )
        .unwrap();
        let dur = duration.expect("duration reported");
        assert!((1.8..=2.2).contains(&dur), "unexpected duration {dur}");
        assert!(forward_ts.is_some_and(|t| (1.0..=1.5).contains(&t)), "forward_ts={forward_ts:?}");
        assert!(backward_ts.is_some_and(|t| t < 0.8), "backward_ts={backward_ts:?}");

        // Audio: format, chunks, EOF -> replay seek -> second pass -> stop.
        let mut fmt = None;
        let audio_phase = std::cell::Cell::new(0u8);
        let mut chunks_first = 0usize;
        let mut chunks_replayed = 0usize;
        let ok = mp4_audio_stream(
            MediaSrc::Url(path_str),
            &mut || {
                if audio_phase.get() == 1 {
                    audio_phase.set(2);
                    Some(0)
                } else {
                    None
                }
            },
            &mut |ch, rate| fmt = Some((ch, rate)),
            &mut |_ts, pcm| {
                if pcm.is_empty() {
                    if audio_phase.get() == 0 {
                        audio_phase.set(1);
                        return true;
                    }
                    return false;
                }
                if audio_phase.get() == 0 {
                    chunks_first += 1;
                } else {
                    chunks_replayed += 1;
                    if chunks_replayed >= 3 {
                        return false;
                    }
                }
                true
            },
        )
        .unwrap();
        assert!(ok);
        assert_eq!(fmt, Some((1, 44100)));
        assert!(chunks_first > 5 && chunks_replayed >= 3);
    }

    #[test]
    fn http_range_streaming_decodes_video_and_audio() {
        if !has_ffmpeg() {
            return;
        }
        let tmp = TempFile::new("http.mp4");
        let path_str = tmp.0.to_str().unwrap();
        run_ffmpeg(&[
            "-y",
            "-f", "lavfi", "-i", "color=c=green:s=32x32:d=0.6:r=15",
            "-f", "lavfi", "-i", "sine=frequency=330:sample_rate=48000:duration=0.6",
            "-c:v", "libx264", "-pix_fmt", "yuv420p",
            "-c:a", "aac", "-movflags", "+faststart",
            path_str,
        ]);
        let body = Arc::new(std::fs::read(&tmp.0).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let data_srv = body.clone();
        let srv = std::thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let data = data_srv.clone();
                        std::thread::spawn(move || {
                            let mut buf = [0u8; 4096];
                            let n = stream.read(&mut buf).unwrap_or(0);
                            if n == 0 {
                                return;
                            }
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let is_head = req.starts_with("HEAD ");
                            let range = req.lines().find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("range").then(|| v.trim())
                            });
                            if let Some(r) = range.and_then(|v| v.strip_prefix("bytes=")) {
                                let (a, b) = r.split_once('-').unwrap_or(("0", ""));
                                let start: usize = a.parse().unwrap_or(0).min(data.len());
                                let end: usize = if b.is_empty() {
                                    data.len().saturating_sub(1)
                                } else {
                                    b.parse::<usize>().unwrap_or(data.len().saturating_sub(1)).min(data.len().saturating_sub(1))
                                };
                                let slice = if start <= end && !data.is_empty() { &data[start..=end] } else { &[] };
                                let hdr = format!(
                                    "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    data.len(),
                                    slice.len()
                                );
                                let _ = stream.write_all(hdr.as_bytes());
                                if !is_head {
                                    let _ = stream.write_all(slice);
                                }
                            } else {
                                let hdr = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    data.len()
                                );
                                let _ = stream.write_all(hdr.as_bytes());
                                if !is_head {
                                    let _ = stream.write_all(&data);
                                }
                            }
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let url = format!("http://{addr}/clip.mp4");
        let mut frames = 0usize;
        mp4_frames_ctl(
            MediaSrc::Url(&url),
            &raw_image,
            &mut || None,
            &mut |_| {},
            &mut |_ts, img| {
                assert_eq!(img.size, [32, 32]);
                frames += 1;
                frames < 5
            },
        )
        .unwrap();
        assert!(frames >= 5);

        let mut audio_samples = 0usize;
        let ok = mp4_audio_stream(
            MediaSrc::Url(&url),
            &mut || None,
            &mut |ch, rate| assert_eq!((ch, rate), (1, 48000)),
            &mut |_ts, pcm| {
                audio_samples += pcm.len();
                false
            },
        )
        .unwrap();
        assert!(ok && audio_samples > 0);

        stop.store(true, Ordering::Relaxed);
        let _ = srv.join();
    }

    #[test]
    fn webm_vp8_and_opus_decode() {
        if !has_ffmpeg() {
            return;
        }
        let tmp = TempFile::new("clip.webm");
        let path_str = tmp.0.to_str().unwrap();
        run_ffmpeg(&[
            "-y",
            "-f", "lavfi", "-i", "color=c=blue:s=32x32:d=0.4:r=15",
            "-f", "lavfi", "-i", "sine=frequency=500:sample_rate=48000:duration=0.4",
            "-c:v", "libvpx", "-c:a", "libopus",
            path_str,
        ]);
        let mut frames = 0usize;
        mp4_frames_ctl(
            MediaSrc::Url(path_str),
            &raw_image,
            &mut || None,
            &mut |_| {},
            &mut |_ts, img| {
                assert_eq!(img.size, [32, 32]);
                frames += 1;
                true
            },
        )
        .unwrap();
        assert!(frames >= 3);

        let mut got_pcm = false;
        let ok = mp4_audio_stream(
            MediaSrc::Url(path_str),
            &mut || None,
            &mut |ch, rate| assert_eq!((ch, rate), (1, 48000)),
            &mut |_ts, pcm| {
                if !pcm.is_empty() {
                    got_pcm = true;
                    return false;
                }
                true
            },
        )
        .unwrap();
        assert!(ok && got_pcm);
    }

    #[test]
    fn silent_video_returns_ok_false_for_audio() {
        if !has_ffmpeg() {
            return;
        }
        let tmp = TempFile::new("silent.mp4");
        let path_str = tmp.0.to_str().unwrap();
        run_ffmpeg(&[
            "-y",
            "-f", "lavfi", "-i", "color=c=black:s=32x32:d=0.3:r=10",
            "-an", "-c:v", "libx264", "-pix_fmt", "yuv420p",
            path_str,
        ]);
        let mut on_format_called = false;
        let ok = mp4_audio_stream(
            MediaSrc::Url(path_str),
            &mut || None,
            &mut |_, _| on_format_called = true,
            &mut |_, _| true,
        )
        .unwrap();
        assert!(!ok);
        assert!(!on_format_called);
    }

    #[test]
    fn rotated_90_video_is_oriented_upright() {
        if !has_ffmpeg() {
            return;
        }
        let tmp = TempFile::new("rot90.mp4");
        let path_str = tmp.0.to_str().unwrap();
        run_ffmpeg(&[
            "-y",
            "-noautorotate", "-display_rotation", "90",
            "-f", "lavfi", "-i", "color=c=red:s=64x32:d=0.2,drawbox=x=0:y=0:w=32:h=16:color=blue:t=fill",
            "-c:v", "libx264", "-pix_fmt", "yuv420p",
            path_str,
        ]);
        let bytes = std::fs::read(&tmp.0).unwrap();
        let img = mp4_first_frame(&bytes, &raw_image).unwrap().expect("frame");
        assert_eq!(img.size, [32, 64]);
        let px = |x: usize, y: usize| img.pixels[y * 32 + x];
        // Blue box was top-left in 64x32 -> rotated 90 deg CCW -> bottom-left in 32x64.
        let bl = px(4, 58);
        let tl = px(4, 4);
        assert!(bl.b() > 200 && bl.r() < 40, "expected blue bottom-left, got {bl:?}");
        assert!(tl.r() > 200 && tl.b() < 40, "expected red top-left, got {tl:?}");
    }

    #[test]
    fn large_source_is_converted_at_player_size_not_full_size() {
        if !has_ffmpeg() {
            return;
        }
        let tmp = TempFile::new("big.mp4");
        let path_str = tmp.0.to_str().unwrap();
        // 1600x900 source: over the player's 1280x720 cap.
        run_ffmpeg(&[
            "-y",
            "-f", "lavfi", "-i", "testsrc=size=1600x900:rate=10:duration=0.3",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "10",
            path_str,
        ]);
        let mut seen = None;
        mp4_frames_ctl(
            MediaSrc::Url(path_str),
            &raw_image,
            &mut || None,
            &mut |_| {},
            &mut |_ts, img| {
                seen = Some(img.size);
                false
            },
        )
        .unwrap();
        // Scaled to fit 1280x720 with its shape kept (~1280x720), never 1600x900.
        let [w, h] = seen.expect("a frame");
        assert!(w <= 1280 && h <= 720, "frame {w}x{h} over the player cap");
        assert!(w > 1000 && h > 500, "frame {w}x{h} unexpectedly small");
        assert!((w as f64 / h as f64 - 16.0 / 9.0).abs() < 0.02, "aspect changed: {w}x{h}");
    }

    #[test]
    fn invalid_and_empty_inputs_return_errors() {
        assert!(mp4_first_frame(&[], &raw_image).is_err());
        assert!(mp4_first_frame(b"not a video", &raw_image).is_err());
        assert!(mp4_frames_ctl(
            MediaSrc::Url("/nonexistent/rustcord-missing-video.mp4"),
            &raw_image,
            &mut || None,
            &mut |_| {},
            &mut |_, _| true,
        )
        .is_err());
    }
}
