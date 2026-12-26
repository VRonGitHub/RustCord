//! The MP4 files Clips are kept in: one H.264 picture track and one Opus sound track,
//! written whole (the index first, so that players can start at once) and read back to trim.
//! ISO/IEC 14496-12 (boxes), 14496-15 (`avc1`) and "Encapsulation of Opus in ISOBMFF".

use std::io::Write;
use std::sync::Arc;

/// Ticks a second of the picture track, and of the sound and the whole file.
pub(crate) const PICTURE_RATE: u64 = 90_000;
pub(crate) const RATE: u64 = 48_000;
/// Samples in one Opus packet (20 ms).
pub(crate) const PACKET: u64 = 960;
/// Packets decoded before a cut, for the decoder to settle.
const PREROLL: u64 = 4;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Picture {
    /// NAL units, each after its length in four bytes.
    pub data: Arc<[u8]>,
    pub ticks: u32,
    pub key: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Movie {
    pub width: u16,
    pub height: u16,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    pub pictures: Vec<Picture>,
    /// Ticks from the first picture (a keyframe) to where the movie starts.
    pub picture_skip: u64,
    pub sound: Vec<Arc<[u8]>>,
    /// Samples from the first packet to where the movie starts, and those the encoder added.
    pub sound_skip: u64,
    pub pre_skip: u16,
    /// Samples (`RATE`) the movie plays for.
    pub length: u64,
}

fn boxed(out: &mut Vec<u8>, kind: &[u8; 4], fill: impl FnOnce(&mut Vec<u8>)) {
    let at = out.len();
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(kind);
    fill(out);
    let size = (out.len() - at) as u32;
    out[at..at + 4].copy_from_slice(&size.to_be_bytes());
}
fn u16s(out: &mut Vec<u8>, values: &[u16]) {
    values.iter().for_each(|v| out.extend_from_slice(&v.to_be_bytes()));
}
fn u32s(out: &mut Vec<u8>, values: &[u32]) {
    values.iter().for_each(|v| out.extend_from_slice(&v.to_be_bytes()));
}
const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

/// One track's samples as the index lists them.
struct Track<'a> {
    sizes: Vec<u32>,
    /// (samples, ticks each), in order.
    times: Vec<(u32, u32)>,
    /// Which samples are keyframes, counted from one; none when all are.
    keys: Option<Vec<u32>>,
    /// Samples in each chunk.
    chunks: Vec<u32>,
    rate: u64,
    skip: u64,
    ticks: u64,
    entry: &'a dyn Fn(&mut Vec<u8>),
    size: Option<(u16, u16)>,
}

impl Movie {
    /// The samples of each second of the file, per track.
    fn chunks(&self) -> (Vec<u32>, Vec<u32>) {
        let (mut pictures, mut ticks) = (Vec::new(), 0);
        for p in &self.pictures {
            let second = (ticks / PICTURE_RATE) as usize;
            // (A picture that stood for seconds leaves none for the seconds after it.)
            if pictures.len() <= second {
                pictures.resize(second + 1, 0u32);
            }
            pictures[second] += 1;
            ticks += u64::from(p.ticks);
        }
        let sound = self.sound.chunks((RATE / PACKET) as usize).map(|c| c.len() as u32).collect();
        (pictures, sound)
    }

    pub fn write(&self, to: &mut impl Write) -> Result<(), String> {
        if self.sps.len() < 4 || self.pps.is_empty() || self.pictures.is_empty() {
            return Err("There is no picture to save yet".into());
        }
        let (in_picture, in_sound) = self.chunks();
        let bytes: usize = self.pictures.iter().map(|p| p.data.len()).sum::<usize>() + self.sound.iter().map(|s| s.len()).sum::<usize>();
        let mut head = Vec::new();
        boxed(&mut head, b"ftyp", |b| b.extend_from_slice(b"isom\0\0\x02\0isomiso2avc1mp41"));
        // The index names places in the file, so its own size comes first.
        let index = self.index(&in_picture, &in_sound, 0).len();
        let start = head.len() + index + 8;
        if start + bytes > u32::MAX as usize {
            return Err("The clip is too big".into());
        }
        head.extend(self.index(&in_picture, &in_sound, start as u32));
        u32s(&mut head, &[bytes as u32 + 8]);
        head.extend_from_slice(b"mdat");
        let failed = |e: std::io::Error| e.to_string();
        to.write_all(&head).map_err(failed)?;
        let (mut pictures, mut sound) = (self.pictures.iter(), self.sound.iter());
        for second in 0..in_picture.len().max(in_sound.len()) {
            for p in pictures.by_ref().take(in_picture.get(second).copied().unwrap_or(0) as usize) {
                to.write_all(&p.data).map_err(failed)?;
            }
            for s in sound.by_ref().take(in_sound.get(second).copied().unwrap_or(0) as usize) {
                to.write_all(s).map_err(failed)?;
            }
        }
        to.flush().map_err(failed)
    }

