//! A style per type, and labels and blocks that follow the theme.

use super::*;

fn ctx(scheme: ColorScheme) -> Context {
    Context { scheme, key: 42 }
}

#[test]
fn each_type_uses_its_own_style() {
    let mut s = StyleConfig {
        kind: HideStyle::Blur,
        color: "#000000".into(),
        label: false,
        ..StyleConfig::default()
    };
    s.by_type.insert(Category::Password, HideStyle::Solid);
    s.by_type.insert(Category::Phone, HideStyle::Pixelate);
    let (pw, email, phone) = (
        Rect::new(10, 10, 120, 30),
        Rect::new(10, 60, 120, 30),
        Rect::new(10, 110, 120, 30),
    );
    let before = screen();
    let mut img = before.clone();
    apply_with(
        &mut img,
        &[
            CoverOp {
                rect: pw,
                category: Category::Password,
            },
            CoverOp {
                rect: email,
                category: Category::Email,
            },
            CoverOp {
                rect: phone,
                category: Category::Phone,
            },
        ],
        &s,
        &ctx(ColorScheme::Dark),
    );
    // Password: a black block.
    for (x, y) in [(10, 10), (60, 25), (129, 39)] {
        assert_eq!(img.pixel(x, y), [0, 0, 0, 0xFF]);
    }
    // Email: blurred like the default style alone would.
    let mut blurred = before.clone();
    apply_with(
        &mut blurred,
        &[CoverOp {
            rect: email,
            category: Category::Email,
        }],
        &StyleConfig {
            by_type: Default::default(),
            ..s.clone()
        },
        &ctx(ColorScheme::Dark),
    );
    for y in email.y..email.bottom() {
        for x in email.x..email.right() {
            assert_eq!(
                img.pixel(x as u32, y as u32),
                blurred.pixel(x as u32, y as u32)
            );
        }
    }
    // Phone: flat blocks as wide as the line is tall.
    let row: Vec<_> = (phone.x..phone.right())
        .map(|x| img.pixel(x as u32, phone.y as u32))
        .collect();
    let runs = row.windows(2).filter(|w| w[0] != w[1]).count() + 1;
    assert!(runs <= 120 / 30, "{runs} blocks across");
    assert_outside_unchanged(&before, &img, &[pw, email, phone]);
}

#[test]
fn the_default_look_is_unchanged_and_ignores_the_theme() {
    let s = StyleConfig {
        kind: HideStyle::Solid,
        color: "#336699".into(),
        label: false,
        ..StyleConfig::default()
    };
    assert!(!s.match_theme);
    for scheme in [ColorScheme::Dark, ColorScheme::Light] {
        let p = palette(&s, scheme);
        assert_eq!(p.block, [0x99, 0x66, 0x33, 0xFF]);
        assert_eq!(p.pill, DARK.pill);
        assert_eq!(p.ink, DARK.ink);
    }
    // A colour that doesn't parse still covers, in the default colour.
    let bad = StyleConfig {
        color: "nope".into(),
        ..s
    };
    assert_eq!(palette(&bad, ColorScheme::Light).block, DEFAULT_COLOR);
}

#[test]
fn matching_the_theme_changes_blocks_and_labels() {
    let s = StyleConfig {
        kind: HideStyle::Solid,
        color: "#ff00ff".into(),
        label: true,
        match_theme: true,
        ..StyleConfig::default()
    };
    assert_eq!(palette(&s, ColorScheme::Dark), DARK);
    assert_eq!(palette(&s, ColorScheme::Light), LIGHT);

    let r = Rect::new(10, 40, 300, 100);
    let draw = |scheme| {
        let mut img = CpuImage::filled(W, H, [0x80, 0x80, 0x80, 0xFF]);
        apply_with(
            &mut img,
            &[CoverOp {
                rect: r,
                category: Category::Email,
            }],
            &s,
            &ctx(scheme),
        );
        img
    };
    let dark = draw(ColorScheme::Dark);
    let light = draw(ColorScheme::Light);
    // Blocks: the theme's colour, not the configured one.
    assert_eq!(dark.pixel(12, 42), DARK.block);
    assert_eq!(light.pixel(12, 42), LIGHT.block);
    // Labels: light text on a dark pill, dark text on a light pill.
    let luma = |p: [u8; 4]| (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) / 3;
    let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
    let span: Vec<_> = (r.x + 40..r.right() - 40)
        .map(|x| {
            (
                dark.pixel(x as u32, cy as u32),
                light.pixel(x as u32, cy as u32),
            )
        })
        .collect();
    let dark_text = span.iter().filter(|(d, _)| luma(*d) > 200).count();
    let light_text = span.iter().filter(|(_, l)| luma(*l) < 90).count();
    assert!(
        dark_text > 10 && light_text > 10,
        "{dark_text} {light_text}"
    );
    // The pill itself: dark on dark, light on light.
    let pill_dark = dark.pixel((cx - 120) as u32, cy as u32);
    let pill_light = light.pixel((cx - 120) as u32, cy as u32);
    assert!(luma(pill_dark) < 40, "{pill_dark:?}");
    assert!(luma(pill_light) > 230, "{pill_light:?}");
}

#[test]
fn the_strongest_style_wins_where_covers_overlap() {
    // A password field shown solid, an unverified 64 px tile (blur) over its
    // lower half, and a card number (pixelate) over both. They come sorted
    // by position, as the GPU gets them: the tile after the field.
    let mut s = StyleConfig {
        kind: HideStyle::Blur,
        color: "#102030".into(),
        label: false,
        ..StyleConfig::default()
    };
    s.by_type.insert(Category::Password, HideStyle::Solid);
    s.by_type.insert(Category::PaymentCard, HideStyle::Pixelate);
    let card = CoverOp {
        rect: Rect::new(150, 30, 140, 70),
        category: Category::PaymentCard,
    };
    let field = CoverOp {
        rect: Rect::new(40, 40, 200, 40),
        category: Category::Password,
    };
    let tile = CoverOp {
        rect: Rect::new(60, 60, 64, 64),
        category: Category::Unverified,
    };
    let page = screen();
    let alone = |op: &CoverOp| {
        let mut img = page.clone();
        apply_with(
            &mut img,
            std::slice::from_ref(op),
            &s,
            &ctx(ColorScheme::Dark),
        );
        img
    };
    let (card_alone, tile_alone) = (alone(&card), alone(&tile));
    let ops = [card.clone(), field.clone(), tile.clone()];
    let mut out = page.clone();
    apply_with(&mut out, &ops, &s, &ctx(ColorScheme::Dark));
    let block = parse_color("#102030").expect("colour");
    for y in 0..H as i32 {
        for x in 0..W as i32 {
            let p = out.pixel(x as u32, y as u32);
            let at = |op: &CoverOp| op.rect.contains_point(x, y);
            let want = if at(&field) {
                block
            } else if at(&card) {
                card_alone.pixel(x as u32, y as u32)
            } else if at(&tile) {
                tile_alone.pixel(x as u32, y as u32)
            } else {
                page.pixel(x as u32, y as u32)
            };
            assert_eq!(p, want, "({x},{y})");
        }
    }
    // The order they come in doesn't matter.
    for order in [[2, 1, 0], [1, 2, 0], [0, 2, 1], [2, 0, 1], [1, 0, 2]] {
        let mut img = page.clone();
        let ops: Vec<CoverOp> = order.iter().map(|&i| ops[i].clone()).collect();
        apply_with(&mut img, &ops, &s, &ctx(ColorScheme::Dark));
        assert!(img == out, "order {order:?}");
    }
}
