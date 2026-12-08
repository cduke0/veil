//! From a grid of modules to the bytes a QR code holds.
//!
//! Every step tolerates damage so that a code that is only partly readable
//! still says what it is: blocks are corrected one by one, a block that
//! can't be corrected keeps its codewords as read, and segments are parsed
//! until the data stops making sense. The result says whether it is
//! complete.
//!
//! The payload is screen content: it lives in memory only for as long as
//! it takes to classify it and is never logged (no `Debug` with content).

use super::rs;
use super::tables::{self, Blocks, Level};

/// A square of modules, `true` = dark, row by row.
pub(crate) struct Grid {
    pub size: usize,
    pub bits: Vec<bool>,
}

impl Grid {
    #[inline]
    pub(crate) fn get(&self, x: usize, y: usize) -> bool {
        self.bits[y * self.size + x]
    }

    /// The same grid with rows and columns swapped (some codes are drawn
    /// mirrored).
    fn transposed(&self) -> Grid {
        let n = self.size;
        let mut bits = vec![false; n * n];
        for y in 0..n {
            for x in 0..n {
                bits[x * n + y] = self.get(x, y);
            }
        }
        Grid { size: n, bits }
    }
}

/// What a grid held.
pub(crate) struct Payload {
    /// The decoded bytes (byte segments as they are, numeric and
    /// alphanumeric segments as ASCII). Possibly cut short.
    pub bytes: Vec<u8>,
    /// Every block was corrected and the segments parsed to their end.
    pub complete: bool,
    /// Blocks that came out valid, for choosing between two readings.
    blocks_ok: usize,
}

impl std::fmt::Debug for Payload {
    // Never print what a code holds.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Payload({} bytes, complete: {})",
            self.bytes.len(),
            self.complete
        )
    }
}

/// Read a grid. `None` when it has no readable format information (not a
/// QR code, or too damaged to say anything).
pub(crate) fn decode(grid: &Grid) -> Option<Payload> {
    let first = decode_as(grid);
    if first.as_ref().is_some_and(|p| p.complete) {
        return first;
    }
    let mirrored = decode_as(&grid.transposed());
    match (first, mirrored) {
        (Some(a), Some(b)) => Some(if (b.complete, b.blocks_ok) > (a.complete, a.blocks_ok) {
            b
        } else {
            a
        }),
        (a, b) => a.or(b),
    }
}

fn decode_as(grid: &Grid) -> Option<Payload> {
    let n = grid.size;
    if !(21..=177).contains(&n) || !(n - 17).is_multiple_of(4) {
        return None;
    }
    let version = (n - 17) / 4;
    let (level, mask) = read_format(grid)?;
    let codewords = read_codewords(grid, version, mask);
    let blocks = Blocks::of(version, level);
    let (data, blocks_ok) = correct_blocks(&codewords, &blocks);
    let (bytes, parsed) = parse_segments(&data, version);
    Some(Payload {
        bytes,
        complete: blocks_ok == blocks.count && parsed,
        blocks_ok,
    })
}

/// Level and mask from the better of the two format information copies.
fn read_format(grid: &Grid) -> Option<(Level, u32)> {
    let n = grid.size;
    let bit = |x: usize, y: usize| u32::from(grid.get(x, y));
    let mut first = 0u32;
    for i in 0..=5 {
        first |= bit(8, i) << i;
    }
    first |= bit(8, 7) << 6;
    first |= bit(8, 8) << 7;
    first |= bit(7, 8) << 8;
    for i in 9..15 {
        first |= bit(14 - i, 8) << i;
    }
    let mut second = 0u32;
    for i in 0..8 {
        second |= bit(n - 1 - i, 8) << i;
    }
    for i in 8..15 {
        second |= bit(8, n - 15 + i) << i;
    }
    let a = tables::nearest_format(first);
    let b = tables::nearest_format(second);
    let best = match (a, b) {
        (Some(a), Some(b)) => {
            if b.2 < a.2 {
                b
            } else {
                a
            }
        }
        (a, b) => a.or(b)?,
    };
    Some((best.0, best.1))
}

