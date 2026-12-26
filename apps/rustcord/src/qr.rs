//! A small QR code encoder (ISO 18004: byte mode, error correction M,
//! versions 1–10), for the code an authenticator app scans.

/// Per version: error correction bytes per block, then (blocks, data bytes
/// each) twice.
const BLOCKS: [(usize, usize, usize, usize, usize); 10] = [
    (10, 1, 16, 0, 0),
    (16, 1, 28, 0, 0),
    (26, 1, 44, 0, 0),
    (18, 2, 32, 0, 0),
    (24, 2, 43, 0, 0),
    (16, 4, 27, 0, 0),
    (18, 4, 31, 0, 0),
    (22, 2, 38, 2, 39),
    (22, 3, 36, 2, 37),
    (26, 4, 43, 1, 44),
];

/// Where the alignment patterns' centres are, per version.
const ALIGN: [&[usize]; 10] = [&[], &[6, 18], &[6, 22], &[6, 26], &[6, 30], &[6, 34], &[6, 22, 38], &[6, 24, 42], &[6, 26, 46], &[6, 28, 50]];

/// The modules, `true` dark, row by row; no quiet zone.
pub struct Code {
    pub size: usize,
    pub dark: Vec<bool>,
}

/// `text` as a QR code; `None` if it's longer than version 10 holds.
pub fn encode(text: &[u8]) -> Option<Code> {
    let version = (1..=10).find(|&v| {
        let (_, n1, d1, n2, d2) = BLOCKS[v - 1];
        let header = if v < 10 { 12 } else { 20 };
        header + text.len() * 8 <= (n1 * d1 + n2 * d2) * 8
    })?;
    let data = interleave(version, &data_bytes(version, text));
    let mut base = Grid::new(version);
    base.patterns(version);
    base.data(&data);
    // The mask that leaves the fewest shapes a scanner trips on.
    (0..8)
        .map(|mask| {
            let mut g = base.clone();
            g.mask(mask);
            g.format(mask);
            g
        })
        .min_by_key(Grid::penalty)
        .map(|g| Code { size: g.size, dark: g.dark })
}

/// The mode, length, text, terminator and padding.
fn data_bytes(version: usize, text: &[u8]) -> Vec<u8> {
    let (_, n1, d1, n2, d2) = BLOCKS[version - 1];
    let capacity = n1 * d1 + n2 * d2;
    let mut bits = Vec::with_capacity(capacity * 8);
    let push = |bits: &mut Vec<bool>, value: usize, len: usize| bits.extend((0..len).rev().map(|i| value >> i & 1 == 1));
    push(&mut bits, 4, 4);
    push(&mut bits, text.len(), if version < 10 { 8 } else { 16 });
    for &b in text {
        push(&mut bits, b.into(), 8);
    }
    let end = (capacity * 8 - bits.len()).min(4);
    push(&mut bits, 0, end);
    let mut out: Vec<u8> = bits.chunks(8).map(|c| c.iter().enumerate().fold(0, |b, (i, &on)| b | u8::from(on) << (7 - i))).collect();
    for pad in [0xEC, 0x11].into_iter().cycle() {
        if out.len() >= capacity {
            break;
        }
        out.push(pad);
    }
    out
}

/// Split into blocks, add each block's error correction, and take a byte of
/// each in turn.
fn interleave(version: usize, data: &[u8]) -> Vec<u8> {
    let (ec, n1, d1, n2, d2) = BLOCKS[version - 1];
    let mut blocks = Vec::new();
    let mut rest = data;
    for len in std::iter::repeat_n(d1, n1).chain(std::iter::repeat_n(d2, n2)) {
        let (block, after) = rest.split_at(len);
        blocks.push((block, correction(block, ec)));
        rest = after;
    }
    let mut out = Vec::new();
    for i in 0..d1.max(d2) {
        out.extend(blocks.iter().filter_map(|b| b.0.get(i)));
    }
    for i in 0..ec {
        out.extend(blocks.iter().map(|b| b.1[i]));
    }
    out
}

/// Multiplication in GF(256) with QR's polynomial x^8+x^4+x^3+x^2+1.
fn multiply(a: u8, b: u8) -> u8 {
    let mut r = 0u16;
    for i in (0..8).rev() {
        r = (r << 1) ^ ((r >> 7) * 0x11D);
        r ^= u16::from(b >> i & 1) * u16::from(a);
    }
    r as u8
}

