//! QR tests on synthetic codes only: made with the `qrcode` encoder, drawn
//! into pictures at several sizes, themes and backgrounds. Every payload is
//! fake.

use qrcode::bits::Bits;
use qrcode::canvas::{Canvas, MaskPattern};
use qrcode::types::Color;
use qrcode::{EcLevel, QrCode, Version};
use veil_core::Rect;
use veil_core::frame::CpuImage;

use super::decode::{self, Grid};
use super::tables;
use super::{Found, QrFind, QrKind, find_in, scan};

/// A fake Discord login code: the real prefix, a made-up fingerprint.
const DISCORD_LOGIN: &str = "https://discord.com/ra/FAKE-fingerprint_0123456789abcdefghijklmnopq";
const PLAIN: &str = "https://example.test/menu/item?id=42";

fn ec(level: usize) -> EcLevel {
    [EcLevel::L, EcLevel::M, EcLevel::Q, EcLevel::H][level]
}

fn grid_from_colors(size: usize, colors: &[Color]) -> Grid {
    Grid {
        size,
        bits: colors.iter().map(|c| *c == Color::Dark).collect(),
    }
}

fn grid_of(code: &QrCode) -> Grid {
    grid_from_colors(code.width(), &code.to_colors())
}

/// A code with a chosen mask (the encoder picks the "best" one otherwise).
fn code_with_mask(data: &[u8], v: i16, level: EcLevel, mask: MaskPattern) -> Option<Grid> {
    let version = Version::Normal(v);
    let mut bits = Bits::new(version);
    bits.push_optimal_data(data).ok()?;
    bits.push_terminator(level).ok()?;
    let (d, e) = qrcode::ec::construct_codewords(&bits.into_bytes(), version, level).ok()?;
    let mut canvas = Canvas::new(version, level);
    canvas.draw_all_functional_patterns();
    canvas.draw_data(&d, &e);
    canvas.apply_mask(mask);
    Some(grid_from_colors(
        tables::size(v as usize),
        &canvas.into_colors(),
    ))
}