    fn index(&self, in_picture: &[u32], in_sound: &[u32], start: u32) -> Vec<u8> {
        // Where each chunk begins: a second of pictures, then that second's sound.
        let (mut offsets, mut at) = ([Vec::new(), Vec::new()], start);
        let (mut p, mut s) = (0, 0);
        for second in 0..in_picture.len().max(in_sound.len()) {
            let n = in_picture.get(second).copied().unwrap_or(0) as usize;
            if n > 0 {
                offsets[0].push(at);
                at = at.wrapping_add(self.pictures[p..p + n].iter().map(|p| p.data.len() as u32).sum());
                p += n;
            }
            let n = in_sound.get(second).copied().unwrap_or(0) as usize;
            if n > 0 {
                offsets[1].push(at);
                at = at.wrapping_add(self.sound[s..s + n].iter().map(|s| s.len() as u32).sum());
                s += n;
            }
        }
        let mut times: Vec<(u32, u32)> = Vec::new();
        for p in &self.pictures {
            match times.last_mut() {
                Some((n, ticks)) if *ticks == p.ticks => *n += 1,
                _ => times.push((1, p.ticks)),
            }
        }
        let picture = Track {
            sizes: self.pictures.iter().map(|p| p.data.len() as u32).collect(),
            times,
            keys: Some((1..).zip(&self.pictures).filter(|(_, p)| p.key).map(|(i, _)| i).collect()),
            chunks: in_picture.iter().copied().filter(|n| *n > 0).collect(),
            rate: PICTURE_RATE,
            skip: self.picture_skip,
            ticks: self.pictures.iter().map(|p| u64::from(p.ticks)).sum(),
            entry: &|b| self.avc1(b),
            size: Some((self.width, self.height)),
        };
        let sound = Track {
            sizes: self.sound.iter().map(|s| s.len() as u32).collect(),
            times: vec![(self.sound.len() as u32, PACKET as u32)],
            keys: None,
            chunks: in_sound.to_vec(),
            rate: RATE,
            skip: self.sound_skip,
            ticks: self.sound.len() as u64 * PACKET,
            entry: &|b| self.opus(b),
            size: None,
        };
        let mut out = Vec::new();
        boxed(&mut out, b"moov", |b| {
            boxed(b, b"mvhd", |b| {
                u32s(b, &[0, 0, 0, RATE as u32, self.length as u32, 0x10000]);
                u16s(b, &[0x100, 0]);
                u32s(b, &[0, 0]);
                u32s(b, &MATRIX);
                u32s(b, &[0, 0, 0, 0, 0, 0, 3]);
            });
            track(b, 1, &picture, &offsets[0], self.length);
            if !self.sound.is_empty() {
                track(b, 2, &sound, &offsets[1], self.length);
            }
        });
        out
    }

