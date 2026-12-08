use super::*;

const W: u32 = 320;
const H: u32 = 200;

/// A synthetic "screen": light background with dark text-like strokes
/// (1–2 px lines and dots, like glyphs at ~12 px).
fn screen() -> CpuImage {
    let mut img = CpuImage::filled(W, H, [0xF0, 0xF0, 0xF0, 0xFF]);
    for y in 0..H {
        for x in 0..W {
            let glyph_row = (y / 14) % 2 == 0;
            let stroke = (x % 7 == 0 || x % 7 == 3) && (y % 14) < 10;
            let dot = (x * 13 + y * 7) % 11 == 0;
            if glyph_row && (stroke || dot) {
                img.set_pixel(x, y, [0x20, 0x20, 0x20, 0xFF]);
            }
        }
    }
    img
}

fn style(kind: HideStyle) -> StyleConfig {
    StyleConfig {
        kind,
        label: false,
        ..StyleConfig::default()
    }
}

/// Sum of absolute differences between horizontal and vertical neighbours
/// (luma) inside `r`: high for text, near zero for a smooth blur.
fn edge_energy(img: &CpuImage, r: Rect) -> f64 {
    let luma = |x: i32, y: i32| {
        let p = img.pixel(x as u32, y as u32);
        0.114 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.299 * f64::from(p[2])
    };
    let mut e = 0.0;
    for y in r.y..r.bottom() - 1 {
        for x in r.x..r.right() - 1 {
            e += (luma(x + 1, y) - luma(x, y)).abs() + (luma(x, y + 1) - luma(x, y)).abs();
        }
    }
    e
}

fn assert_outside_unchanged(before: &CpuImage, after: &CpuImage, covered: &[Rect]) {
    for y in 0..before.height {
        for x in 0..before.width {
            if covered.iter().any(|r| r.contains_point(x as i32, y as i32)) {
                continue;
            }
            assert_eq!(
                before.pixel(x, y),
                after.pixel(x, y),
                "pixel ({x},{y}) outside the cover changed"
            );
        }
    }
}

fn changed_fraction(before: &CpuImage, after: &CpuImage, r: Rect) -> f64 {
    let mut changed = 0;
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            if before.pixel(x as u32, y as u32) != after.pixel(x as u32, y as u32) {
                changed += 1;
            }
        }
    }
    changed as f64 / r.area() as f64
}

#[test]
fn every_style_covers_exactly_the_rect() {
    let r = Rect::new(40, 30, 150, 60);
    for kind in [HideStyle::Blur, HideStyle::Solid, HideStyle::Pixelate] {
        let before = screen();
        let mut after = before.clone();
        apply(
            &mut after,
            &[CoverOp {
                rect: r,
                category: Category::Email,
            }],
            &style(kind),
        );
        assert_outside_unchanged(&before, &after, &[r]);
        assert!(
            changed_fraction(&before, &after, r) > 0.5,
            "{kind:?} left most pixels as they were"
        );
    }
}

#[test]
fn blur_removes_high_frequency_detail() {
    let r = Rect::new(20, 20, 260, 140);
    for strength in 1..=5 {
        let before = screen();
        let mut after = before.clone();
        let s = StyleConfig {
            blur_strength: strength,
            ..style(HideStyle::Blur)
        };
        apply(
            &mut after,
            &[CoverOp {
                rect: r,
                category: Category::ApiKey,
            }],
            &s,
        );
        let e0 = edge_energy(&before, r);
        let e1 = edge_energy(&after, r);
        assert!(
            e1 < e0 * 0.05,
            "strength {strength}: edge energy {e1} vs {e0}"
        );
    }
}

#[test]
fn blur_always_downsamples_heavily() {
    for strength in 0..=9 {
        for rect in [
            Rect::new(0, 0, 40, 16),
            Rect::new(0, 0, 300, 200),
            Rect::new(0, 0, 1920, 1080),
        ] {
            let f = blur_factor(strength, rect);
            assert!((12..=24).contains(&f), "{f}");
        }
    }
    // Stronger and bigger means coarser.
    let big = Rect::new(0, 0, 1000, 800);
    assert!(blur_factor(5, big) >= blur_factor(1, big));
}