/// Reed–Solomon: `n` check bytes for `data`.
fn correction(data: &[u8], n: usize) -> Vec<u8> {
    // The generator (x-1)(x-2)…(x-2^(n-1)), its leading 1 left out.
    let mut generator = vec![0u8; n];
    generator[n - 1] = 1;
    let mut root = 1u8;
    for _ in 0..n {
        for j in 0..n {
            generator[j] = multiply(generator[j], root);
            if j + 1 < n {
                generator[j] ^= generator[j + 1];
            }
        }
        root = multiply(root, 2);
    }
    let mut rem = vec![0u8; n];
    for &b in data {
        let factor = b ^ rem.remove(0);
        rem.push(0);
        for (r, &g) in rem.iter_mut().zip(&generator) {
            *r ^= multiply(g, factor);
        }
    }
    rem
}

/// `value` with the remainder of its division by `poly` appended (BCH).
fn bch(value: u32, poly: u32) -> u32 {
    let degree = 31 - poly.leading_zeros();
    let mut rem = value << degree;
    while rem >> degree != 0 {
        rem ^= poly << (31 - rem.leading_zeros() - degree);
    }
    value << degree | rem
}

#[derive(Clone)]
struct Grid {
    size: usize,
    dark: Vec<bool>,
    /// Modules that belong to a pattern: no data, no mask.
    fixed: Vec<bool>,
}

impl Grid {
    fn new(version: usize) -> Self {
        let size = 17 + 4 * version;
        Self { size, dark: vec![false; size * size], fixed: vec![false; size * size] }
    }

    fn set(&mut self, x: usize, y: usize, dark: bool) {
        let i = y * self.size + x;
        (self.dark[i], self.fixed[i]) = (dark, true);
    }

    /// Finders, timing, alignment, version, and the room for the format.
    fn patterns(&mut self, version: usize) {
        let n = self.size;
        for i in 0..n {
            self.set(i, 6, i % 2 == 0);
            self.set(6, i, i % 2 == 0);
        }
        for (cx, cy) in [(3, 3), (n - 4, 3), (3, n - 4)] {
            for dy in -4i32..=4 {
                for dx in -4i32..=4 {
                    let (x, y) = (cx as i32 + dx, cy as i32 + dy);
                    let ring = dx.abs().max(dy.abs());
                    if x >= 0 && y >= 0 && x < n as i32 && y < n as i32 {
                        self.set(x as usize, y as usize, ring != 2 && ring != 4);
                    }
                }
            }
        }
        let at = ALIGN[version - 1];
        let last = at.last().copied().unwrap_or(0);
        for &cy in at {
            for &cx in at {
                // (Not over the finders.)
                if (cx == 6 && (cy == 6 || cy == last)) || (cy == 6 && cx == last) {
                    continue;
                }
                for y in cy - 2..=cy + 2 {
                    for x in cx - 2..=cx + 2 {
                        self.set(x, y, x.abs_diff(cx).max(y.abs_diff(cy)) != 1);
                    }
                }
            }
        }
        if version >= 7 {
            let bits = bch(version as u32, 0x1F25);
            for i in 0..18 {
                let on = bits >> i & 1 == 1;
                self.set(n - 11 + i % 3, i / 3, on);
                self.set(i / 3, n - 11 + i % 3, on);
            }
        }
        self.format(0);
    }

    fn format(&mut self, mask: u32) {
        // (Error correction M is 00 before the mask's three bits.)
        let bits = bch(mask, 0x537) ^ 0x5412;
        let bit = |i: usize| bits >> i & 1 == 1;
        let n = self.size;
        for i in 0..6 {
            self.set(8, i, bit(i));
        }
        self.set(8, 7, bit(6));
        self.set(8, 8, bit(7));
        self.set(7, 8, bit(8));
        for i in 9..15 {
            self.set(14 - i, 8, bit(i));
        }
        for i in 0..8 {
            self.set(n - 1 - i, 8, bit(i));
        }
        for i in 8..15 {
            self.set(8, n - 15 + i, bit(i));
        }
        self.set(8, n - 8, true);
    }