fn payload_for(v: usize, level: usize, seed: usize) -> Vec<u8> {
    // About half the capacity, in a mix of modes.
    let blocks = tables::Blocks::of(
        v,
        [
            tables::Level::L,
            tables::Level::M,
            tables::Level::Q,
            tables::Level::H,
        ][level],
    );
    let room = blocks.data_total() / 2;
    match seed % 3 {
        0 => (0..room)
            .map(|i| b"abcdefghijklmnopqrstuvwxyz/:.-_?"[(i * 7 + seed) % 32])
            .collect(),
        1 => (0..room * 2)
            .map(|i| b'0' + ((i * 3 + seed) % 10) as u8)
            .collect(),
        _ => (0..room)
            .map(|i| b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 $%*+-./:"[(i * 5 + seed) % 45])
            .collect(),
    }
}

#[test]
fn decodes_every_version_and_level() {
    for v in 1..=40usize {
        for level in 0..4 {
            let data = payload_for(v, level, v + level);
            let code = QrCode::with_version(&data, Version::Normal(v as i16), ec(level))
                .unwrap_or_else(|e| panic!("encode v{v} l{level}: {e:?}"));
            let p = decode::decode(&grid_of(&code)).unwrap_or_else(|| panic!("v{v} l{level}"));
            assert!(p.complete, "v{v} l{level}");
            assert_eq!(p.bytes, data, "v{v} l{level}");
        }
    }
}

#[test]
fn decodes_every_mask() {
    let masks = [
        MaskPattern::Checkerboard,
        MaskPattern::HorizontalLines,
        MaskPattern::VerticalLines,
        MaskPattern::DiagonalLines,
        MaskPattern::LargeCheckerboard,
        MaskPattern::Fields,
        MaskPattern::Diamonds,
        MaskPattern::Meadow,
    ];
    for mask in masks {
        for v in [5, 7, 10, 13] {
            let g = code_with_mask(DISCORD_LOGIN.as_bytes(), v, EcLevel::M, mask).expect("encode");
            let p = decode::decode(&g).expect("decode");
            assert!(p.complete, "{mask:?} v{v}");
            assert_eq!(p.bytes, DISCORD_LOGIN.as_bytes());
        }
    }
}

#[test]
fn function_modules_match_the_encoder() {
    for v in 1..=40usize {
        let code =
            QrCode::with_version(b"1", Version::Normal(v as i16), EcLevel::L).expect("encode");
        let n = code.width();
        let map = decode::function_map(v);
        // The encoder's check leaves out the version information blocks.
        let version_info = |x: usize, y: usize| {
            v >= 7 && ((x >= n - 11 && x < n - 8 && y < 6) || (y >= n - 11 && y < n - 8 && x < 6))
        };
        for y in 0..n {
            for x in 0..n {
                let want = code.is_functional(x, y) || version_info(x, y);
                assert_eq!(map[y * n + x], want, "v{v} ({x},{y})");
            }
        }
    }
}

#[test]
fn corrects_damaged_modules_and_reads_mirrored_codes() {
    let code = QrCode::with_error_correction_level(DISCORD_LOGIN, EcLevel::H).expect("encode");
    let mut g = grid_of(&code);
    let n = g.size;
    // Flip a scattering of data modules (well inside what H corrects).
    let mut flipped = 0;
    for i in (0..n * n).step_by(37) {
        let (x, y) = (i % n, i / n);
        if !code.is_functional(x, y) {
            g.bits[i] = !g.bits[i];
            flipped += 1;
        }
    }
    assert!(flipped > 10);
    let p = decode::decode(&g).expect("decode");
    assert!(p.complete);
    assert_eq!(p.bytes, DISCORD_LOGIN.as_bytes());

    // Drawn mirrored (rows and columns swapped).
    let clean = grid_of(&code);
    let mut mirrored = vec![false; n * n];
    for y in 0..n {
        for x in 0..n {
            mirrored[x * n + y] = clean.bits[y * n + x];
        }
    }
    let p = decode::decode(&Grid {
        size: n,
        bits: mirrored,
    })
    .expect("decode");
    assert_eq!(p.bytes, DISCORD_LOGIN.as_bytes());
}

#[test]
fn a_code_with_only_its_first_block_intact_still_reads_as_a_login() {
    // Version 6-M: four blocks of 27 data codewords; the first holds the
    // start of the payload. Wreck the other three beyond correction.
    let version = Version::Normal(6);
    let mut bits = Bits::new(version);
    bits.push_byte_data(DISCORD_LOGIN.as_bytes()).expect("bits");
    bits.push_terminator(EcLevel::M).expect("bits");
    let (mut d, e) =
        qrcode::ec::construct_codewords(&bits.into_bytes(), version, EcLevel::M).expect("ec");
    for (i, c) in d.iter_mut().enumerate() {
        if i % 4 != 0 {
            *c ^= 0x5A;
        }
    }
    let mut canvas = Canvas::new(version, EcLevel::M);
    canvas.draw_all_functional_patterns();
    canvas.draw_data(&d, &e);
    canvas.apply_mask(MaskPattern::Diamonds);
    let g = grid_from_colors(41, &canvas.into_colors());
    let p = decode::decode(&g).expect("format is intact");
    assert!(!p.complete);
    assert!(super::login::is_login(&p.bytes));
}

// ---- pictures ---------------------------------------------------------------

#[derive(Clone, Copy)]
struct Look {
    /// Pixels per module (may be fractional; then edges are smoothed).
    module: f32,
    /// Quiet zone around the code, in modules.
    quiet: f32,
    /// Dark and light colour of the code (luma); swap them for a code drawn
    /// light-on-dark.
    dark: u8,
    light: u8,
    /// The page around the quiet zone.
    page: u8,
}

const LIGHT_PAGE: Look = Look {
    module: 4.0,
    quiet: 4.0,
    dark: 0,
    light: 255,
    page: 255,
};

fn gray(v: u8) -> [u8; 4] {
    [v, v, v, 255]
}

/// Busy page: rows of glyph-like marks, so the code sits among "text".
fn page(w: u32, h: u32, base: u8) -> CpuImage {
    let mut img = CpuImage::filled(w, h, gray(base));
    let ink = if base > 128 { 30 } else { 220 };
    let mut s: u32 = 7;
    for line in (6..h.saturating_sub(14)).step_by(22) {
        let mut x = 8;
        while x + 12 < w {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let gw = 3 + (s >> 28);
            let gh = 6 + ((s >> 24) & 7);
            if (s >> 20) & 7 != 0 {
                for yy in line + (14 - gh)..line + 14 {
                    for xx in x..x + gw {
                        img.set_pixel(xx, yy, gray(ink));
                    }
                }
            }
            x += gw + 2 + ((s >> 16) & 3);
        }
    }
    img
}

/// Draw a code at (x, y) (top-left of its quiet zone). Returns the code's
/// own rect (no quiet zone) in image pixels.
fn draw(img: &mut CpuImage, g: &Grid, at: (u32, u32), look: Look) -> Rect {
    let n = g.size as f32;
    let side = ((n + 2.0 * look.quiet) * look.module).ceil() as u32;
    let smooth = look.module.fract() != 0.0;
    for py in 0..side {
        for px in 0..side {
            let (ix, iy) = (at.0 + px, at.1 + py);
            if ix >= img.width || iy >= img.height {
                continue;
            }
            let samples = if smooth { 4 } else { 1 };
            let mut dark = 0;
            for sy in 0..samples {
                for sx in 0..samples {
                    let fx =
                        (px as f32 + (sx as f32 + 0.5) / samples as f32) / look.module - look.quiet;
                    let fy =
                        (py as f32 + (sy as f32 + 0.5) / samples as f32) / look.module - look.quiet;
                    if fx >= 0.0
                        && fy >= 0.0
                        && fx < n
                        && fy < n
                        && g.bits[fy as usize * g.size + fx as usize]
                    {
                        dark += 1;
                    }
                }
            }
            let t = dark as f32 / (samples * samples) as f32;
            let v = look.light as f32 + (look.dark as f32 - look.light as f32) * t;
            img.set_pixel(ix, iy, gray(v.round() as u8));
        }
    }
    let q = (look.quiet * look.module).round() as i32;
    Rect::new(
        at.0 as i32 + q,
        at.1 as i32 + q,
        (n * look.module).round() as i32,
        (n * look.module).round() as i32,
    )
}

/// The codes a scan finds.
fn codes(img: &CpuImage, area: Rect) -> Vec<QrFind> {
    scan(img, area).codes
}

fn whole(img: &CpuImage) -> Rect {
    Rect::new(0, 0, img.width as i32, img.height as i32)
}

fn assert_covers(found: Rect, code: Rect, module: f32) {
    let slack = (module * 2.0).ceil() as i32 + 4;
    assert!(
        found.contains(&code),
        "found {found:?} doesn't cover {code:?}"
    );
    assert!(
        found.x >= code.x - slack
            && found.y >= code.y - slack
            && found.right() <= code.right() + slack
            && found.bottom() <= code.bottom() + slack,
        "found {found:?} much bigger than {code:?}"
    );
}

fn login_grid(level: EcLevel) -> Grid {
    grid_of(&QrCode::with_error_correction_level(DISCORD_LOGIN, level).expect("encode"))
}

#[test]
fn finds_login_codes_at_every_scale_and_theme() {
    let themes = [
        // Light page.
        LIGHT_PAGE,
        // Dark page with the code on a white card (how most apps show it).
        Look {
            page: 40,
            ..LIGHT_PAGE
        },
        // Drawn light-on-dark.
        Look {
            dark: 230,
            light: 35,
            page: 35,
            ..LIGHT_PAGE
        },
        // Low contrast gray on gray.
        Look {
            dark: 70,
            light: 200,
            page: 200,
            ..LIGHT_PAGE
        },
    ];
    let g = login_grid(EcLevel::M);
    for (ti, theme) in themes.iter().enumerate() {
        for module in [1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 6.0, 8.0] {
            for quiet in [1.0, 2.0, 4.0] {
                let look = Look {
                    module,
                    quiet,
                    ..*theme
                };
                let mut img = page(900, 700, theme.page);
                let code = draw(&mut img, &g, (170, 90), look);
                let found = codes(&img, whole(&img));
                assert_eq!(found.len(), 1, "theme {ti} module {module} quiet {quiet}");
                assert_eq!(
                    found[0].kind,
                    QrKind::Login,
                    "theme {ti} module {module} quiet {quiet}"
                );
                assert!(found[0].complete);
                assert_covers(found[0].rect, code, module);
            }
        }
    }
}

#[test]
fn tells_logins_from_other_codes() {
    let other = grid_of(&QrCode::new(PLAIN).expect("encode"));
    let login = login_grid(EcLevel::L);
    let mut img = page(1000, 500, 245);
    let a = draw(&mut img, &other, (40, 60), LIGHT_PAGE);
    let b = draw(
        &mut img,
        &login,
        (520, 60),
        Look {
            module: 3.0,
            ..LIGHT_PAGE
        },
    );
    let mut found = codes(&img, whole(&img));
    found.sort_by_key(|f| f.rect.x);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].kind, QrKind::Other);
    assert_covers(found[0].rect, a, 4.0);
    assert_eq!(found[1].kind, QrKind::Login);
    assert_covers(found[1].rect, b, 3.0);
}