#[test]
fn blur_of_two_texts_with_equal_cell_averages_is_identical() {
    // Two different patterns whose 24×24 cell averages are equal: the output
    // can't tell them apart, so the original can't be recovered from it.
    let r = Rect::new(0, 0, 96, 48);
    let mut a = CpuImage::filled(96, 48, [0, 0, 0, 255]);
    let mut b = a.clone();
    for y in 0..48u32 {
        for x in 0..96u32 {
            let on_a = (x + y) % 2 == 0;
            let on_b = (x / 2 + y / 2) % 2 == 0;
            a.set_pixel(
                x,
                y,
                if on_a {
                    [255, 255, 255, 255]
                } else {
                    [0, 0, 0, 255]
                },
            );
            b.set_pixel(
                x,
                y,
                if on_b {
                    [255, 255, 255, 255]
                } else {
                    [0, 0, 0, 255]
                },
            );
        }
    }
    let s = StyleConfig {
        blur_strength: 5,
        ..style(HideStyle::Blur)
    };
    assert_eq!(blur_factor(5, r), 22);
    let op = [CoverOp {
        rect: r,
        category: Category::Password,
    }];
    // Use a factor that divides the pattern period evenly: 22 doesn't divide
    // 96, so compare per-cell averages instead of exact pixels.
    apply(&mut a, &op, &s);
    apply(&mut b, &op, &s);
    let diff: i64 = a
        .data
        .iter()
        .zip(&b.data)
        .map(|(x, y)| (i64::from(*x) - i64::from(*y)).abs())
        .sum();
    let mean_diff = diff as f64 / a.data.len() as f64;
    assert!(mean_diff < 6.0, "outputs differ by {mean_diff} per channel");
}

#[test]
fn solid_uses_the_configured_colour() {
    let r = Rect::new(10, 10, 50, 50);
    let mut img = screen();
    let s = StyleConfig {
        color: "#336699".into(),
        ..style(HideStyle::Solid)
    };
    apply(
        &mut img,
        &[CoverOp {
            rect: r,
            category: Category::Email,
        }],
        &s,
    );
    assert_eq!(img.pixel(30, 30), [0x99, 0x66, 0x33, 0xFF]);
    // An invalid colour falls back to the default instead of skipping the cover.
    let mut img = screen();
    let s = StyleConfig {
        color: "red".into(),
        ..style(HideStyle::Solid)
    };
    apply(
        &mut img,
        &[CoverOp {
            rect: r,
            category: Category::Email,
        }],
        &s,
    );
    assert_eq!(img.pixel(30, 30), DEFAULT_COLOR);
}

fn bright_pixels(img: &CpuImage, r: Rect) -> Vec<(i32, i32)> {
    let mut v = Vec::new();
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            let p = img.pixel(x as u32, y as u32);
            if p[0] > 0xE0 && p[1] > 0xE0 && p[2] > 0xE0 {
                v.push((x, y));
            }
        }
    }
    v
}

#[test]
fn label_renders_centred_when_it_fits() {
    let r = Rect::new(10, 40, 300, 100);
    let mut img = CpuImage::filled(W, H, [0, 0, 0, 255]);
    let s = StyleConfig {
        kind: HideStyle::Solid,
        color: "#000000".into(),
        label: true,
        label_shows_type: true,
        blur_strength: 3,
        ..StyleConfig::default()
    };
    apply(
        &mut img,
        &[CoverOp {
            rect: r,
            category: Category::Email,
        }],
        &s,
    );
    let text = bright_pixels(&img, r);
    assert!(text.len() > 100, "label text should be drawn");
    let (min_x, max_x) = (
        text.iter().map(|p| p.0).min().unwrap(),
        text.iter().map(|p| p.0).max().unwrap(),
    );
    let (min_y, max_y) = (
        text.iter().map(|p| p.1).min().unwrap(),
        text.iter().map(|p| p.1).max().unwrap(),
    );
    let (cx, cy) = ((min_x + max_x) / 2, (min_y + max_y) / 2);
    assert!((cx - (r.x + r.w / 2)).abs() <= 4, "centred horizontally");
    assert!((cy - (r.y + r.h / 2)).abs() <= 6, "centred vertically");
    // The pill is darker-than-white but visible over a black cover? It's dark
    // grey: check one pill pixel left of the text.
    let pill = img.pixel((min_x - 4) as u32, cy as u32);
    assert!(pill[0] > 0x10 && pill[0] < 0x40, "{pill:?}");
    // Nothing outside the rect.
    assert!(
        bright_pixels(&img, Rect::new(0, 0, W as i32, H as i32))
            .iter()
            .all(|&(x, y)| r.contains_point(x, y))
    );

    // The long text doesn't fit a narrow rect, the short one does.
    let narrow = Rect::new(0, 0, 110, 30);
    assert!(label_layout(narrow, &label_text(Category::Email, true), 1).is_none());
    assert!(label_layout(narrow, "Hidden by Veil", 1).is_some());
    let mut img = CpuImage::filled(W, H, [0, 0, 0, 255]);
    apply(
        &mut img,
        &[CoverOp {
            rect: narrow,
            category: Category::Email,
        }],
        &s,
    );
    assert!(!bright_pixels(&img, narrow).is_empty());
}

