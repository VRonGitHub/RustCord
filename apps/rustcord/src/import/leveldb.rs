//! Reads a few named entries out of Chromium's Local Storage, the LevelDB
//! folder where Discord's web app keeps what it doesn't sync: nothing is ever
//! written, and only the names asked for are looked at (the login is in there
//! too, and is none of an import's business).
//!
//! The format is LevelDB's own (`doc/table_format.md`, `doc/log_format.md`)
//! with Snappy-compressed blocks. Checksums aren't verified: a block that
//! doesn't parse is an error, and Discord may be writing the newest log.

use std::collections::HashMap;
use std::io::{Error, ErrorKind};
use std::path::Path;

/// A file over this size isn't one of Local Storage's (they are 2 MB or so).
const MAX_FILE: u64 = 64 * 1024 * 1024;
/// How large one decompressed block may claim to be.
const MAX_BLOCK: usize = 32 * 1024 * 1024;
const LOG_BLOCK: usize = 32 * 1024;

fn broken(what: &str) -> Error {
    Error::new(ErrorKind::InvalidData, format!("Discord's saved settings can't be read ({what})"))
}

/// Bytes being read from the front.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn little(&mut self, n: usize) -> Option<u64> {
        Some(self.take(n)?.iter().rev().fold(0, |v, b| v << 8 | *b as u64))
    }

    fn varint(&mut self) -> Option<usize> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            v |= u64::from(b & 127) << shift;
            if b < 128 {
                return usize::try_from(v).ok();
            }
        }
        None
    }

    /// A length, then that many bytes.
    fn sized(&mut self) -> Option<&'a [u8]> {
        let n = self.varint()?;
        self.take(n)
    }
}

/// Snappy's block format.
fn unsnappy(data: &[u8]) -> Option<Vec<u8>> {
    let mut b = Bytes(data);
    let len = b.varint().filter(|n| *n <= MAX_BLOCK)?;
    let mut out = Vec::with_capacity(len);
    while let Some(tag) = b.byte() {
        let (n, back) = match tag & 3 {
            0 => {
                let n = match (tag >> 2) as usize {
                    n @ 0..60 => n,
                    n => b.little(n - 59)? as usize,
                };
                out.extend_from_slice(b.take(n.checked_add(1)?)?);
                continue;
            }
            1 => (((tag >> 2) & 7) as usize + 4, (tag as usize >> 5) << 8 | b.byte()? as usize),
            2 => ((tag >> 2) as usize + 1, b.little(2)? as usize),
            _ => ((tag >> 2) as usize + 1, b.little(4)? as usize),
        };
        // (Byte by byte: a copy may run into what it is writing.)
        let from = out.len().checked_sub(back).filter(|_| back > 0)?;
        if out.len() + n > len {
            return None;
        }
        for i in from..from + n {
            out.push(out[i]);
        }
    }
    (out.len() == len).then_some(out)
}

/// The block at `offset`, `size` long, decompressed.
fn block(file: &[u8], offset: usize, size: usize) -> Option<Vec<u8>> {
    let data = file.get(offset..offset.checked_add(size)?)?;
    match file.get(offset + size)? {
        0 => Some(data.to_vec()),
        1 => unsnappy(data),
        _ => None,
    }
}

/// Every key and value of a block, in order.
fn entries(block: &[u8], mut each: impl FnMut(&[u8], &[u8]) -> Option<()>) -> Option<()> {
    let restarts = Bytes(block.get(block.len().checked_sub(4)?..)?).little(4)? as usize;
    let end = block.len().checked_sub(restarts.checked_add(1)?.checked_mul(4)?)?;
    let mut b = Bytes(&block[..end]);
    let mut key: Vec<u8> = Vec::new();
    while !b.0.is_empty() {
        let (shared, fresh, value) = (b.varint()?, b.varint()?, b.varint()?);
        if shared > key.len() {
            return None;
        }
        key.truncate(shared);
        key.extend_from_slice(b.take(fresh)?);
        each(&key, b.take(value)?)?;
    }
    Some(())
}

/// The names asked for, with the newest thing written under each.
struct Found<'a> {
    names: &'a [&'a str],
    /// (when: LevelDB's sequence number, its value or None once deleted).
    newest: HashMap<&'a str, (u64, Option<String>)>,
}

impl<'a> Found<'a> {
    fn see(&mut self, key: &[u8], seq: u64, value: Option<&[u8]>) {
        let Some(name) = self.name(key) else { return };
        if self.newest.get(name).is_none_or(|(s, _)| *s <= seq) {
            self.newest.insert(name, (seq, value.and_then(text)));
        }
    }