#[test]
fn a_logo_over_the_middle_doesnt_hide_a_login() {
    for level in [EcLevel::Q, EcLevel::H] {
        let g = login_grid(level);
        let mut img = page(600, 600, 250);
        let look = Look {
            module: 5.0,
            ..LIGHT_PAGE
        };
        let code = draw(&mut img, &g, (60, 60), look);
        // A round avatar on a white plate, a fifth of the code's width.
        let side = code.w / 5;
        let (cx, cy) = (code.x + code.w / 2, code.y + code.h / 2);
        for y in cy - side / 2..cy + side / 2 {
            for x in cx - side / 2..cx + side / 2 {
                let d = ((x - cx).pow(2) + (y - cy).pow(2)) as f32;
                let v = if d < (side as f32 * 0.4).powi(2) {
                    90
                } else {
                    255
                };
                img.set_pixel(x as u32, y as u32, gray(v));
            }
        }
        let found = codes(&img, whole(&img));
        assert_eq!(found.len(), 1, "{level:?}");
        assert_eq!(found[0].kind, QrKind::Login, "{level:?}");
    }
}

#[test]
fn a_code_that_cant_be_read_is_still_a_code() {
    let code = QrCode::new(PLAIN).expect("encode");
    let mut g = grid_of(&code);
    let n = g.size;
    // Scramble every data module: finders and timing stay, nothing reads.
    let mut s: u32 = 99;
    for y in 0..n {
        for x in 0..n {
            if !code.is_functional(x, y) {
                s = s.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                g.bits[y * n + x] = (s >> 16) & 1 == 1;
            }
        }
    }
    let mut img = page(400, 400, 255);
    let r = draw(&mut img, &g, (50, 50), LIGHT_PAGE);
    let found = codes(&img, whole(&img));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].kind, QrKind::Unreadable);
    assert!(!found[0].complete);
    assert_covers(found[0].rect, r, 4.0);
}