#[test]
fn label_skipped_when_it_does_not_fit_or_is_off() {
    let s = StyleConfig {
        kind: HideStyle::Solid,
        color: "#000000".into(),
        label: true,
        label_shows_type: true,
        blur_strength: 3,
        ..StyleConfig::default()
    };
    let tiny = Rect::new(5, 5, 60, 12);
    let mut img = CpuImage::filled(W, H, [0, 0, 0, 255]);
    apply(
        &mut img,
        &[CoverOp {
            rect: tiny,
            category: Category::Email,
        }],
        &s,
    );
    assert!(bright_pixels(&img, tiny).is_empty());

    let big = Rect::new(10, 40, 300, 100);
    let mut img = CpuImage::filled(W, H, [0, 0, 0, 255]);
    let off = StyleConfig { label: false, ..s };
    apply(
        &mut img,
        &[CoverOp {
            rect: big,
            category: Category::Email,
        }],
        &off,
    );
    assert!(bright_pixels(&img, big).is_empty());
}

#[test]
fn label_text_and_font_coverage() {
    assert_eq!(label_text(Category::Email, true), "Hidden by Veil · Email");
    assert_eq!(label_text(Category::Email, false), "Hidden by Veil");
    assert_eq!(label_text(Category::Manual, true), "Hidden by Veil");
    for &c in Category::ALL {
        for ch in label_text(c, true).chars() {
            assert!(font::glyph(ch).is_some(), "no glyph for {ch:?}");
        }
    }
    for c in ' '..='~' {
        assert!(font::glyph(c).is_some());
    }
    assert!(font::glyph('é').is_none());
    assert_eq!(font::text_width(""), 0);
    assert_eq!(font::text_width("ab"), 11);
}

#[test]
fn covers_are_clipped_to_the_image() {
    let before = screen();
    let mut after = before.clone();
    let r = Rect::new(-50, 150, 200, 200);
    for kind in [HideStyle::Blur, HideStyle::Solid, HideStyle::Pixelate] {
        let mut img = before.clone();
        apply(
            &mut img,
            &[CoverOp {
                rect: r,
                category: Category::Email,
            }],
            &style(kind),
        );
        let visible = r.intersect(&Rect::new(0, 0, W as i32, H as i32));
        assert_outside_unchanged(&before, &img, &[visible]);
        assert!(changed_fraction(&before, &img, visible) > 0.5);
    }
    // Entirely outside: nothing happens.
    apply(
        &mut after,
        &[CoverOp {
            rect: Rect::new(1000, 1000, 10, 10),
            category: Category::Email,
        }],
        &style(HideStyle::Blur),
    );
    assert_eq!(before, after);
}

#[test]
fn deterministic_output() {
    let r = Rect::new(30, 30, 200, 100);
    for kind in [HideStyle::Blur, HideStyle::Pixelate] {
        let mut a = screen();
        let mut b = screen();
        let op = [CoverOp {
            rect: r,
            category: Category::Email,
        }];
        apply(&mut a, &op, &style(kind));
        apply(&mut b, &op, &style(kind));
        assert_eq!(a, b);
    }
}

#[test]
fn malformed_images_do_not_panic() {
    let op = [CoverOp {
        rect: Rect::new(0, 0, 100, 100),
        category: Category::Email,
    }];
    let mut short = CpuImage::new(64, 64);
    short.data.truncate(64 * 4 * 10 + 7);
    apply(&mut short, &op, &StyleConfig::default());
    let mut narrow = CpuImage::new(64, 64);
    narrow.stride = 2;
    apply(&mut narrow, &op, &StyleConfig::default());
    let mut empty = CpuImage::new(0, 0);
    apply(&mut empty, &op, &StyleConfig::default());
}

#[test]
fn colours_parse() {
    assert_eq!(parse_color("#1e1f22"), Some([0x22, 0x1F, 0x1E, 0xFF]));
    assert_eq!(parse_color("#FFFFFF"), Some([0xFF; 4]));
    assert_eq!(parse_color("1e1f22"), None);
    assert_eq!(parse_color("#12345"), None);
    assert_eq!(parse_color("#ééé"), None);
}

mod pixelate;
mod styles;
