//! Pixelate: geometry, and that what it shows can't be read back.

use super::*;
use crate::compose::pixel::{self, Grid, STEP, block_of, grid, span};

const KEY: u64 = 0x1234_5678_9ABC_DEF0;

fn ctx(key: u64) -> Context {
    Context {
        scheme: ColorScheme::Dark,
        key,
    }
}

/// Draw `text` with the built-in 5×8 font at `scale` (synthetic "glyphs").
fn write(img: &mut CpuImage, x: i32, y: i32, text: &str, scale: i32, ink: [u8; 4]) {
    let mut pen = x;
    for ch in text.chars() {
        if let Some(cols) = font::glyph(ch) {
            for (gx, &bits) in cols.iter().enumerate() {
                for gy in 0..font::HEIGHT {
                    if bits & (1 << gy) == 0 {
                        continue;
                    }
                    for dy in 0..scale {
                        for dx in 0..scale {
                            img.set_pixel(
                                (pen + gx as i32 * scale + dx) as u32,
                                (y + gy * scale + dy) as u32,
                                ink,
                            );
                        }
                    }
                }
            }
        }
        pen += font::ADVANCE * scale;
    }
}

const PAPER: [u8; 4] = [0xF9, 0xF6, 0xF6, 0xFF];
const INK: [u8; 4] = [0x22, 0x1B, 0x1B, 0xFF];

/// One line of `text` on a light page, and the box a detection would give it
/// (the text plus a few pixels around it).
fn line(text: &str, scale: i32) -> (CpuImage, Rect) {
    let mut img = CpuImage::filled(480, 120, PAPER);
    let (x, y) = (20, 30);
    write(&mut img, x, y, text, scale, INK);
    let w = font::text_width(text) * scale;
    let h = font::HEIGHT * scale;
    (img, Rect::new(x - 4, y - 3, w + 8, h + 6))
}

fn pixelated(text: &str, scale: i32, key: u64) -> (CpuImage, Rect) {
    let (mut img, r) = line(text, scale);
    let s = StyleConfig {
        kind: HideStyle::Pixelate,
        label: false,
        ..StyleConfig::default()
    };
    apply_with(
        &mut img,
        &[CoverOp {
            rect: r,
            category: Category::PaymentCard,
        }],
        &s,
        &ctx(key),
    );
    (img, r)
}

fn crop(img: &CpuImage, r: Rect) -> Vec<[u8; 4]> {
    let mut v = Vec::new();
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            v.push(img.pixel(x as u32, y as u32));
        }
    }
    v
}