#[test]
fn only_the_given_area_is_looked_at() {
    let g = login_grid(EcLevel::M);
    let mut img = page(800, 400, 255);
    let code = draw(&mut img, &g, (400, 40), LIGHT_PAGE);
    assert!(codes(&img, Rect::new(0, 0, 380, 400)).is_empty());
    let found = codes(&img, Rect::new(380, 0, 420, 400));
    assert_eq!(found.len(), 1);
    assert_covers(found[0].rect, code, 4.0);
    // Rects outside the image are clipped, tiny ones give nothing.
    assert!(codes(&img, Rect::new(-50, -50, 40, 40)).is_empty());
    assert_eq!(codes(&img, Rect::new(300, -100, 700, 800)).len(), 1);
}

#[test]
fn pictures_without_codes_give_nothing() {
    // Text-like page, whole and cut into bands at every height (the edges
    // of what changed cut through lines of text).
    for base in [250, 30] {
        let img = page(1280, 720, base);
        assert!(codes(&img, whole(&img)).is_empty());
        for top in (0..680).step_by(7) {
            let s = scan(&img, Rect::new(0, top, 1280, 40 + top % 50));
            assert!(
                s.codes.is_empty() && s.loose.is_empty(),
                "page {base}, band at {top}: {s:?}"
            );
        }
    }
    // Noise.
    let mut noise = CpuImage::new(400, 300);
    let mut s: u32 = 3;
    for y in 0..300 {
        for x in 0..400 {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            noise.set_pixel(x, y, gray((s >> 24) as u8));
        }
    }
    assert!(codes(&noise, whole(&noise)).is_empty());
    // Three bullseye icons in an L: finder-like, but no timing pattern.
    let mut icons = CpuImage::filled(400, 400, gray(255));
    let target = |img: &mut CpuImage, x0: u32, y0: u32| {
        for y in 0..28 {
            for x in 0..28 {
                let ring = (x / 4).min(y / 4).min(6 - x / 4).min(6 - y / 4);
                if ring != 1 {
                    img.set_pixel(x0 + x, y0 + y, gray(0));
                }
            }
        }
    };
    target(&mut icons, 40, 40);
    target(&mut icons, 240, 40);
    target(&mut icons, 40, 240);
    assert!(codes(&icons, whole(&icons)).is_empty());
}

#[test]
fn only_square_finders_are_left_loose() {
    // A selected radio button (ring, gap, dot) passes the run check across
    // and down, but it's round.
    let mut img = CpuImage::filled(200, 120, gray(255));
    for y in 0..120u32 {
        for x in 0..100u32 {
            let d = (((x as f32 - 50.0).powi(2) + (y as f32 - 60.0).powi(2)).sqrt()) / 4.0;
            if d < 1.5 || (2.5..3.5).contains(&d) {
                img.set_pixel(x, y, gray(0));
            }
        }
    }
    // A finder pattern on its own, square.
    let g = login_grid(EcLevel::M);
    let mut tl = Grid {
        size: 7,
        bits: vec![false; 49],
    };
    for y in 0..7 {
        for x in 0..7 {
            tl.bits[y * 7 + x] = g.bits[y * g.size + x];
        }
    }
    draw(
        &mut img,
        &tl,
        (130, 40),
        Look {
            quiet: 1.0,
            ..LIGHT_PAGE
        },
    );
    let s = scan(&img, whole(&img));
    assert!(s.codes.is_empty());
    assert_eq!(s.loose.len(), 1, "{:?}", s.loose);
    let f = s.loose[0].finder;
    assert!(f.contains(&Rect::new(134, 44, 28, 28)), "{f:?}");
    assert!(s.loose[0].reach.contains(&f) && s.loose[0].reach.w > 300);
}

