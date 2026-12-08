//! What text recognition read, remembered by the pixels it read it from.
//!
//! Much of what OCR is asked to read it has read before: a text caret
//! blinking (two pictures, alternating), a spinner (a handful of pictures in
//! a loop), a hover highlight going on and off, the mouse pointer passing
//! over a paragraph and leaving it as it was, and every periodic refresh of
//! a screen nothing happened on. Recognition costs tens of milliseconds of
//! CPU per region; telling that a region holds exactly the pixels of an
//! earlier read costs a fraction of one.
//!
//! So each region's source pixels are hashed (128 bits, keyed per run) and
//! the words read from them are kept under that hash. Identical pixels give
//! identical words: the engine and everything done to its input are
//! deterministic. A hit skips preparation, recognition and refinement; the
//! words still go through line building and the detectors every time, so the
//! current config, window list and rules always apply.
//!
//! A read that was cut short (refinement out of time, a first pass at less
//! than the best scale because the round was busy) is kept too, marked
//! incomplete: it is what the same pixels gave moments ago. A periodic
//! refresh reads such a region again in full instead of trusting the entry.
//!
//! The words are screen text. They live only in this map, in memory, for as
//! long as the share runs (see [`OcrCache::clear`]); nothing here is ever
//! logged or sent anywhere, and `Debug` prints counts only.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};

use veil_core::Rect;
use veil_core::frame::CpuImage;

use crate::tiling::TileWord;

/// Most reads remembered (a region is read in pieces, often one per line
/// of text: see `bands.rs`).
pub const MAX_ENTRIES: usize = 2048;
/// Most words remembered over all regions.
pub const MAX_WORDS: usize = 60_000;
/// How often a refresh re-reads a region whose stored read was cut short
/// before the entry is trusted as it is.
pub const MAX_ATTEMPTS: u8 = 2;
/// Blank rows above and below a line that are as good as any number of
/// them: a read with this much room isn't done again for more.
pub const ROOM: u8 = 4;

/// A region's size and the hash of its pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PixelKey {
    w: u32,
    h: u32,
    hash: [u64; 2],
}

/// Hashes pixels with keys drawn once per run, so equal hashes can't be
/// arranged from outside (a page can't craft a picture that collides).
#[derive(Clone)]
pub struct PixelHasher {
    k: [u64; 4],
}

#[inline]
fn mum(a: u64, b: u64) -> u64 {
    let r = (a as u128).wrapping_mul(b as u128);
    (r as u64) ^ ((r >> 64) as u64)
}

#[inline]
fn word(bytes: &[u8]) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(bytes);
    u64::from_le_bytes(b)
}

impl Default for PixelHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl PixelHasher {
    pub fn new() -> Self {
        let random = || {
            // The standard library's per-process random keys.
            std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish()
        };
        Self::with_keys([random() | 1, random() | 1, random() | 1, random() | 1])
    }

    fn with_keys(k: [u64; 4]) -> Self {
        Self { k }
    }

    /// The key of `rect` (image pixels) in `img`, or `None` when the rect
    /// isn't fully inside the image.
    pub fn key(&self, img: &CpuImage, rect: Rect) -> Option<PixelKey> {
        let inside = Rect::new(0, 0, img.width as i32, img.height as i32);
        if rect.is_empty() || !inside.contains(&rect) {
            return None;
        }
        let stride = img.stride as usize;
        let (x, y, w, h) = (
            rect.x as usize,
            rect.y as usize,
            rect.w as usize,
            rect.h as usize,
        );
        if img.data.len() < (y + h - 1) * stride + (x + w) * 4 {
            return None;
        }
        let [k0, k1, k2, k3] = self.k;
        // Two chains over the same data, keyed differently.
        let (mut s0, mut s1) = (k0, k1);
        for row in 0..h {
            let start = (y + row) * stride + x * 4;
            let bytes = &img.data[start..start + w * 4];
            let (blocks, rest) = bytes.as_chunks::<16>();
            for c in blocks {
                let (a, b) = (word(&c[..8]), word(&c[8..]));
                s0 = mum(a ^ k2, b ^ s0);
                s1 = mum(a ^ s1, b ^ k3);
            }
            if !rest.is_empty() {
                let mut tail = [0u8; 16];
                tail[..rest.len()].copy_from_slice(rest);
                let (a, b) = (word(&tail[..8]), word(&tail[8..]));
                s0 = mum(a ^ k2, b ^ s0);
                s1 = mum(a ^ s1, b ^ k3);
            }
        }
        let n = (w as u64) << 32 | h as u64;
        Some(PixelKey {
            w: w as u32,
            h: h as u32,
            hash: [
                mum(s0 ^ n, k1 ^ 0x9E37_79B9_7F4A_7C15),
                mum(s1 ^ n.rotate_left(29), k0 ^ 0xD6E8_FEB8_6659_FD93),
            ],
        })
    }
}