    fn avc1(&self, b: &mut Vec<u8>) {
        boxed(b, b"avc1", |b| {
            u16s(b, &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, self.width, self.height]);
            u32s(b, &[0x48_0000, 0x48_0000, 0]);
            u16s(b, &[1]);
            b.extend_from_slice(&[0; 32]);
            u16s(b, &[24, 0xffff]);
            boxed(b, b"avcC", |b| {
                b.extend_from_slice(&[1, self.sps[1], self.sps[2], self.sps[3], 0xff, 0xe1]);
                u16s(b, &[self.sps.len() as u16]);
                b.extend_from_slice(&self.sps);
                b.push(1);
                u16s(b, &[self.pps.len() as u16]);
                b.extend_from_slice(&self.pps);
                // (The high profiles say their colour format again: 4:2:0 in 8 bits.)
                if matches!(self.sps[1], 100 | 110 | 122 | 144) {
                    b.extend_from_slice(&[0xfd, 0xf8, 0xf8, 0]);
                }
            });
        });
    }

    fn opus(&self, b: &mut Vec<u8>) {
        boxed(b, b"Opus", |b| {
            u16s(b, &[0, 0, 0, 1, 0, 0, 0, 0, 2, 16, 0, 0]);
            u32s(b, &[(RATE as u32) << 16]);
            boxed(b, b"dOps", |b| {
                b.extend_from_slice(&[0, 2]);
                u16s(b, &[self.pre_skip]);
                u32s(b, &[RATE as u32]);
                b.extend_from_slice(&[0, 0, 0]);
            });
        });
    }

    /// The part from `from` to `to` (samples of the movie). It starts at the keyframe before
    /// `from`, which players skip over, so the cut is exact without encoding anything again.
    pub fn trim(&self, from: u64, to: u64) -> Result<Movie, String> {
        let (from, to) = (from.min(self.length), to.min(self.length));
        if to <= from {
            return Err("Nothing is left of the clip".into());
        }
        let (start, end) = (self.picture_skip + from * PICTURE_RATE / RATE, self.picture_skip + to * PICTURE_RATE / RATE);
        let (mut at, mut key, mut last) = (0, (0, 0), 0);
        for (i, p) in self.pictures.iter().enumerate() {
            if p.key && at <= start {
                key = (i, at);
            }
            if at < end {
                last = i;
            }
            at += u64::from(p.ticks);
        }
        let heard = self.sound_skip + from;
        let first = (heard / PACKET).saturating_sub(PREROLL).min(self.sound.len() as u64);
        let until = (self.sound_skip + to).div_ceil(PACKET).min(self.sound.len() as u64);
        Ok(Movie {
            pictures: self.pictures[key.0..=last.max(key.0)].to_vec(),
            picture_skip: start - key.1,
            sound: self.sound[first as usize..until.max(first) as usize].to_vec(),
            sound_skip: heard - first * PACKET,
            length: to - from,
            ..self.clone_head()
        })
    }

    fn clone_head(&self) -> Movie {
        Movie { width: self.width, height: self.height, sps: self.sps.clone(), pps: self.pps.clone(), pre_skip: self.pre_skip, ..Default::default() }
    }

    /// A file as `write` makes them. None for any other kind of MP4.
    pub fn read(file: &[u8]) -> Option<Movie> {
        let moov = find(file, b"moov")?;
        let mvhd = find(moov, b"mvhd")?;
        let mut out = Movie { length: u64::from(be32(mvhd, 16)?), ..Default::default() };
        if u64::from(be32(mvhd, 12)?) != RATE {
            return None;
        }
        for (kind, trak) in boxes(moov) {
            if kind != b"trak" {
                continue;
            }
            let mdia = find(trak, b"mdia")?;
            let stbl = find(find(mdia, b"minf")?, b"stbl")?;
            let rate = u64::from(be32(find(mdia, b"mdhd")?, 12)?);
            let skip = u64::from(be32(find(find(trak, b"edts")?, b"elst")?, 12)?);
            let samples = samples(file, stbl)?;
            let entry = find(stbl, b"stsd")?.get(8..)?;
            let (kind, entry) = boxes(entry).next()?;
            match kind {
                b"avc1" => {
                    // (Only what `write` makes: another clock, or pictures out of order, would be cut wrong.)
                    if rate != PICTURE_RATE || find(stbl, b"ctts").is_some() {
                        return None;
                    }
                    out.width = u16::from_be_bytes(entry.get(24..26)?.try_into().ok()?);
                    out.height = u16::from_be_bytes(entry.get(26..28)?.try_into().ok()?);
                    let c = find(entry.get(78..)?, b"avcC")?;
                    let sps = usize::from(u16::from_be_bytes(c.get(6..8)?.try_into().ok()?));
                    out.sps = c.get(8..8 + sps)?.to_vec();
                    let pps = usize::from(u16::from_be_bytes(c.get(9 + sps..11 + sps)?.try_into().ok()?));
                    out.pps = c.get(11 + sps..11 + sps + pps)?.to_vec();
                    let keys: std::collections::HashSet<u32> = find(stbl, b"stss")?.get(8..)?.as_chunks::<4>().0.iter().map(|k| u32::from_be_bytes(*k)).collect();
                    let mut ticks = Vec::new();
                    for run in find(stbl, b"stts")?.get(8..)?.as_chunks::<8>().0 {
                        let n = be32(run, 0)? as usize;
                        if n > samples.len() - ticks.len() {
                            return None;
                        }
                        ticks.extend(std::iter::repeat_n(be32(run, 4)?, n));
                    }
                    if ticks.len() != samples.len() {
                        return None;
                    }
                    out.pictures = (1..).zip(samples).zip(ticks).map(|((i, data), ticks)| Picture { data: data.into(), ticks, key: keys.contains(&i) }).collect();
                    out.picture_skip = skip;
                }
                b"Opus" => {
                    if rate != RATE {
                        return None;
                    }
                    let c = find(entry.get(28..)?, b"dOps")?;
                    out.pre_skip = u16::from_be_bytes(c.get(2..4)?.try_into().ok()?);
                    out.sound = samples.into_iter().map(Arc::from).collect();
                    out.sound_skip = skip;
                }
                _ => return None,
            }
        }
        (out.sps.len() >= 4 && out.pictures.first().is_some_and(|p| p.key)).then_some(out)
    }
}