    /// `_https://discord.com\0` + the name, as one of the names asked for.
    fn name(&self, key: &[u8]) -> Option<&'a str> {
        let host = key.strip_prefix(b"_https://")?;
        let nul = host.iter().position(|b| *b == 0)?;
        if ![&b"discord.com"[..], b"ptb.discord.com", b"canary.discord.com"].contains(&&host[..nul]) {
            return None;
        }
        let name = host[nul + 1..].strip_prefix(&[1])?;
        self.names.iter().copied().find(|n| n.as_bytes() == name)
    }

    fn table(&mut self, file: &[u8]) -> Option<()> {
        // The footer: the metaindex's place, the index's, padding, a magic number.
        let mut footer = Bytes(file.get(file.len().checked_sub(48)?..)?);
        let (_, _, offset, size) = (footer.varint()?, footer.varint()?, footer.varint()?, footer.varint()?);
        entries(&block(file, offset, size)?, |_, place| {
            let mut place = Bytes(place);
            let (offset, size) = (place.varint()?, place.varint()?);
            entries(&block(file, offset, size)?, |key, value| {
                let (key, tail) = key.split_at_checked(key.len().checked_sub(8)?)?;
                let tail = Bytes(tail).little(8)?;
                self.see(key, tail >> 8, (tail & 255 == 1).then_some(value));
                Some(())
            })
        })
    }

    /// The log of the newest writes. Its end may be half written: reading
    /// stops there, as LevelDB's own does.
    fn log(&mut self, file: &[u8]) {
        let mut record: Vec<u8> = Vec::new();
        for block in file.chunks(LOG_BLOCK) {
            let mut b = Bytes(block);
            while b.0.len() >= 7 {
                let Some((_, len, kind)) = (|| Some((b.little(4)?, b.little(2)? as usize, b.byte()?)))() else { return };
                let Some(part) = b.take(len) else { return };
                match kind {
                    0 => break,
                    1 | 2 => record = part.to_vec(),
                    _ => record.extend_from_slice(part),
                }
                if matches!(kind, 1 | 4) {
                    self.writes(&record);
                }
            }
        }
    }

    fn writes(&mut self, record: &[u8]) -> Option<()> {
        let mut b = Bytes(record);
        let (seq, count) = (b.little(8)?, b.little(4)?);
        for i in 0..count {
            let put = b.byte()? == 1;
            let key = b.sized()?;
            let value = if put { Some(b.sized()?) } else { None };
            self.see(key, seq + i, value);
        }
        Some(())
    }
}

/// Chromium's string: Latin-1 or UTF-16, by its first byte.
fn text(value: &[u8]) -> Option<String> {
    let (kind, rest) = value.split_first()?;
    match kind {
        1 => Some(rest.iter().map(|b| *b as char).collect()),
        0 => String::from_utf16(&rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).ok(),
        _ => None,
    }
}