/// One remembered read.
#[derive(Clone)]
pub struct CachedRead {
    /// Words, their rects relative to the region's top-left.
    pub words: Vec<(String, Rect)>,
    /// Read at full quality: nothing left out for lack of time.
    pub complete: bool,
    /// Blank rows above and below the keyed pixels in the picture that was
    /// read (see [`Self::serves`]).
    pub room: (u8, u8),
    /// How many times these pixels were read.
    pub attempts: u8,
    used: u64,
}

impl CachedRead {
    /// Should a refresh read the region again instead of using this?
    pub fn wants_reread(&self) -> bool {
        !self.complete && self.attempts < MAX_ATTEMPTS
    }

    /// Is this read as good as one made now, with `room` blank rows above
    /// and below the same pixels? A line is keyed by its own rows; the blank
    /// rows read with it depend on where the region ended. A read with at
    /// least as many, or with [`ROOM`], is not done again; one made with
    /// the line against the picture's edge is, once there is more room.
    pub fn serves(&self, room: (u8, u8)) -> bool {
        self.room.0 >= room.0.min(ROOM) && self.room.1 >= room.1.min(ROOM)
    }
}

#[derive(Default)]
pub struct OcrCache {
    map: HashMap<PixelKey, CachedRead>,
    tick: u64,
    words: usize,
}

impl std::fmt::Debug for OcrCache {
    // Never print the words.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "OcrCache({} regions, {} words)",
            self.map.len(),
            self.words
        )
    }
}

impl OcrCache {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Forget everything (the share ended: no screen text is kept past it).
    pub fn clear(&mut self) {
        self.map.clear();
        self.words = 0;
    }

    pub fn get(&mut self, key: &PixelKey) -> Option<&CachedRead> {
        self.tick += 1;
        let tick = self.tick;
        let e = self.map.get_mut(key)?;
        e.used = tick;
        Some(e)
    }

    /// Remember a read of the pixels of `key` with `room` blank rows above
    /// and below them. `words` are relative to the keyed pixels' top-left.
    pub fn put(
        &mut self,
        key: PixelKey,
        words: Vec<(String, Rect)>,
        complete: bool,
        room: (u8, u8),
    ) {
        if words.len() > MAX_WORDS / 4 {
            return;
        }
        self.tick += 1;
        let attempts = match self.map.remove(&key) {
            Some(old) => {
                self.words -= old.words.len();
                old.attempts.saturating_add(1)
            }
            None => 1,
        };
        self.words += words.len();
        self.map.insert(
            key,
            CachedRead {
                words,
                complete,
                room,
                attempts,
                used: self.tick,
            },
        );
        while self.map.len() > MAX_ENTRIES || self.words > MAX_WORDS {
            let Some(oldest) = self.map.iter().min_by_key(|(_, e)| e.used).map(|(k, _)| *k) else {
                break;
            };
            if let Some(e) = self.map.remove(&oldest) {
                self.words -= e.words.len();
            }
        }
    }
}

/// Most second reads remembered, and most words in them.
pub const MAX_CROPS: usize = 4096;
pub const MAX_CROP_WORDS: usize = 40_000;

/// What a second, closer read of a small crop depends on: the crop's source
/// pixels, the scale it is read at and whether it is thresholded first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CropKey {
    pixels: PixelKey,
    scale: u32,
    binary: bool,
}

impl CropKey {
    pub fn new(pixels: PixelKey, scale: f32, binary: bool) -> Self {
        Self {
            pixels,
            scale: scale.to_bits(),
            binary,
        }
    }
}

