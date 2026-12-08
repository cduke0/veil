//! Fixed facts about QR code versions (ISO/IEC 18004): how the codewords
//! are split into blocks, where the alignment patterns sit, and the format
//! information words. Checked against an encoder in `tests.rs` for every
//! version and level.

/// Error correction level, in the order the tables use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Level {
    L = 0,
    M = 1,
    Q = 2,
    H = 3,
}

impl Level {
    /// The two bits the format information uses for this level.
    fn format_bits(self) -> u32 {
        match self {
            Level::L => 1,
            Level::M => 0,
            Level::Q => 3,
            Level::H => 2,
        }
    }
}

/// Error correction codewords per block, by level then version (index 0
/// unused).
const ECC_PER_BLOCK: [[u8; 41]; 4] = [
    [
        0, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28,
        30, 30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28,
        28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    ],
    [
        0, 13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30,
        30, 30, 30, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        0, 17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
];

/// Number of blocks, by level then version (index 0 unused).
const BLOCKS: [[u8; 41]; 4] = [
    [
        0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13,
        14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25,
    ],
    [
        0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21,
        23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49,
    ],
    [
        0, 1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29,
        34, 34, 35, 38, 40, 43, 45, 48, 51, 53, 56, 59, 62, 65, 68,
    ],
    [
        0, 1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32,
        35, 37, 40, 42, 45, 48, 51, 54, 57, 60, 63, 66, 70, 74, 77, 81,
    ],
];

/// Modules per side for a version (1-40).
pub(crate) fn size(version: usize) -> usize {
    version * 4 + 17
}

/// Modules that hold codewords (data and error correction, plus the few
/// remainder bits), for a version.
pub(crate) fn raw_data_modules(version: usize) -> usize {
    let v = version;
    let mut n = (16 * v + 128) * v + 64;
    if v >= 2 {
        let align = v / 7 + 2;
        n -= (25 * align - 10) * align - 55;
        if v >= 7 {
            n -= 36;
        }
    }
    n
}

/// How a version and level split their codewords.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Blocks {
    /// All codewords in the symbol.
    pub total: usize,
    pub count: usize,
    /// Error correction codewords per block.
    pub ecc: usize,
    /// Blocks with the shorter data part (they come first).
    pub short: usize,
    /// Data codewords in a short block (long blocks hold one more).
    pub short_data: usize,
}

impl Blocks {
    pub(crate) fn of(version: usize, level: Level) -> Blocks {
        let total = raw_data_modules(version) / 8;
        let count = BLOCKS[level as usize][version] as usize;
        let ecc = ECC_PER_BLOCK[level as usize][version] as usize;
        let short = count - total % count;
        let short_data = total / count - ecc;
        Blocks {
            total,
            count,
            ecc,
            short,
            short_data,
        }
    }

    pub(crate) fn data_len(&self, block: usize) -> usize {
        self.short_data + usize::from(block >= self.short)
    }

    /// Data codewords in the whole symbol.
    pub(crate) fn data_total(&self) -> usize {
        self.total - self.ecc * self.count
    }
}

/// Centres of the alignment patterns along each axis (empty for version 1).
pub(crate) fn alignment_positions(version: usize) -> Vec<usize> {
    if version < 2 {
        return Vec::new();
    }
    let count = version / 7 + 2;
    let step = (version * 8 + count * 3 + 5) / (count * 4 - 4) * 2;
    let mut out = vec![0; count];
    out[0] = 6;
    let mut pos = size(version) - 7;
    for slot in out.iter_mut().skip(1).rev() {
        *slot = pos;
        pos = pos.saturating_sub(step);
    }
    out
}

/// The 15-bit format information word for a level and mask, as placed in
/// the symbol (BCH code, XOR-masked).
pub(crate) fn format_word(level: Level, mask: u32) -> u32 {
    let data = level.format_bits() << 3 | mask;
    let mut rem = data;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    ((data << 10) | (rem & 0x3FF)) ^ 0x5412
}

/// The level and mask whose format word is nearest `read`, if it is within
/// 3 bits (the code corrects up to 3 errors).
pub(crate) fn nearest_format(read: u32) -> Option<(Level, u32, u32)> {
    let mut best: Option<(Level, u32, u32)> = None;
    for level in [Level::L, Level::M, Level::Q, Level::H] {
        for mask in 0..8 {
            let d = (format_word(level, mask) ^ read).count_ones();
            if best.is_none_or(|b| d < b.2) {
                best = Some((level, mask, d));
            }
        }
    }
    best.filter(|b| b.2 <= 3)
}

/// Is the module at column `x`, row `y` flipped by `mask`?
#[inline]
pub(crate) fn masked(mask: u32, x: usize, y: usize) -> bool {
    match mask {
        0 => (x + y).is_multiple_of(2),
        1 => y.is_multiple_of(2),
        2 => x.is_multiple_of(3),
        3 => (x + y).is_multiple_of(3),
        4 => (x / 3 + y / 2).is_multiple_of(2),
        5 => x * y % 2 + x * y % 3 == 0,
        6 => (x * y % 2 + x * y % 3).is_multiple_of(2),
        _ => ((x + y) % 2 + x * y % 3).is_multiple_of(2),
    }
}

/// Bits of a segment's character count, by mode, for a version.
pub(crate) fn count_bits(mode: u32, version: usize) -> usize {
    let band = match version {
        0..=9 => 0,
        10..=26 => 1,
        _ => 2,
    };
    match mode {
        1 => [10, 12, 14][band],
        2 => [9, 11, 13][band],
        4 => [8, 16, 16][band],
        _ => [8, 10, 12][band],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_tables_add_up() {
        // Known totals from the standard: data codewords for a few versions.
        let data = |v, l| Blocks::of(v, l).data_total();
        assert_eq!(data(1, Level::L), 19);
        assert_eq!(data(1, Level::H), 9);
        assert_eq!(data(5, Level::Q), 62);
        assert_eq!(data(10, Level::M), 216);
        assert_eq!(data(40, Level::L), 2956);
        assert_eq!(data(40, Level::H), 1276);
        for v in 1..=40 {
            for l in [Level::L, Level::M, Level::Q, Level::H] {
                let b = Blocks::of(v, l);
                let sum: usize = (0..b.count).map(|i| b.data_len(i) + b.ecc).sum();
                assert_eq!(sum, b.total, "v{v} {l:?}");
                assert!(b.short >= 1 && b.short <= b.count);
            }
        }
    }

    #[test]
    fn alignment_positions_match_the_standard() {
        assert!(alignment_positions(1).is_empty());
        assert_eq!(alignment_positions(2), vec![6, 18]);
        assert_eq!(alignment_positions(7), vec![6, 22, 38]);
        assert_eq!(alignment_positions(32), vec![6, 34, 60, 86, 112, 138]);
        assert_eq!(alignment_positions(36), vec![6, 24, 50, 76, 102, 128, 154]);
        assert_eq!(alignment_positions(40), vec![6, 30, 58, 86, 114, 142, 170]);
    }

    #[test]
    fn format_words_correct_three_bit_errors() {
        // A word from the standard: level M, mask 5.
        assert_eq!(format_word(Level::M, 5), 0b100_0000_1100_1110);
        for level in [Level::L, Level::M, Level::Q, Level::H] {
            for mask in 0..8 {
                let w = format_word(level, mask);
                assert_eq!(nearest_format(w), Some((level, mask, 0)));
                assert_eq!(
                    nearest_format(w ^ 0b100_0001_0000_0001).map(|f| (f.0, f.1)),
                    Some((level, mask))
                );
            }
        }
    }
}