/// What Local Storage in `dir` holds for Discord under each of `names` (those
/// it has). Safe while Discord is running: files are only read.
pub fn read(dir: &Path, names: &[&str]) -> std::io::Result<HashMap<String, String>> {
    let mut found = Found { names, newest: HashMap::new() };
    let mut seen = false;
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let Some(kind) = path.extension().and_then(|e| e.to_str()).filter(|e| ["ldb", "sst", "log"].contains(e)) else { continue };
        let file = match std::fs::metadata(&path).and_then(|m| if m.len() > MAX_FILE { Err(broken("a file is far too large")) } else { std::fs::read(&path) }) {
            Ok(f) => f,
            // (Tidied away by a running Discord between listing and reading.)
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        seen = true;
        if kind == "log" {
            found.log(&file);
        } else {
            found.table(&file).ok_or_else(|| broken("a file is damaged"))?;
        }
    }
    if !seen {
        return Err(broken("the folder is empty"));
    }
    Ok(found.newest.into_iter().filter_map(|(name, (_, value))| Some((name.to_string(), value?))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        while n > 127 {
            out.push(n as u8 | 128);
            n >>= 7;
        }
        out.push(n as u8);
        out
    }

    fn key(name: &str) -> Vec<u8> {
        [b"_https://discord.com\0\x01", name.as_bytes()].concat()
    }

    fn latin(text: &str) -> Vec<u8> {
        [&[1], text.as_bytes()].concat()
    }

    /// One log record of writes: (key, value or None for a deletion).
    fn log(seq: u64, writes: &[(Vec<u8>, Option<Vec<u8>>)]) -> Vec<u8> {
        let mut r = [seq.to_le_bytes().as_slice(), &(writes.len() as u32).to_le_bytes()].concat();
        for (k, v) in writes {
            r.push(v.is_some() as u8);
            for part in [Some(k), v.as_ref()].into_iter().flatten() {
                r.extend(varint(part.len()));
                r.extend(part);
            }
        }
        [&[0; 4], (r.len() as u16).to_le_bytes().as_slice(), &[1], &r].concat()
    }

    /// A block of (key, value), every key whole.
    fn plain_block(pairs: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
        let mut b = Vec::new();
        for (k, v) in pairs {
            b.extend([varint(0), varint(k.len()), varint(v.len())].concat());
            b.extend(k);
            b.extend(v);
        }
        b.extend(0u32.to_le_bytes());
        b.extend(1u32.to_le_bytes());
        b
    }

    /// A table of one block, `packed` by Snappy (as one literal).
    fn table(seq: u64, pairs: &[(Vec<u8>, Vec<u8>)], packed: bool) -> Vec<u8> {
        let internal: Vec<_> = pairs.iter().map(|(k, v)| ([k.as_slice(), &(seq << 8 | 1).to_le_bytes()].concat(), v.clone())).collect();
        let raw = plain_block(&internal);
        let data = if packed { [varint(raw.len()), vec![61 << 2], ((raw.len() - 1) as u16).to_le_bytes().to_vec(), raw].concat() } else { raw };
        let mut file = data.clone();
        file.extend([packed as u8, 0, 0, 0, 0]);
        let index_at = file.len();
        let index = plain_block(&[(b"z".to_vec(), [varint(0), varint(data.len())].concat())]);
        file.extend(&index);
        file.extend([0; 5]);
        let mut footer = [varint(0), varint(0), varint(index_at), varint(index.len())].concat();
        footer.resize(48, 0);
        file.extend(footer);
        file
    }

    fn read_files(files: &[(&str, Vec<u8>)], names: &[&str]) -> std::io::Result<HashMap<String, String>> {
        let dir = tempfile::tempdir().unwrap();
        for (name, data) in files {
            std::fs::write(dir.path().join(name), data).unwrap();
        }
        read(dir.path(), names)
    }

    #[test]
    fn the_newest_write_wins_wherever_it_is() {
        for packed in [false, true] {
            let old = table(5, &[(key("A"), latin("old")), (key("B"), latin("b")), (key("Gone"), latin("x"))], packed);
            let new = log(9, &[(key("A"), Some(latin("new"))), (key("Gone"), None)]);
            let got = read_files(&[("000005.ldb", old), ("000006.log", new), ("LOCK", vec![])], &["A", "B", "Gone", "Never"]).unwrap();
            assert_eq!(got, HashMap::from([("A".into(), "new".into()), ("B".into(), "b".into())]), "packed: {packed}");
        }
    }

    #[test]
    fn only_what_was_asked_for_is_given() {
        let other = b"_https://example.com\0\x01A".to_vec();
        let got = read_files(&[("1.log", log(1, &[(key("token"), Some(latin("secret"))), (other, Some(latin("not Discord's"))), (key("AB"), Some(latin("no")))]))], &["A"]).unwrap();
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn both_kinds_of_text() {
        let wide = [vec![0], "é — 日本".encode_utf16().flat_map(u16::to_le_bytes).collect()].concat();
        let got = read_files(&[("1.log", log(1, &[(key("A"), Some(wide)), (key("B"), Some(vec![1, 0xe9]))]))], &["A", "B"]).unwrap();
        assert_eq!((got["A"].as_str(), got["B"].as_str()), ("é — 日本", "é"));
    }

    #[test]
    fn a_log_cut_short_keeps_what_came_before() {
        let whole = log(1, &[(key("A"), Some(latin("one")))]);
        let mut both = [whole.clone(), log(2, &[(key("A"), Some(latin("two")))])].concat();
        both.truncate(whole.len() + 12);
        assert_eq!(read_files(&[("1.log", both)], &["A"]).unwrap()["A"], "one");
    }

    #[test]
    fn a_damaged_or_empty_folder_is_an_error() {
        let whole = table(5, &[(key("A"), latin("a"))], true);
        for cut in [10, 47, whole.len() - 1] {
            assert!(read_files(&[("1.ldb", whole[..cut].to_vec())], &["A"]).is_err(), "cut at {cut}");
        }
        let mut wrong = whole.clone();
        wrong[1] = 0xff;
        assert!(read_files(&[("1.ldb", wrong)], &["A"]).is_err());
        assert!(read_files(&[], &["A"]).is_err());
        assert!(read(Path::new("/no/such/folder"), &["A"]).is_err());
    }

    #[test]
    fn snappys_copies() {
        // "abcd", then 8 bytes from 4 back (running into itself), then 3 from 1 back.
        let data = [varint(15), vec![3 << 2], b"abcd".to_vec(), vec![(8 - 4) << 2 | 1, 4], vec![2 << 2 | 2, 1, 0]].concat();
        assert_eq!(unsnappy(&data).unwrap(), b"abcdabcdabcdddd");
        assert!(unsnappy(&[4, 1, 9]).is_none(), "a copy from before the start");
        assert!(unsnappy(&[200, 200, 200, 200, 1, 0]).is_none(), "a size no block has");
    }

    /// This computer's own Vesktop, if there is one (`--ignored`): prints how
    /// much there is under each name, never what.
    #[test]
    #[ignore]
    fn on_this_computer() {
        let dir = directories::BaseDirs::new().unwrap().config_dir().join("vesktop/sessionData/Local Storage/leveldb");
        let got = read(&dir, super::super::STORES).unwrap();
        for name in super::super::STORES {
            println!("{name}: {:?} characters", got.get(*name).map(String::len));
        }
    }
}