/// Second reads of small crops, by what they depend on.
///
/// A region is read again whenever anything in it changes, and most of it
/// (the context around the change) is what it was. The first read has to be
/// done over as a whole, but the closer reads that follow it are of small
/// crops, and a crop whose pixels are what they were reads as it did: that
/// is most of them. Words are kept as the engine gave them, in crop pixels,
/// so a crop that moved with its content (a scroll) is found again too.
#[derive(Default)]
pub struct CropCache {
    map: HashMap<CropKey, (Vec<TileWord>, u64)>,
    tick: u64,
    words: usize,
}

impl std::fmt::Debug for CropCache {
    // Never print the words.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "CropCache({} crops, {} words)",
            self.map.len(),
            self.words
        )
    }
}

impl CropCache {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Forget everything (the share ended: no screen text is kept past it).
    pub fn clear(&mut self) {
        self.map.clear();
        self.words = 0;
    }

    pub fn get(&mut self, key: &CropKey) -> Option<&[TileWord]> {
        self.tick += 1;
        let tick = self.tick;
        let e = self.map.get_mut(key)?;
        e.1 = tick;
        Some(&e.0)
    }

    pub fn put(&mut self, key: CropKey, words: Vec<TileWord>) {
        self.tick += 1;
        if let Some((old, _)) = self.map.remove(&key) {
            self.words -= old.len();
        }
        self.words += words.len();
        self.map.insert(key, (words, self.tick));
        if self.map.len() > MAX_CROPS || self.words > MAX_CROP_WORDS {
            // Drop the less recently used half in one go (this runs for
            // every crop read, so no search per entry dropped).
            let mut used: Vec<u64> = self.map.values().map(|e| e.1).collect();
            used.sort_unstable();
            let cut = used[used.len() / 2];
            self.map.retain(|_, e| e.1 >= cut);
            self.words = self.map.values().map(|e| e.0.len()).sum();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(w: u32, h: u32, seed: u32) -> CpuImage {
        let mut img = CpuImage::new(w, h);
        let mut s = seed;
        for y in 0..h {
            for x in 0..w {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                img.set_pixel(
                    x,
                    y,
                    [(s >> 8) as u8, (s >> 16) as u8, (s >> 24) as u8, 255],
                );
            }
        }
        img
    }

    fn words(n: usize) -> Vec<(String, Rect)> {
        (0..n)
            .map(|i| (format!("w{i}"), Rect::new(i as i32, 0, 5, 5)))
            .collect()
    }

    #[test]
    fn equal_pixels_hash_equal_wherever_they_are() {
        let h = PixelHasher::new();
        let a = noise(100, 60, 1);
        // The same pixels in a larger image, with a wider stride.
        let mut b = noise(160, 90, 2);
        for y in 0..40 {
            for x in 0..70 {
                b.set_pixel(30 + x, 20 + y, a.pixel(10 + x, 5 + y));
            }
        }
        let ka = h.key(&a, Rect::new(10, 5, 70, 40)).unwrap();
        let kb = h.key(&b, Rect::new(30, 20, 70, 40)).unwrap();
        assert_eq!(ka, kb);
        // Shifted by a pixel: different.
        assert_ne!(ka, h.key(&b, Rect::new(31, 20, 70, 40)).unwrap());
    }

    #[test]
    fn any_changed_pixel_changes_the_key() {
        let h = PixelHasher::new();
        // Widths that leave every possible tail after the 16-byte blocks.
        for w in [1u32, 2, 3, 4, 5, 7, 8, 33] {
            let img = noise(w, 9, 7);
            let all = Rect::new(0, 0, w as i32, 9);
            let base = h.key(&img, all).unwrap();
            for y in 0..9 {
                for x in 0..w {
                    for channel in 0..4 {
                        let mut other = img.clone();
                        let mut p = other.pixel(x, y);
                        p[channel] ^= 1;
                        other.set_pixel(x, y, p);
                        assert_ne!(base, h.key(&other, all).unwrap(), "{w} {x} {y} {channel}");
                    }
                }
            }
        }
    }

    #[test]
    fn size_is_part_of_the_key_and_flat_pictures_differ() {
        let h = PixelHasher::new();
        let white = CpuImage::filled(64, 64, [255, 255, 255, 255]);
        let black = CpuImage::filled(64, 64, [0, 0, 0, 255]);
        let a = h.key(&white, Rect::new(0, 0, 64, 32)).unwrap();
        let b = h.key(&white, Rect::new(0, 0, 32, 64)).unwrap();
        let c = h.key(&white, Rect::new(0, 0, 64, 64)).unwrap();
        let d = h.key(&black, Rect::new(0, 0, 64, 64)).unwrap();
        assert!(a != b && a != c && b != c && c != d);
        // Rows swapped (same bytes, other order) are a different picture.
        let mut stripes = CpuImage::filled(16, 2, [0, 0, 0, 255]);
        for x in 0..16 {
            stripes.set_pixel(x, 0, [255, 255, 255, 255]);
        }
        let mut swapped = CpuImage::filled(16, 2, [0, 0, 0, 255]);
        for x in 0..16 {
            swapped.set_pixel(x, 1, [255, 255, 255, 255]);
        }
        let all = Rect::new(0, 0, 16, 2);
        assert_ne!(h.key(&stripes, all), h.key(&swapped, all));
    }

    #[test]
    fn keys_differ_between_runs_and_rects_must_fit() {
        let img = noise(40, 40, 3);
        let all = Rect::new(0, 0, 40, 40);
        let a = PixelHasher::with_keys([1, 3, 5, 7]).key(&img, all).unwrap();
        let b = PixelHasher::with_keys([9, 11, 13, 15])
            .key(&img, all)
            .unwrap();
        assert_ne!(a, b);
        let h = PixelHasher::new();
        assert!(h.key(&img, Rect::new(0, 0, 41, 40)).is_none());
        assert!(h.key(&img, Rect::new(-1, 0, 10, 10)).is_none());
        assert!(h.key(&img, Rect::new(5, 5, 0, 10)).is_none());
    }

    #[test]
    fn no_collisions_over_many_similar_pictures() {
        // Every single-pixel variation of a flat picture: the kind of
        // near-identical inputs a caret or a pointer produces.
        let h = PixelHasher::new();
        let mut seen = std::collections::HashSet::new();
        let all = Rect::new(0, 0, 48, 48);
        let mut img = CpuImage::filled(48, 48, [240, 240, 240, 255]);
        assert!(seen.insert(h.key(&img, all).unwrap()));
        for y in 0..48 {
            for x in 0..48 {
                img.set_pixel(x, y, [0, 0, 0, 255]);
                assert!(seen.insert(h.key(&img, all).unwrap()), "{x} {y}");
                img.set_pixel(x, y, [240, 240, 240, 255]);
            }
        }
    }

    #[test]
    fn remembers_until_full_then_forgets_the_least_recently_used() {
        let h = PixelHasher::new();
        let mut cache = OcrCache::new();
        let key = |i: u32| {
            h.key(&noise(8, 8, 1000 + i), Rect::new(0, 0, 8, 8))
                .unwrap()
        };
        for i in 0..MAX_ENTRIES as u32 {
            cache.put(key(i), words(2), true, (8, 8));
        }
        assert_eq!(cache.len(), MAX_ENTRIES);
        // Touch the oldest, then add one more: the second oldest goes.
        assert!(cache.get(&key(0)).is_some());
        cache.put(key(9999), words(2), true, (8, 8));
        assert_eq!(cache.len(), MAX_ENTRIES);
        assert!(cache.get(&key(0)).is_some());
        assert!(cache.get(&key(1)).is_none());
        assert_eq!(cache.get(&key(9999)).unwrap().words.len(), 2);
        cache.clear();
        assert!(cache.is_empty());
    }

    #[test]
    fn word_budget_and_reread_attempts() {
        let h = PixelHasher::new();
        let mut cache = OcrCache::new();
        let key = |i: u32| h.key(&noise(8, 8, 50 + i), Rect::new(0, 0, 8, 8)).unwrap();
        // A read too large to be worth keeping is not kept.
        cache.put(key(0), words(MAX_WORDS / 4 + 1), true, (8, 8));
        assert!(cache.is_empty());
        for i in 1..=6 {
            cache.put(key(i), words(MAX_WORDS / 5), true, (8, 8));
        }
        assert!(cache.len() <= 5);
        assert!(cache.get(&key(6)).is_some());

        // A cut-short read is used as it is, but a refresh reads it again,
        // a limited number of times.
        cache.put(key(100), words(3), false, (8, 8));
        let e = cache.get(&key(100)).unwrap();
        assert!(!e.complete && e.wants_reread());
        cache.put(key(100), words(3), false, (8, 8));
        let e = cache.get(&key(100)).unwrap();
        assert_eq!(e.attempts, MAX_ATTEMPTS);
        assert!(!e.wants_reread());
        // A full read settles it.
        cache.put(key(101), words(1), false, (8, 8));
        cache.put(key(101), words(4), true, (8, 8));
        let e = cache.get(&key(101)).unwrap();
        assert!(e.complete && !e.wants_reread());
        assert_eq!(e.words.len(), 4);
        assert!(!format!("{cache:?}").contains("w0"));
    }

    #[test]
    fn a_read_with_room_serves_one_with_less_and_the_other_way_once() {
        let read = |room| CachedRead {
            words: Vec::new(),
            complete: true,
            room,
            attempts: 1,
            used: 0,
        };
        // Read with all the room there is: good for any later look.
        for now in [(0, 0), (3, 8), (8, 8)] {
            assert!(read((8, 8)).serves(now));
        }
        // Read against the bottom edge: used while nothing better can be
        // had, read again once there is room.
        assert!(read((8, 0)).serves((8, 0)));
        assert!(!read((8, 0)).serves((8, 3)));
        assert!(!read((8, 2)).serves((8, 8)));
        // Enough room is enough.
        assert!(read((8, ROOM)).serves((8, 8)));
        assert!(read((ROOM, ROOM)).serves((8, 8)));
        assert!(!read((ROOM - 1, 8)).serves((8, 8)));
    }

    #[test]
    fn crops_are_found_again_by_pixels_scale_and_mode() {
        let h = PixelHasher::with_keys([1, 2, 3, 4]);
        let img = noise(200, 80, 7);
        let word = |t: &str| TileWord {
            text: t.into(),
            x: 1.0,
            y: 2.0,
            w: 30.0,
            h: 12.0,
        };
        let px = h.key(&img, Rect::new(10, 10, 60, 20)).unwrap();
        let mut c = CropCache::new();
        assert!(c.is_empty());
        c.put(CropKey::new(px, 2.0, false), vec![word("fake")]);
        assert_eq!(
            c.get(&CropKey::new(px, 2.0, false)).map(|w| w.len()),
            Some(1)
        );
        // Another scale or mode is another read.
        assert!(c.get(&CropKey::new(px, 3.0, false)).is_none());
        assert!(c.get(&CropKey::new(px, 2.0, true)).is_none());
        // Other pixels too.
        let other = h.key(&img, Rect::new(11, 10, 60, 20)).unwrap();
        assert!(c.get(&CropKey::new(other, 2.0, false)).is_none());
        // Replacing keeps the count right; the debug output has no text.
        c.put(
            CropKey::new(px, 2.0, false),
            vec![word("fake"), word("words")],
        );
        assert_eq!(c.len(), 1);
        assert_eq!(format!("{c:?}"), "CropCache(1 crops, 2 words)");
        c.clear();
        assert!(c.is_empty());
    }

    #[test]
    fn the_crop_cache_stays_bounded_and_keeps_what_was_used_last() {
        let h = PixelHasher::with_keys([1, 2, 3, 4]);
        let img = noise(64, 64, 9);
        let px = h.key(&img, Rect::new(0, 0, 8, 8)).unwrap();
        let mut c = CropCache::new();
        for i in 0..(MAX_CROPS as u32 + 10) {
            c.put(CropKey::new(px, i as f32 + 1.0, false), Vec::new());
            // The first one is asked for all the time.
            assert!(c.get(&CropKey::new(px, 1.0, false)).is_some(), "{i}");
        }
        assert!(c.len() <= MAX_CROPS);
        assert!(c.len() >= MAX_CROPS / 2);
        assert!(
            c.get(&CropKey::new(px, MAX_CROPS as f32 + 10.0, false))
                .is_some()
        );
        assert!(c.get(&CropKey::new(px, 2.0, false)).is_none());
    }
}