/// Which modules are function patterns (not data) in a version.
pub(crate) fn function_map(version: usize) -> Vec<bool> {
    let n = tables::size(version);
    let mut map = vec![false; n * n];
    let mut mark = |x0: usize, y0: usize, w: usize, h: usize| {
        for y in y0..(y0 + h).min(n) {
            for x in x0..(x0 + w).min(n) {
                map[y * n + x] = true;
            }
        }
    };
    // Finder patterns with their separators, and the format areas.
    mark(0, 0, 9, 9);
    mark(n - 8, 0, 8, 9);
    mark(0, n - 8, 9, 8);
    // Timing patterns.
    mark(6, 0, 1, n);
    mark(0, 6, n, 1);
    // Alignment patterns, except where they would overlap a finder.
    let pos = tables::alignment_positions(version);
    let last = pos.len().saturating_sub(1);
    for (i, &cy) in pos.iter().enumerate() {
        for (j, &cx) in pos.iter().enumerate() {
            let corner = (i == 0 && j == 0) || (i == 0 && j == last) || (i == last && j == 0);
            if !corner {
                mark(cx - 2, cy - 2, 5, 5);
            }
        }
    }
    // Version information.
    if version >= 7 {
        mark(n - 11, 0, 3, 6);
        mark(0, n - 11, 6, 3);
    }
    map
}

/// The codewords in placement order (still interleaved), mask removed.
fn read_codewords(grid: &Grid, version: usize, mask: u32) -> Vec<u8> {
    let n = grid.size;
    let function = function_map(version);
    let total = tables::raw_data_modules(version) / 8;
    let mut out = vec![0u8; total];
    let mut i = 0usize;
    let mut right = n as isize - 1;
    while right >= 1 {
        if right == 6 {
            right = 5;
        }
        let upward = ((right + 1) & 2) == 0;
        for vert in 0..n {
            for j in 0..2 {
                let x = (right - j) as usize;
                let y = if upward { n - 1 - vert } else { vert };
                if !function[y * n + x] && i < total * 8 {
                    if grid.get(x, y) ^ tables::masked(mask, x, y) {
                        out[i >> 3] |= 0x80 >> (i & 7);
                    }
                    i += 1;
                }
            }
        }
        right -= 2;
    }
    out
}

/// Undo the interleaving, correct each block, and return the data
/// codewords in order, plus how many blocks came out valid.
fn correct_blocks(codewords: &[u8], b: &Blocks) -> (Vec<u8>, usize) {
    let mut blocks: Vec<Vec<u8>> = (0..b.count)
        .map(|j| Vec::with_capacity(b.data_len(j) + b.ecc))
        .collect();
    let mut it = codewords.iter().copied();
    for i in 0..=b.short_data {
        for (j, block) in blocks.iter_mut().enumerate() {
            if i < b.data_len(j)
                && let Some(c) = it.next()
            {
                block.push(c);
            }
        }
    }
    for _ in 0..b.ecc {
        for block in blocks.iter_mut() {
            if let Some(c) = it.next() {
                block.push(c);
            }
        }
    }
    let mut ok = 0;
    let mut data = Vec::with_capacity(b.data_total());
    for (j, mut block) in blocks.into_iter().enumerate() {
        if rs::correct(&mut block, b.ecc) {
            ok += 1;
        }
        data.extend_from_slice(&block[..b.data_len(j).min(block.len())]);
    }
    (data, ok)
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn remaining(&self) -> usize {
        self.data.len() * 8 - self.pos
    }

    fn take(&mut self, n: usize) -> Option<u32> {
        if n > self.remaining() || n > 32 {
            return None;
        }
        let mut v = 0u32;
        for _ in 0..n {
            let byte = self.data[self.pos >> 3];
            v = (v << 1) | u32::from((byte >> (7 - (self.pos & 7))) & 1);
            self.pos += 1;
        }
        Some(v)
    }
}