fn desktop(img: &CpuImage) -> Rect {
    Rect::new(0, 0, img.width as i32, img.height as i32)
}

#[test]
fn a_code_cut_by_its_region_is_found_in_the_frame_around_it() {
    let g = login_grid(EcLevel::M);
    let mut img = page(900, 600, 250);
    let code = draw(&mut img, &g, (300, 150), LIGHT_PAGE);
    // The region read covers only the code's top rows (a strip that
    // changed); the frame's image holds the rest as context.
    let strip = Rect::new(0, code.y - 10, 900, 60);
    let f = find_in(&img, (0, 0), &[strip], desktop(&img), &[], None);
    assert_eq!(f.candidates.len(), 1, "{:?}", f.candidates);
    assert_eq!(f.candidates[0].category, veil_core::Category::LoginQr);
    assert!(f.candidates[0].rect.contains(&code));
    assert!(f.read_again.is_empty());
}

#[test]
fn a_code_reaching_past_the_frame_is_read_again_and_its_finders_covered_meanwhile() {
    let g = login_grid(EcLevel::M);
    let mut screen = page(1200, 900, 250);
    let code = draw(&mut screen, &g, (300, 300), LIGHT_PAGE);
    // The frame carried only a band through the code's top finders (a
    // refresh band, or a strip a scroll revealed), at desktop y 280..380.
    let band = Rect::new(0, 280, 1200, 100);
    let mut img = CpuImage::new(1200, 100);
    for y in 0..100 {
        for x in 0..1200 {
            img.set_pixel(x, y, screen.pixel(x, y + 280));
        }
    }
    let f = find_in(&img, (band.x, band.y), &[band], desktop(&screen), &[], None);
    // Both top finders are covered as "checking" until the read.
    let checking: Vec<_> = f
        .candidates
        .iter()
        .filter(|c| c.category == veil_core::Category::Unverified)
        .collect();
    assert_eq!(checking.len(), 2, "{:?}", f.candidates);
    assert!(
        f.candidates
            .iter()
            .all(|c| c.category == veil_core::Category::Unverified)
    );
    let left = Rect::new(code.x, code.y, 28, 28);
    let right = Rect::new(code.right() - 28, code.y, 28, 28);
    assert!(checking.iter().any(|c| c.rect.contains(&left)));
    assert!(checking.iter().any(|c| c.rect.contains(&right)));
    // The area to read again holds the whole code and stays on screen.
    assert_eq!(f.read_again.len(), 1);
    assert!(f.read_again[0].contains(&code), "{:?}", f.read_again);
    assert!(desktop(&screen).contains(&f.read_again[0]));

    // Reading that area from a newer frame finds the code.
    let again = f.read_again[0];
    let mut img2 = CpuImage::new(again.w as u32, again.h as u32);
    for y in 0..again.h {
        for x in 0..again.w {
            img2.set_pixel(
                x as u32,
                y as u32,
                screen.pixel((x + again.x) as u32, (y + again.y) as u32),
            );
        }
    }
    let f2 = find_in(
        &img2,
        (again.x, again.y),
        &[again],
        desktop(&screen),
        &[],
        None,
    );
    assert_eq!(f2.candidates.len(), 1);
    assert_eq!(f2.candidates[0].category, veil_core::Category::LoginQr);
    assert!(f2.read_again.is_empty());
}

#[test]
fn a_code_cut_by_the_screen_edge_isnt_asked_for_again() {
    let g = login_grid(EcLevel::M);
    let mut screen = page(800, 400, 250);
    let code = draw(&mut screen, &g, (200, 0), LIGHT_PAGE);
    // The screen ends halfway down the code: everything visible is here.
    let visible = Rect::new(0, 0, 800, code.y + code.h / 2);
    let mut img = CpuImage::new(800, visible.h as u32);
    for y in 0..visible.h as u32 {
        for x in 0..800 {
            img.set_pixel(x, y, screen.pixel(x, y));
        }
    }
    let f = find_in(&img, (0, 0), &[visible], visible, &[], None);
    assert!(f.read_again.is_empty());
    assert!(f.candidates.is_empty(), "{:?}", f.candidates);
}

#[test]
fn codes_get_the_window_under_their_middle() {
    use veil_core::scene::{AppIdentity, WindowInfo, WindowKind};
    let g = login_grid(EcLevel::M);
    let mut img = page(900, 600, 250);
    let code = draw(&mut img, &g, (500, 100), LIGHT_PAGE);
    let win = |id, rect| WindowInfo {
        id,
        pid: 1,
        rect,
        z: id as u32,
        app: AppIdentity::default(),
        kind: WindowKind::Normal,
        url: None,
        private_browsing: Default::default(),
        foreground: false,
        verified: false,
        first_seen_ms: 0,
    };
    let windows = vec![
        win(1, Rect::new(0, 0, 450, 600)),
        win(2, Rect::new(450, 0, 450, 600)),
    ];
    let f = find_in(
        &img,
        (0, 0),
        &[desktop(&img)],
        desktop(&img),
        &windows,
        None,
    );
    assert_eq!(f.candidates.len(), 1);
    assert_eq!(f.candidates[0].window, Some(2));
    assert!(f.candidates[0].rect.contains(&code));
    let shared = find_in(
        &img,
        (0, 0),
        &[desktop(&img)],
        desktop(&img),
        &windows,
        Some(9),
    );
    assert_eq!(shared.candidates[0].window, Some(9));
}

