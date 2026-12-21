// SPDX-License-Identifier: MIT
//! Minimal streaming ZIP writer (raw deflate via `flate2`) for Forum `HtmlZip` exports.
//! Enforces 32-bit ZIP limits (< 4 GiB total/entry, < 65,535 files).

use flate2::{write::DeflateEncoder, Compression, Crc};
use std::io::{self, Write};

const MAX_U32: u64 = u32::MAX as u64;
const MAX_ENTRIES: usize = u16::MAX as usize;

struct Entry {
    name: Vec<u8>,
    crc: u32,
    compressed_len: u32,
    uncompressed_len: u32,
    local_offset: u32,
}

pub(super) struct ZipWriter<W: Write> {
    out: W,
    offset: u64,
    entries: Vec<Entry>,
}

impl<W: Write> ZipWriter<W> {
    pub(super) fn new(out: W) -> Self {
        Self { out, offset: 0, entries: Vec::new() }
    }

    /// Compress and append one file entry with UTF-8 `name`.
    pub(super) fn add_file(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        if self.entries.len() >= MAX_ENTRIES {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Too many files for a standard ZIP archive."));
        }
        if data.len() as u64 > MAX_U32 || self.offset > MAX_U32 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Export exceeds the 4 GB standard ZIP limit."));
        }
        let name_bytes = name.as_bytes();
        if name_bytes.len() > u16::MAX as usize {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "ZIP entry name is too long."));
        }

        let mut crc = Crc::new();
        crc.update(data);
        let crc_val = crc.sum();

        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data)?;
        let compressed = encoder.finish()?;
        if compressed.len() as u64 > MAX_U32 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Compressed entry exceeds 4 GB."));
        }

        let local_offset = self.offset as u32;
        let compressed_len = compressed.len() as u32;
        let uncompressed_len = data.len() as u32;

        // Local file header (method 8 = deflate, flag bit 11 = UTF-8 names).
        self.write_all(&0x0403_4b50u32.to_le_bytes())?;
        self.write_all(&20u16.to_le_bytes())?; // version needed
        self.write_all(&(1u16 << 11).to_le_bytes())?; // UTF-8
        self.write_all(&8u16.to_le_bytes())?; // deflate
        self.write_all(&0u16.to_le_bytes())?; // mod time
        self.write_all(&0x0021u16.to_le_bytes())?; // mod date (1980-01-01)
        self.write_all(&crc_val.to_le_bytes())?;
        self.write_all(&compressed_len.to_le_bytes())?;
        self.write_all(&uncompressed_len.to_le_bytes())?;
        self.write_all(&(name_bytes.len() as u16).to_le_bytes())?;
        self.write_all(&0u16.to_le_bytes())?; // extra len
        self.write_all(name_bytes)?;
        self.write_all(&compressed)?;

        self.entries.push(Entry {
            name: name_bytes.to_vec(),
            crc: crc_val,
            compressed_len,
            uncompressed_len,
            local_offset,
        });
        Ok(())
    }

    /// Write central directory and end-of-central-directory record, returning the inner writer.
    pub(super) fn finish(mut self) -> io::Result<W> {
        if self.offset > MAX_U32 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Export exceeds the 4 GB standard ZIP limit."));
        }
        let cd_start = self.offset as u32;
        let mut cd_size: u64 = 0;

        let entries = std::mem::take(&mut self.entries);
        for e in &entries {
            let mut rec = Vec::with_capacity(46 + e.name.len());
            rec.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            rec.extend_from_slice(&20u16.to_le_bytes()); // version made by
            rec.extend_from_slice(&20u16.to_le_bytes()); // version needed
            rec.extend_from_slice(&(1u16 << 11).to_le_bytes()); // UTF-8
            rec.extend_from_slice(&8u16.to_le_bytes()); // deflate
            rec.extend_from_slice(&0u16.to_le_bytes()); // mod time
            rec.extend_from_slice(&0x0021u16.to_le_bytes()); // mod date
            rec.extend_from_slice(&e.crc.to_le_bytes());
            rec.extend_from_slice(&e.compressed_len.to_le_bytes());
            rec.extend_from_slice(&e.uncompressed_len.to_le_bytes());
            rec.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            rec.extend_from_slice(&0u16.to_le_bytes()); // extra len
            rec.extend_from_slice(&0u16.to_le_bytes()); // comment len
            rec.extend_from_slice(&0u16.to_le_bytes()); // disk number
            rec.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            rec.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            rec.extend_from_slice(&e.local_offset.to_le_bytes());
            rec.extend_from_slice(&e.name);
            cd_size += rec.len() as u64;
            self.write_all(&rec)?;
        }
        if cd_size > MAX_U32 || self.offset > MAX_U32 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Export exceeds the 4 GB standard ZIP limit."));
        }
        let count = entries.len() as u16;
        self.write_all(&0x0605_4b50u32.to_le_bytes())?;
        self.write_all(&0u16.to_le_bytes())?; // disk
        self.write_all(&0u16.to_le_bytes())?; // cd disk
        self.write_all(&count.to_le_bytes())?;
        self.write_all(&count.to_le_bytes())?;
        self.write_all(&(cd_size as u32).to_le_bytes())?;
        self.write_all(&cd_start.to_le_bytes())?;
        self.write_all(&0u16.to_le_bytes())?; // comment len
        self.out.flush()?;
        Ok(self.out)
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.write_all(bytes)?;
        self.offset += bytes.len() as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::DeflateDecoder;
    use std::io::Read;

    #[test]
    fn round_trips_deflated_entries_with_valid_headers_and_crc() {
        let mut buf = Vec::new();
        {
            let mut z = ZipWriter::new(&mut buf);
            z.add_file("index.html", b"<h1>Forum</h1>").unwrap();
            z.add_file("posts/1_hello.html", b"hello world hello world hello world").unwrap();
            z.finish().unwrap();
        }
        assert_eq!(&buf[0..4], &0x0403_4b50u32.to_le_bytes());
        let name_len = u16::from_le_bytes([buf[26], buf[27]]) as usize;
        let comp_len = u32::from_le_bytes([buf[18], buf[19], buf[20], buf[21]]) as usize;
        let stored_crc = u32::from_le_bytes([buf[14], buf[15], buf[16], buf[17]]);
        assert_eq!(&buf[30..30 + name_len], b"index.html");
        let comp = &buf[30 + name_len..30 + name_len + comp_len];
        let mut decoded = Vec::new();
        DeflateDecoder::new(comp).read_to_end(&mut decoded).unwrap();
        assert_eq!(decoded, b"<h1>Forum</h1>");
        let mut crc = Crc::new();
        crc.update(&decoded);
        assert_eq!(crc.sum(), stored_crc);
        assert!(buf.windows(4).any(|w| w == 0x0201_4b50u32.to_le_bytes()));
        assert!(buf.windows(4).any(|w| w == 0x0605_4b50u32.to_le_bytes()));
    }
}