/// What a plain (attackable) pixelation of the same blocks shows: the exact
/// average of each block.
fn clean_averages(img: &CpuImage, r: Rect, g: Grid) -> Vec<[u32; 3]> {
    let mut out = Vec::new();
    for j in 0..g.rows {
        let (y0, y1) = span(j, g.rows, r.h);
        for i in 0..g.cols {
            let (x0, x1) = span(i, g.cols, r.w);
            let mut sum = [0u32; 3];
            for y in r.y + y0..r.y + y1 {
                for x in r.x + x0..r.x + x1 {
                    let p = img.pixel(x as u32, y as u32);
                    for c in 0..3 {
                        sum[c] += u32::from(p[c]);
                    }
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as u32;
            out.push(sum.map(|v| v / n));
        }
    }
    out
}

#[test]
fn a_line_is_one_row_of_blocks_as_tall_as_it_and_wider() {
    for strength in 1..=5u8 {
        for (w, h) in [(300, 22), (120, 14), (900, 60), (40, 127), (8, 8)] {
            let g = grid(w, h, strength, 1080);
            assert_eq!(g.rows, 1, "{w}x{h}: a line is one row");
            let (x0, x1) = span(0, g.cols, w);
            let bw = x1 - x0;
            assert!(
                bw >= h.min(w) && bw >= pixel::min_block(strength).min(w),
                "{w}x{h} s{strength}: block {bw} px wide"
            );
        }
    }
    // Taller covers: rows of 64 px or more, never thin.
    let g = grid(800, 600, 3, 1080);
    assert_eq!(g.rows, 9);
    for j in 0..g.rows {
        let (a, b) = span(j, g.rows, 600);
        assert!(b - a >= 64);
    }
    // Sizes follow the source: a 4K source has blocks twice as big.
    assert_eq!(grid(300, 44, 3, 2160).rows, 1);
    assert_eq!(grid(300, 250, 3, 2160).rows, 1);
    assert_eq!(grid(300, 256, 3, 2160).rows, 2);
    assert!(grid(1000, 30, 3, 2160).cols <= 1000 / 48);
    // Caps.
    assert_eq!(grid(100_000, 200, 1, 1080).cols, pixel::MAX_COLS);
    assert_eq!(grid(100, 100_000, 1, 1080).rows, pixel::MAX_ROWS);
    // Degenerate sizes don't divide by zero.
    assert_eq!(grid(0, 0, 3, 0), Grid { cols: 1, rows: 1 });
}

#[test]
fn blocks_split_the_cover_evenly_and_every_pixel_finds_its_block() {
    for (len, n) in [(10, 3), (101, 7), (22, 1), (300, 12), (7, 7), (1000, 256)] {
        let mut sizes = Vec::new();
        for i in 0..n {
            let (a, b) = span(i, n, len);
            sizes.push(b - a);
            for x in a..b {
                assert_eq!(block_of(x, n, len), i, "len {len} n {n} x {x}");
            }
        }
        assert_eq!(span(0, n, len).0, 0);
        assert_eq!(span(n - 1, n, len).1, len);
        let (lo, hi) = (sizes.iter().min().unwrap(), sizes.iter().max().unwrap());
        assert!(hi - lo <= 1, "len {len} n {n}: {sizes:?}");
    }
}

#[test]
fn every_block_is_one_flat_colour_with_exact_edges() {
    let (before, r) = line("4242 4242 4242 4242", 2);
    let (img, _) = pixelated("4242 4242 4242 4242", 2, KEY);
    assert_outside_unchanged(&before, &img, &[r]);
    let g = grid(r.w, r.h, 3, img.height);
    assert_eq!(g.rows, 1);
    assert!(g.cols >= 4);
    for i in 0..g.cols {
        let (x0, x1) = span(i, g.cols, r.w);
        let first = img.pixel((r.x + x0) as u32, r.y as u32);
        for y in r.y..r.bottom() {
            for x in r.x + x0..r.x + x1 {
                assert_eq!(img.pixel(x as u32, y as u32), first);
            }
        }
    }
}

#[test]
fn two_strings_under_the_same_box_give_the_same_pixels() {
    // Same characters, different order: the same box, the same amount of
    // ink, a different secret. A plain pixelation of these boxes tells
    // them apart; Veil's shows exactly the same pixels for both, so nothing
    // in the output says which one was there.
    let a = "5281 0743 6912 4705";
    let b = "0743 5281 4705 6912";
    for scale in [2, 3] {
        let (img_a, r) = line(a, scale);
        let (img_b, rb) = line(b, scale);
        assert_eq!(r, rb);
        let g = grid(r.w, r.h, 3, img_a.height);
        assert!(
            clean_averages(&img_a, r, g) != clean_averages(&img_b, r, g),
            "the test strings must differ where a plain pixelation looks"
        );
        for key in [KEY, 1, 0xDEAD_BEEF, 77_777, 0xDEAD_BEEF_0000_0001] {
            let (out_a, _) = pixelated(a, scale, key);
            let (out_b, _) = pixelated(b, scale, key);
            assert_eq!(
                crop(&out_a, r),
                crop(&out_b, r),
                "scale {scale}, key {key:#x}: the two strings look different"
            );
        }
    }
}

#[test]
fn different_strings_of_one_length_differ_by_at_most_one_uniform_level() {
    // Different characters (different amounts of ink). Without the key an
    // attacker can't tell which side of a level a mean fell on; at worst,
    // for a few keys, the whole box sits one level higher or lower. No
    // block ever differs on its own, so the output never says where the
    // strings differ.
    let a = "alex.example@example.com";
    let b = "jo.sample+tag@mail.test.";
    assert_eq!(a.len(), b.len());
    let mut same = 0;
    let keys = 200u32;
    for k in 0..keys {
        let key = u64::from(pixel::hash32(k.wrapping_add(0xABCD))) << 32
            | u64::from(pixel::hash32(k ^ 0x5555));
        let (out_a, r) = pixelated(a, 2, key);
        let (out_b, _) = pixelated(b, 2, key);
        let (pa, pb) = (crop(&out_a, r), crop(&out_b, r));
        if pa == pb {
            same += 1;
            continue;
        }
        let shift: Vec<i32> = (0..3)
            .map(|c| i32::from(pb[0][c]) - i32::from(pa[0][c]))
            .collect();
        for (x, y) in pa.iter().zip(&pb) {
            for c in 0..3 {
                let d = i32::from(y[c]) - i32::from(x[c]);
                // Clamping at 255 can shorten a shift; otherwise exact.
                assert!(
                    d == shift[c] || (d.abs() < shift[c].abs() && (x[c] > 240 || y[c] > 240)),
                    "key {key:#x}: blocks differ unevenly ({d} vs {shift:?})"
                );
                assert!(d.abs() <= STEP as i32);
            }
        }
    }
    eprintln!("identical for {same} of {keys} keys");
    assert!(
        same * 10 >= keys * 7,
        "identical for only {same} of {keys} keys"
    );
}

#[test]
fn text_lines_fall_inside_the_dead_zone() {
    // The largest block-to-block difference real text leaves after mixing,
    // for dark-on-light text at full contrast, is well inside the dead zone.
    let texts = [
        "4242 4242 4242 4242",
        "alex.example@example.com",
        "hunter2-correct-horse",
        "WWWWWWWW iiiiiiii MMMM",
        "+1 (555) 010-4477",
    ];
    for text in texts {
        for scale in [1, 2, 3] {
            let (img, r) = line(text, scale);
            let g = grid(r.w, r.h, 1, img.height);
            let avg = clean_averages(&img, r, g);
            let n = avg.len();
            let mean: Vec<f32> = (0..3)
                .map(|c| avg.iter().map(|a| a[c] as f32).sum::<f32>() / n as f32)
                .collect();
            let mut worst = 0f32;
            for i in 0..n {
                let l = avg[i.saturating_sub(1)];
                let rr = avg[(i + 1).min(n - 1)];
                for c in 0..3 {
                    let m = (l[c] as f32 + 2.0 * avg[i][c] as f32 + rr[c] as f32) / 4.0;
                    worst = worst.max((m - mean[c]).abs());
                }
            }
            eprintln!("{text:?} x{scale}: worst {worst:.1}");
            assert!(
                worst < pixel::DEAD_ZONE * 0.8,
                "{text:?} x{scale}: {worst} isn't far enough inside the dead zone"
            );
        }
    }
}

#[test]
fn big_structure_still_shows_and_texture_is_content_free() {
    // A cover over a dark sidebar beside a white page still shows the two.
    let mut img = CpuImage::filled(400, 300, [0xFF, 0xFF, 0xFF, 0xFF]);
    let side = Rect::new(0, 0, 120, 300);
    for y in 0..300 {
        for x in 0..120 {
            img.set_pixel(x, y, [0x30, 0x2B, 0x2B, 0xFF]);
        }
    }
    let r = Rect::new(0, 0, 400, 300);
    let s = StyleConfig {
        kind: HideStyle::Pixelate,
        label: false,
        ..StyleConfig::default()
    };
    let op = [CoverOp {
        rect: r,
        category: Category::BlockedApp,
    }];
    apply_with(&mut img, &op, &s, &ctx(KEY));
    let luma = |p: [u8; 4]| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
    assert!(luma(img.pixel(20, 150)) + 200 < luma(img.pixel(350, 150)));
    assert!(side.contains_point(20, 150));

    // Two flat covers of different colours, same size: block for block the
    // same texture on top of the level.
    let flat = |bgra: [u8; 4]| {
        let mut img = CpuImage::filled(300, 40, bgra);
        apply_with(
            &mut img,
            &[CoverOp {
                rect: Rect::new(0, 0, 300, 40),
                category: Category::Email,
            }],
            &s,
            &ctx(KEY),
        );
        img
    };
    let (a, b) = (
        flat([0x80, 0x80, 0x80, 0xFF]),
        flat([0x60, 0x90, 0x40, 0xFF]),
    );
    let g = grid(300, 40, 3, 40);
    let mut shades = Vec::new();
    for i in 0..g.cols {
        let x = span(i, g.cols, 300).0 as u32;
        let (pa, pb) = (a.pixel(x, 0), b.pixel(x, 0));
        shades.push(pa[1]);
        // The texture is the same in both: differences are whole levels.
        for c in 0..3 {
            let d = i32::from(pa[c]) - i32::from(pb[c]);
            assert_eq!(d.rem_euclid(STEP as i32), 0, "block {i} channel {c}");
        }
    }
    // And it is visible: blocks aren't all the same shade.
    shades.sort_unstable();
    shades.dedup();
    assert!(shades.len() >= 3, "{shades:?}");
}

#[test]
fn the_key_changes_the_texture_and_stays_secret() {
    let (a, r) = pixelated("4242 4242 4242 4242", 2, 1);
    let (b, _) = pixelated("4242 4242 4242 4242", 2, 2);
    assert_ne!(crop(&a, r), crop(&b, r));
    // Same key, the cover somewhere else: the same pixels (no shimmer while
    // content scrolls).
    let (mut img, r) = line("4242 4242 4242 4242", 2);
    let moved = Rect::new(r.x + 7, r.y + 50, r.w, r.h);
    let src: Vec<_> = crop(&img, r);
    for (k, p) in src.iter().enumerate() {
        let (x, y) = (k as i32 % r.w, k as i32 / r.w);
        img.set_pixel((moved.x + x) as u32, (moved.y + y) as u32, *p);
    }
    let s = StyleConfig {
        kind: HideStyle::Pixelate,
        label: false,
        ..StyleConfig::default()
    };
    let ops = [
        CoverOp {
            rect: r,
            category: Category::PaymentCard,
        },
        CoverOp {
            rect: moved,
            category: Category::PaymentCard,
        },
    ];
    apply_with(&mut img, &ops, &s, &ctx(KEY));
    assert_eq!(crop(&img, r), crop(&img, moved));
    // The key never shows in Debug output.
    let dbg = format!("{:?}", ctx(0x00C0_FFEE));
    assert!(!dbg.contains("12648430") && !dbg.to_lowercase().contains("c0ffee"));
    assert_ne!(new_key(), new_key());
    assert_eq!(run_key(), run_key());
}

#[test]
fn the_dither_stays_put_when_a_cover_changes_size() {
    // A detection box jitters by a pixel or two from frame to frame. If the
    // dither changed with the size, a viewer averaging those frames would
    // read the cover's mean far finer than a level. It doesn't: for every
    // size the blocks sit on the same level (the texture, known here, aside).
    for key in [KEY, 1, 0xDEAD_BEEF_0000_0001] {
        for c in [100u8, 101, 103, 106, 110, 113] {
            let mut levels = std::collections::BTreeSet::new();
            for w in 280..330 {
                let mut img = CpuImage::filled(400, 40, [c, c, c, 0xFF]);
                let r = Rect::new(10, 5, w, 30 - (w % 3));
                pixel::pixelate(&mut img, r, 3, key);
                let g = grid(r.w, r.h, 3, img.height);
                let seed = pixel::seed(key, r.w, r.h);
                for i in 0..g.cols {
                    let x = r.x + span(i, g.cols, r.w).0;
                    let out = f32::from(img.pixel(x as u32, r.y as u32)[0]);
                    let tex =
                        pixel::noise(seed, pixel::texture_salt(i as u32)) * 2.0 * pixel::TEXTURE;
                    levels.insert((out - tex).round() as i32);
                }
            }
            assert_eq!(levels.len(), 1, "key {key:#x}, grey {c}: {levels:?}");
        }
    }
}

#[test]
fn the_key_halves_are_independent() {
    // The texture's half is visible in the output; finding it says nothing
    // about the dither, which only the other half sets.
    let lo = 0x0BAD_F00D_u64;
    assert_eq!(
        pixel::seed(lo, 300, 30),
        pixel::seed(lo | 0xFFFF_0000_0000_0000, 300, 30)
    );
    let dithers: std::collections::BTreeSet<i32> = (0..64u64)
        .map(|hi| (pixel::dither(hi << 32 | lo) * 16.0) as i32)
        .collect();
    assert!(dithers.len() > 32, "{dithers:?}");
    assert!((0..64u64).all(|hi| (-8.0..8.0).contains(&pixel::dither(hi << 32 | lo))));
}

/// A tiny synthetic image whose pixelated blocks are pinned here and in the
/// app's preview mirror (`app/test/hideStyle.test.ts`), so the two can't drift.
fn golden_image() -> (CpuImage, Rect) {
    let mut img = CpuImage::new(100, 24);
    for y in 0..24u32 {
        for x in 0..100u32 {
            let base: u32 = if x < 50 { 30 } else { 200 };
            let b = (base + (x * 7 + y * 3) % 20) as u8;
            let g = (base + (x * 3 + y * 5) % 24) as u8;
            let r = (base + (x + y * 2) % 16) as u8;
            img.set_pixel(x, y, [b, g, r, 0xFF]);
        }
    }
    (img, Rect::new(0, 0, 100, 24))
}

#[test]
fn golden_blocks_shared_with_the_app_preview() {
    let (mut img, r) = golden_image();
    pixel::pixelate(&mut img, r, 1, GOLDEN_KEY);
    let g = grid(r.w, r.h, 1, img.height);
    let blocks: Vec<[u8; 4]> = (0..g.cols)
        .map(|i| img.pixel(span(i, g.cols, r.w).0 as u32, 0))
        .collect();
    assert_eq!(g, Grid { cols: 4, rows: 1 });
    assert_eq!(blocks, GOLDEN);
}

/// Texture half 7, dither half 3.
const GOLDEN_KEY: u64 = 3 << 32 | 7;

const GOLDEN: [[u8; 4]; 4] = [
    [31, 47, 31, 255],
    [90, 90, 90, 255],
    [153, 153, 153, 255],
    [206, 206, 206, 255],
];