#[test]
fn a_code_that_cant_be_read_is_covered_as_a_login() {
    // It may be one: a login drawn with soft edges, under a big logo, or in
    // a format Veil doesn't know. Login QR codes are on by default; all
    // other QR codes aren't.
    let code = QrCode::new(PLAIN).expect("encode");
    let mut g = grid_of(&code);
    let n = g.size;
    let mut s: u32 = 5;
    for y in 0..n {
        for x in 0..n {
            if !code.is_functional(x, y) {
                s = s.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                g.bits[y * n + x] = (s >> 16) & 1 == 1;
            }
        }
    }
    let mut img = page(400, 400, 255);
    let r = draw(&mut img, &g, (50, 50), LIGHT_PAGE);
    let f = find_in(&img, (0, 0), &[desktop(&img)], desktop(&img), &[], None);
    assert_eq!(f.candidates.len(), 1, "{:?}", f.candidates);
    assert_eq!(f.candidates[0].category, veil_core::Category::LoginQr);
    assert!(f.candidates[0].rect.contains(&r));
    // A code read in full that isn't a login stays "any other QR code".
    let mut img = page(400, 400, 255);
    draw(&mut img, &grid_of(&code), (50, 50), LIGHT_PAGE);
    let f = find_in(&img, (0, 0), &[desktop(&img)], desktop(&img), &[], None);
    assert_eq!(f.candidates.len(), 1);
    assert_eq!(f.candidates[0].category, veil_core::Category::QrCode);
}

#[test]
fn a_nudged_reading_that_says_login_is_kept() {
    use super::best_reading;
    let part = Some((QrKind::Login, false));
    assert_eq!(
        best_reading(None, [None, part, None].into_iter()),
        (QrKind::Login, false)
    );
    // A complete reading wins, and ends the tries.
    assert_eq!(
        best_reading(None, [part, Some((QrKind::Other, true))].into_iter()),
        (QrKind::Other, true)
    );
    assert_eq!(
        best_reading(
            Some((QrKind::Login, true)),
            std::iter::from_fn(|| -> Option<Option<(QrKind, bool)>> { panic!("tried") })
        ),
        (QrKind::Login, true)
    );
    assert_eq!(
        best_reading(None, [None, None].into_iter()),
        (QrKind::Unreadable, false)
    );
}

#[test]
fn codes_side_by_side_are_each_covered() {
    let g = login_grid(EcLevel::M);
    let look = Look {
        quiet: 1.0,
        ..LIGHT_PAGE
    };
    let mut img = page(700, 300, 255);
    let side = ((g.size as f32 + 2.0) * look.module) as u32;
    let a = draw(&mut img, &g, (20, 20), look);
    // One module of white between them: their boxes overlap.
    let b = draw(&mut img, &g, (20 + side - 4, 24), look);
    let f = find_in(&img, (0, 0), &[desktop(&img)], desktop(&img), &[], None);
    assert_eq!(f.candidates.len(), 2, "{:?}", f.candidates);
    assert!(f.candidates.iter().any(|c| c.rect.contains(&a)));
    assert!(f.candidates.iter().any(|c| c.rect.contains(&b)));
    // The same code seen from two overlapping areas is still one.
    let f = find_in(
        &img,
        (0, 0),
        &[Rect::new(0, 0, 400, 300), Rect::new(0, 0, 700, 300)],
        desktop(&img),
        &[],
        None,
    );
    assert_eq!(f.candidates.len(), 2, "{:?}", f.candidates);
}

/// The middle square of a finder whose top-left corner is at `at`.
fn finder_middle(at: (i32, i32), module: f32) -> Rect {
    let m = module;
    Rect::new(
        at.0 + (2.0 * m) as i32,
        at.1 + (2.0 * m) as i32,
        (3.0 * m) as i32,
        (3.0 * m) as i32,
    )
}