fn track(b: &mut Vec<u8>, id: u32, t: &Track, offsets: &[u32], length: u64) {
    boxed(b, b"trak", |b| {
        boxed(b, b"tkhd", |b| {
            u32s(b, &[3, 0, 0, id, 0, length as u32, 0, 0]);
            u16s(b, &[0, 0, if t.size.is_none() { 0x100 } else { 0 }, 0]);
            u32s(b, &MATRIX);
            let (w, h) = t.size.unwrap_or_default();
            u32s(b, &[u32::from(w) << 16, u32::from(h) << 16]);
        });
        boxed(b, b"edts", |b| boxed(b, b"elst", |b| u32s(b, &[0, 1, length as u32, t.skip as u32, 0x10000])));
        boxed(b, b"mdia", |b| {
            boxed(b, b"mdhd", |b| u32s(b, &[0, 0, 0, t.rate as u32, t.ticks as u32, 0x55c4_0000]));
            boxed(b, b"hdlr", |b| {
                u32s(b, &[0, 0]);
                b.extend_from_slice(if t.size.is_some() { b"vide" } else { b"soun" });
                u32s(b, &[0, 0, 0]);
                b.push(0);
            });
            boxed(b, b"minf", |b| {
                match t.size {
                    Some(_) => boxed(b, b"vmhd", |b| u32s(b, &[1, 0, 0])),
                    None => boxed(b, b"smhd", |b| u32s(b, &[0, 0])),
                }
                boxed(b, b"dinf", |b| {
                    boxed(b, b"dref", |b| {
                        u32s(b, &[0, 1]);
                        boxed(b, b"url ", |b| u32s(b, &[1]));
                    });
                });
                boxed(b, b"stbl", |b| {
                    boxed(b, b"stsd", |b| {
                        u32s(b, &[0, 1]);
                        (t.entry)(b);
                    });
                    boxed(b, b"stts", |b| {
                        u32s(b, &[0, t.times.len() as u32]);
                        t.times.iter().for_each(|(n, ticks)| u32s(b, &[*n, *ticks]));
                    });
                    if let Some(keys) = &t.keys {
                        boxed(b, b"stss", |b| {
                            u32s(b, &[0, keys.len() as u32]);
                            u32s(b, keys);
                        });
                    }
                    boxed(b, b"stsc", |b| {
                        u32s(b, &[0, t.chunks.len() as u32]);
                        (1..).zip(&t.chunks).for_each(|(i, n)| u32s(b, &[i, *n, 1]));
                    });
                    boxed(b, b"stsz", |b| {
                        u32s(b, &[0, 0, t.sizes.len() as u32]);
                        u32s(b, &t.sizes);
                    });
                    boxed(b, b"stco", |b| {
                        u32s(b, &[0, offsets.len() as u32]);
                        u32s(b, offsets);
                    });
                });
            });
        });
    });
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// The boxes in `b`, as (kind, what's inside); stops at the first that doesn't fit.
fn boxes(mut b: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let size = be32(b, 0)? as usize;
        let inside = b.get(8..size)?;
        let kind = b.get(4..8)?.try_into().ok()?;
        b = &b[size..];
        Some((kind, inside))
    })
}

fn find<'a>(b: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).find(|(k, _)| *k == kind).map(|(_, inside)| inside)
}