    /// The bytes, in two-module columns from the right, up and down in turn.
    fn data(&mut self, bytes: &[u8]) {
        let n = self.size;
        let mut i = 0;
        let mut right = n - 1;
        let mut up = true;
        while right > 0 {
            if right == 6 {
                right -= 1;
            }
            for step in 0..n {
                let y = if up { n - 1 - step } else { step };
                for x in [right, right - 1] {
                    let at = y * n + x;
                    if !self.fixed[at] {
                        self.dark[at] = bytes.get(i / 8).is_some_and(|b| b >> (7 - i % 8) & 1 == 1);
                        i += 1;
                    }
                }
            }
            up = !up;
            right = right.saturating_sub(2);
        }
    }

    fn mask(&mut self, mask: u32) {
        for y in 0..self.size {
            for x in 0..self.size {
                let flip = match mask {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => x * y % 2 + x * y % 3 == 0,
                    6 => (x * y % 2 + x * y % 3) % 2 == 0,
                    _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
                };
                let i = y * self.size + x;
                self.dark[i] ^= flip && !self.fixed[i];
            }
        }
    }

    /// The standard's score: long runs, 2×2 blocks, finder look-alikes and
    /// too much of one colour.
    fn penalty(&self) -> usize {
        let n = self.size;
        let row = |y: usize, x: usize| self.dark[y * n + x];
        let column = |x: usize, y: usize| self.dark[y * n + x];
        let mut score = 0;
        for line in 0..n {
            for at in [&row as &dyn Fn(usize, usize) -> bool, &column] {
                let mut run = 0;
                let mut last = None;
                let mut window = 0u32;
                for i in 0..n {
                    let d = at(line, i);
                    run = if last == Some(d) { run + 1 } else { 1 };
                    last = Some(d);
                    score += match run {
                        5 => 3,
                        r if r > 5 => 1,
                        _ => 0,
                    };
                    window = (window << 1 | u32::from(d)) & 0x7FF;
                    if i >= 10 && (window == 0b101_1101_0000 || window == 0b000_0101_1101) {
                        score += 40;
                    }
                }
            }
        }
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let d = row(y, x);
                if row(y, x + 1) == d && row(y + 1, x) == d && row(y + 1, x + 1) == d {
                    score += 3;
                }
            }
        }
        let percent = self.dark.iter().filter(|d| **d).count() * 100 / (n * n);
        score + percent.abs_diff(50) / 5 * 10
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_bytes_match_the_published_example() {
        // "HELLO WORLD" as version 1-M (the usual worked example).
        let data = [32, 91, 11, 120, 209, 114, 220, 77, 67, 64, 236, 17, 236, 17, 236, 17];
        assert_eq!(correction(&data, 10), [196, 35, 39, 119, 235, 215, 231, 226, 93, 23]);
        // Format bits of M with mask 0, and version 7's, from the standard.
        assert_eq!(bch(0, 0x537) ^ 0x5412, 0x5412);
        assert_eq!(bch(7, 0x1F25), 0x07C94);
    }

    #[test]
    fn the_smallest_version_that_fits_is_used() {
        assert_eq!(encode(b"hi").map(|c| c.size), Some(21));
        assert_eq!(encode(&[b'a'; 100]).map(|c| c.size), Some(41));
        assert_eq!(encode(&[b'a'; 213]).map(|c| c.size), Some(57));
        assert!(encode(&[b'a'; 214]).is_none());
    }

    /// Writes codes as PBM pictures for a scanner to read back (by hand).
    #[test]
    #[ignore = "writes files for zbarimg"]
    fn write_pictures() {
        let dir = std::path::PathBuf::from(std::env::var("QR_OUT").unwrap());
        for len in [1usize, 20, 60, 100, 140, 180, 213] {
            let text: String = "otpauth://totp/Discord:someone@example.com?secret=ABCDEFGH234567&issuer=Discord".chars().cycle().take(len).collect();
            let c = encode(text.as_bytes()).unwrap();
            let side = c.size + 8;
            let mut out = format!("P1\n{side} {side}\n");
            for y in 0..side {
                for x in 0..side {
                    let on = x >= 4 && y >= 4 && x < c.size + 4 && y < c.size + 4 && c.dark[(y - 4) * c.size + x - 4];
                    out.push(if on { '1' } else { '0' });
                    out.push(' ');
                }
                out.push('\n');
            }
            std::fs::write(dir.join(format!("{len}.pbm")), out).unwrap();
            std::fs::write(dir.join(format!("{len}.txt")), text).unwrap();
        }
    }
}