#[test]
fn finders_too_many_to_try_are_covered_not_ignored() {
    // Big finder-shaped squares crowd out a small code's finders: past the
    // cap, the ones not tried are covered as they are.
    let g = login_grid(EcLevel::M);
    let mut one = Grid {
        size: 7,
        bits: vec![false; 49],
    };
    for y in 0..7 {
        for x in 0..7 {
            one.bits[y * 7 + x] = g.bits[y * g.size + x];
        }
    }
    let big = Look {
        module: 6.0,
        quiet: 1.0,
        ..LIGHT_PAGE
    };
    let mut img = CpuImage::filled(1300, 720, gray(255));
    for i in 0..48u32 {
        let x = 20 + (i % 12) * 100 + (i / 12 % 2) * 37;
        let y = 20 + (i / 12) * 110 + (i % 3) * 13;
        draw(&mut img, &one, (x, y), big);
    }
    let small = Look {
        module: 2.0,
        quiet: 2.0,
        ..LIGHT_PAGE
    };
    let code = draw(&mut img, &g, (40, 560), small);
    let f = find_in(&img, (0, 0), &[desktop(&img)], desktop(&img), &[], None);
    let n = g.size as i32;
    let corner = |mx: i32, my: i32| (code.x + mx * 2, code.y + my * 2);
    for at in [corner(0, 0), corner(n - 7, 0), corner(0, n - 7)] {
        let mid = finder_middle(at, 2.0);
        assert!(
            f.candidates
                .iter()
                .any(|c| c.category == veil_core::Category::LoginQr && c.rect.contains(&mid)),
            "finder at {at:?} not covered: {:?}",
            f.candidates
        );
    }
}

#[test]
fn mostly_inside_is_three_quarters() {
    use super::mostly_inside;
    let a = Rect::new(0, 0, 100, 100);
    assert!(mostly_inside(&a, &a));
    assert!(mostly_inside(&a, &Rect::new(0, 20, 100, 100)));
    assert!(!mostly_inside(&a, &Rect::new(0, 30, 100, 100)));
    assert!(!mostly_inside(&a, &Rect::new(500, 0, 10, 10)));
}

#[test]
fn areas_mostly_asked_for_lately_wait_their_turn() {
    use super::ReadAgainGate;
    use std::time::{Duration, Instant};
    let t = Instant::now();
    let ms = |n| t + Duration::from_millis(n);
    let mut gate = ReadAgainGate::new(Duration::from_millis(1000));
    let a = Rect::new(0, 0, 100, 100);
    assert_eq!(gate.ask(vec![a], ms(0)), vec![a]);
    // The same area a little further up, twice: held back, the newest kept.
    let (b, c) = (a.offset(0, -5), a.offset(0, -10));
    assert!(gate.ask(vec![b], ms(100)).is_empty());
    assert!(gate.ask(vec![c], ms(200)).is_empty());
    assert!(gate.holding());
    // Somewhere else: asked for at once.
    let far = Rect::new(500, 0, 100, 100);
    assert_eq!(gate.ask(vec![far], ms(300)), vec![far]);
    // Once the gap is over the held area is asked for, with nothing new.
    assert!(gate.ask(vec![], ms(900)).is_empty());
    assert_eq!(gate.ask(vec![], ms(1000)), vec![c]);
    assert!(!gate.holding());
    assert!(gate.ask(vec![c], ms(1100)).is_empty());
    gate.clear();
    assert!(!gate.holding());
    assert_eq!(gate.ask(vec![c], ms(1200)), vec![c]);
}

/// `r` (inside the picture) copied out of `img`.
fn crop(img: &CpuImage, r: Rect) -> CpuImage {
    let mut out = CpuImage::new(r.w as u32, r.h as u32);
    let row = r.w as usize * 4;
    for y in 0..r.h as usize {
        let s = (r.y as usize + y) * img.stride as usize + r.x as usize * 4;
        let d = y * out.stride as usize;
        out.data[d..d + row].copy_from_slice(&img.data[s..s + row]);
    }
    out
}