/// Every sample of a track, in order.
fn samples<'a>(file: &'a [u8], stbl: &[u8]) -> Option<Vec<&'a [u8]>> {
    let sizes = find(stbl, b"stsz")?;
    if be32(sizes, 4)? != 0 {
        return None;
    }
    let sizes = sizes.get(12..)?.as_chunks::<4>().0;
    let runs = find(stbl, b"stsc")?.get(8..)?.as_chunks::<12>().0;
    let offsets = find(stbl, b"stco")?.get(8..)?.as_chunks::<4>().0;
    let (mut out, mut sizes, mut run) = (Vec::new(), sizes.iter(), 0);
    for (chunk, at) in (1u32..).zip(offsets) {
        while runs.get(run + 1).is_some_and(|r| be32(r, 0).is_some_and(|first| first <= chunk)) {
            run += 1;
        }
        let mut at = u32::from_be_bytes(*at) as usize;
        for size in sizes.by_ref().take(be32(runs.get(run)?, 4)? as usize) {
            let size = u32::from_be_bytes(*size) as usize;
            out.push(file.get(at..at.checked_add(size)?)?);
            at += size;
        }
    }
    sizes.next().is_none().then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two seconds at 10 pictures a second, a keyframe every half.
    fn movie() -> Movie {
        let pictures = (0..20u8).map(|i| Picture { data: vec![0, 0, 0, 1, i].into(), ticks: 9_000, key: i % 5 == 0 }).collect();
        let sound = (0..100u8).map(|i| Arc::from([i, i])).collect();
        Movie { width: 640, height: 360, sps: vec![0x67, 66, 0, 30, 1], pps: vec![0x68, 2], pictures, picture_skip: 0, sound, sound_skip: 312, pre_skip: 312, length: 2 * RATE }
    }

    fn file(m: &Movie) -> Vec<u8> {
        let mut out = Vec::new();
        m.write(&mut out).unwrap();
        out
    }

    #[test]
    fn a_written_file_reads_back_the_same() {
        let m = movie();
        assert_eq!(Movie::read(&file(&m)), Some(m));
    }

    #[test]
    fn a_file_with_another_clock_is_refused_not_cut_wrong() {
        for (rate, other) in [(PICTURE_RATE, 15_360u32), (RATE, 44_100)] {
            let mut bytes = file(&movie());
            let at = bytes.windows(4).enumerate().filter(|(_, w)| w == b"mdhd").map(|(i, _)| i + 16).find(|i| be32(&bytes, *i) == Some(rate as u32)).unwrap();
            bytes[at..at + 4].copy_from_slice(&other.to_be_bytes());
            assert_eq!(Movie::read(&bytes), None, "{other} a second");
        }
    }

    #[test]
    fn a_picture_that_stood_for_seconds_keeps_its_place() {
        let mut m = movie();
        m.pictures[3].ticks = 4 * PICTURE_RATE as u32;
        assert_eq!(Movie::read(&file(&m)), Some(m));
    }

    #[test]
    fn a_cut_starts_at_the_keyframe_before_it_and_skips_to_the_moment() {
        // 0.7 s to 1.2 s: the keyframe at 0.5 s.
        let cut = movie().trim(RATE * 7 / 10, RATE * 12 / 10).unwrap();
        assert_eq!((cut.pictures[0].data[4], cut.pictures.last().unwrap().data[4]), (5, 11));
        assert_eq!((cut.picture_skip, cut.length), (18_000, RATE / 2));
        let heard = 312 + RATE * 7 / 10;
        assert_eq!(u64::from(cut.sound[0][0]) * PACKET + cut.sound_skip, heard);
        assert_eq!(Movie::read(&file(&cut)), Some(cut.clone()));
        // Cut again, from what was cut.
        let again = cut.trim(RATE / 10, RATE / 5).unwrap();
        assert_eq!((again.pictures[0].data[4], again.picture_skip), (5, 27_000));
        assert!(cut.trim(RATE, 2 * RATE).is_err());
    }

    #[test]
    fn broken_files_are_refused() {
        let whole = file(&movie());
        assert_eq!(Movie::read(b""), None);
        for at in (0..whole.len()).step_by(7) {
            let _ = Movie::read(&whole[..at]);
            let mut odd = whole.clone();
            odd[at] ^= 0xff;
            let _ = Movie::read(&odd);
        }
        assert!(Movie::default().write(&mut Vec::new()).is_err());
    }
}