/// Segments to bytes. Stops at the terminator, at the end of the data, or
/// at the first thing that doesn't parse (then not complete).
fn parse_segments(data: &[u8], version: usize) -> (Vec<u8>, bool) {
    const ALNUM: &[u8; 45] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";
    let mut out = Vec::new();
    let mut bits = Bits { data, pos: 0 };
    loop {
        if bits.remaining() < 4 {
            return (out, true);
        }
        let Some(mode) = bits.take(4) else {
            return (out, true);
        };
        match mode {
            0 => return (out, true),
            1 => {
                let Some(mut count) = bits.take(tables::count_bits(1, version)) else {
                    return (out, false);
                };
                while count > 0 {
                    let digits = count.min(3);
                    let Some(v) = bits.take([0, 4, 7, 10][digits as usize]) else {
                        return (out, false);
                    };
                    if v >= 10u32.pow(digits) {
                        return (out, false);
                    }
                    let s = format!("{v:0width$}", width = digits as usize);
                    out.extend_from_slice(s.as_bytes());
                    count -= digits;
                }
            }
            2 => {
                let Some(mut count) = bits.take(tables::count_bits(2, version)) else {
                    return (out, false);
                };
                while count >= 2 {
                    let Some(v) = bits.take(11) else {
                        return (out, false);
                    };
                    let (a, b) = ((v / 45) as usize, (v % 45) as usize);
                    if a >= 45 {
                        return (out, false);
                    }
                    out.push(ALNUM[a]);
                    out.push(ALNUM[b]);
                    count -= 2;
                }
                if count == 1 {
                    let Some(v) = bits.take(6) else {
                        return (out, false);
                    };
                    if v >= 45 {
                        return (out, false);
                    }
                    out.push(ALNUM[v as usize]);
                }
            }
            4 => {
                let Some(count) = bits.take(tables::count_bits(4, version)) else {
                    return (out, false);
                };
                for _ in 0..count {
                    let Some(v) = bits.take(8) else {
                        return (out, false);
                    };
                    out.push(v as u8);
                }
            }
            8 => {
                // Kanji: what it says doesn't matter here, only that the
                // parse goes on; each character stands as one '?'.
                let Some(count) = bits.take(tables::count_bits(8, version)) else {
                    return (out, false);
                };
                for _ in 0..count {
                    if bits.take(13).is_none() {
                        return (out, false);
                    }
                    out.push(b'?');
                }
            }
            7 => {
                // ECI designator: 1, 2 or 3 bytes.
                let Some(first) = bits.take(8) else {
                    return (out, false);
                };
                let more = if first & 0x80 == 0 {
                    0
                } else if first & 0xC0 == 0x80 {
                    8
                } else {
                    16
                };
                if bits.take(more).is_none() {
                    return (out, false);
                }
            }
            3 => {
                // Structured append header.
                if bits.take(16).is_none() {
                    return (out, false);
                }
            }
            5 => {}
            9 => {
                if bits.take(8).is_none() {
                    return (out, false);
                }
            }
            _ => return (out, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_parse_and_stop_at_damage() {
        // Byte mode "hi", then terminator.
        let data = [0b0100_0000, 0b0010_0110, 0b1000_0110, 0b1001_0000, 0];
        let (bytes, ok) = parse_segments(&data, 1);
        assert_eq!(bytes, b"hi");
        assert!(ok);
        // Numeric "123": mode 0001, count 0000000011, 1111011.
        let data = [0b0001_0000, 0b0000_1100, 0b0111_1011, 0];
        let (bytes, ok) = parse_segments(&data, 1);
        assert_eq!(bytes, b"123");
        assert!(ok);
        // An unknown mode stops the parse, keeping what came before.
        let data = [0b0100_0000, 0b0001_0110, 0b1000_1111, 0b0000_0000];
        let (bytes, ok) = parse_segments(&data, 1);
        assert_eq!(bytes, b"h");
        assert!(!ok);
        // A count running past the data: cut short.
        let data = [0b0100_1111, 0b1111_0110, 0b1000_0110];
        let (bytes, ok) = parse_segments(&data, 1);
        assert_eq!(bytes, b"h");
        assert!(!ok);
    }

    #[test]
    fn payload_debug_hides_content() {
        let p = Payload {
            bytes: b"https://example.test/secret".to_vec(),
            complete: true,
            blocks_ok: 1,
        };
        let s = format!("{p:?}");
        assert!(!s.contains("example"));
        assert!(s.contains("27 bytes"));
    }

    #[test]
    fn rejects_grids_of_impossible_size() {
        let g = Grid {
            size: 22,
            bits: vec![false; 22 * 22],
        };
        assert!(decode(&g).is_none());
    }
}