/// A login code scrolls up into a viewport whose bottom edge is at
/// `bottom`, `step` rows a round, read the way capture and the dispatcher
/// read a scroll the screen follows: only the 64 px tile rows holding new
/// pixels changed, read with 32 px around them; covers move up with the
/// content; a read replaces the covers inside it; areas asked to be read
/// again are read whole the round after (a round every 100 ms, through the
/// dispatcher's gate). At no point may all three finders show with none
/// covered, and in the end the code is covered as a login.
fn scroll_in(g: &Grid, module: f32, step: i32, bottom: i32) {
    use std::time::{Duration, Instant};
    use veil_core::Category;
    const TILE: i32 = 64;
    const AROUND: i32 = 32;
    let look = Look {
        module,
        ..LIGHT_PAGE
    };
    let side = ((g.size as f32 + 2.0 * look.quiet) * module).ceil() as i32;
    let (w, h) = (side + 160, bottom + 80);
    let mut content = page(w as u32, (2 * bottom + side) as u32, 250);
    let code = draw(&mut content, g, (110, bottom as u32), look);
    let scope = Rect::new(0, 0, w, h);
    let mut screen = CpuImage::filled(w as u32, h as u32, gray(200));
    let row = w as usize * 4;
    let n = g.size as i32;
    let corner = |mx: i32, my: i32, offset: i32| {
        (
            code.x + (mx as f32 * module) as i32,
            code.y - offset + (my as f32 * module) as i32,
        )
    };
    let mut covers: Vec<(Rect, Category)> = Vec::new();
    let mut gate = super::ReadAgainGate::new(Duration::from_millis(1000));
    let start = Instant::now();
    let mut pending: Vec<Rect> = Vec::new();
    let apply = |covers: &mut Vec<(Rect, Category)>, read: Rect, found: &Found| {
        covers.retain(|(r, _)| !read.contains(r));
        covers.extend(found.candidates.iter().map(|c| (c.rect, c.category)));
    };
    let last = code.bottom() + 40 - bottom;
    let (mut offset, mut round) = (0, 0u32);
    loop {
        let moved = step.min(last - offset);
        offset += moved;
        for (r, _) in covers.iter_mut() {
            if r.y + r.h / 2 < bottom {
                r.y -= moved;
            }
        }
        for y in 0..bottom as usize {
            let s = (y + offset as usize) * content.stride as usize;
            let d = y * screen.stride as usize;
            screen.data[d..d + row].copy_from_slice(&content.data[s..s + row]);
        }
        let mut wanted = Vec::new();
        for a in std::mem::take(&mut pending) {
            let f = find_in(&crop(&screen, a), (a.x, a.y), &[a], scope, &[], None);
            apply(&mut covers, a, &f);
            wanted.extend(f.read_again);
        }
        if moved > 0 {
            let top = (bottom - moved).div_euclid(TILE) * TILE;
            let end = (bottom + TILE - 1).div_euclid(TILE) * TILE;
            let read = Rect::new(0, top - AROUND, w, end - top + 2 * AROUND).intersect(&scope);
            let f = find_in(
                &crop(&screen, read),
                (read.x, read.y),
                &[read],
                scope,
                &[],
                None,
            );
            apply(&mut covers, read, &f);
            wanted.extend(f.read_again);
        }
        pending.extend(gate.ask(wanted, start + Duration::from_millis(100 * round as u64)));
        let finders = [
            corner(0, 0, offset),
            corner(n - 7, 0, offset),
            corner(0, n - 7, offset),
        ];
        let shown = finders.iter().all(|&(x, y)| {
            Rect::new(0, 0, w, bottom).contains(&Rect::new(
                x,
                y,
                (7.0 * module) as i32,
                (7.0 * module) as i32,
            ))
        });
        let hidden = finders.iter().any(|&at| {
            let mid = finder_middle(at, module);
            covers
                .iter()
                .any(|(r, c)| *c != Category::QrCode && r.contains(&mid))
        });
        assert!(
            !shown || hidden,
            "module {module} step {step} bottom {bottom}: scannable at offset {offset}: {covers:?}"
        );
        round += 1;
        if moved == 0 && pending.is_empty() && !gate.holding() {
            break;
        }
        assert!(round < 1000);
    }
    let now = code.offset(0, -offset);
    assert!(
        covers
            .iter()
            .any(|(r, c)| *c == Category::LoginQr && r.contains(&now)),
        "module {module} step {step} bottom {bottom}: not covered in the end: {covers:?}"
    );
}

#[test]
fn a_code_scrolling_in_a_few_rows_at_a_time_is_never_left_scannable() {
    // Finders 28 to 56 px (Discord's QR login at 100% to 200%), a few rows
    // to a third of a tile a round, the viewport's edge at several places
    // in its tile: first where the new rows start a tile, so only they and
    // the 32 px around them are read.
    let g = login_grid(EcLevel::M);
    for module in [4.0, 6.0, 8.0] {
        for step in [2, 7, 23] {
            for bottom in [576 + step, 600, 630] {
                scroll_in(&g, module, step, bottom);
            }
        }
    }
}

/// Cost of a scan over a full 1080p screen with one code on it. Run with
/// `cargo test --release -p veil-sense --lib qr::tests::scan_cost -- --ignored --nocapture`.
#[test]
#[ignore]
fn scan_cost() {
    let g = login_grid(EcLevel::M);
    let mut img = page(1920, 1080, 248);
    draw(&mut img, &g, (900, 400), LIGHT_PAGE);
    let empty = page(1920, 1080, 248);
    for (name, img) in [("with a code", &img), ("text only", &empty)] {
        let runs = 20;
        let t = std::time::Instant::now();
        let mut n = 0;
        for _ in 0..runs {
            n += codes(img, whole(img)).len();
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / runs as f64;
        println!("1920x1080 {name}: {ms:.2} ms per scan ({} codes)", n / runs);
    }
}
