//! Renders every overlay style offscreen with the real Direct2D painter and
//! checks where pixels land.
//!
//! Manual: `cargo test -p veil-capture -- --ignored --nocapture highlight_paint`.
//! Set `VEIL_OVERLAY_SHOTS` to a folder to also write a picture of every
//! preset over a fake screen (synthetic content only) as BMP files.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1CreateFactory,
    ID2D1DCRenderTarget,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SelectObject,
};

use veil_core::config::{
    OverlayAnimation, OverlayColorMode, OverlayConfig, OverlayLabels, OverlayPreset, OverlayStyle,
    OverlayUnverified,
};

use super::*;

/// A transparent BGRA bitmap with a Direct2D DC render target bound to it.
struct Offscreen {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    rt: ID2D1DCRenderTarget,
    w: i32,
    h: i32,
}

impl Offscreen {
    fn new(w: i32, h: i32) -> Self {
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                .expect("DIB section");
            let old = SelectObject(dc, bmp.into());
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("D2D factory");
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = factory
                .CreateDCRenderTarget(&props)
                .expect("DC render target");
            rt.BindDC(
                dc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                },
            )
            .expect("BindDC");
            Self {
                dc,
                bmp,
                old,
                bits: bits as *mut u8,
                rt,
                w,
                h,
            }
        }
    }

    fn draw(&self, f: impl FnOnce(&ID2D1RenderTarget)) {
        unsafe {
            self.rt.BeginDraw();
            self.rt.Clear(Some(&D2D1_COLOR_F::default()));
            f(&self.rt);
            self.rt.EndDraw(None, None).expect("EndDraw");
            let _ = GdiFlush();
        }
    }

    /// (b, g, r, a), premultiplied.
    fn px(&self, x: i32, y: i32) -> [u8; 4] {
        assert!(x >= 0 && y >= 0 && x < self.w && y < self.h);
        let i = ((y * self.w + x) * 4) as usize;
        unsafe { std::slice::from_raw_parts(self.bits.add(i), 4) }
            .try_into()
            .unwrap()
    }

    fn alpha(&self, x: i32, y: i32) -> u8 {
        self.px(x, y)[3]
    }

    fn pixels(&self) -> Vec<u8> {
        unsafe { std::slice::from_raw_parts(self.bits, (self.w * self.h * 4) as usize) }.to_vec()
    }
}

impl Drop for Offscreen {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

fn hl(rect: Rect, category: Category) -> Highlight {
    Highlight {
        rect,
        unverified: category == Category::Unverified,
        category,
    }
}

/// The preset's look, with no padding and no animation so geometry is exact.
fn look_for(style: OverlayStyle, labels: OverlayLabels) -> OverlayLook {
    let preset = OverlayPreset::ALL
        .iter()
        .copied()
        .find(|p| {
            let mut c = OverlayConfig::default();
            p.apply(&mut c);
            c.style == style
        })
        .unwrap();
    let mut cfg = OverlayConfig::default();
    preset.apply(&mut cfg);
    cfg.padding = 0;
    cfg.labels = labels;
    cfg.animation = OverlayAnimation::None;
    OverlayLook::resolve(&cfg, false)
}

const ITEM: Rect = Rect::new(100, 100, 200, 40);

fn render(look: OverlayLook, items: &[Highlight]) -> Offscreen {
    let s = Offscreen::new(400, 300);
    let mut p = HighlightPainter::new(look);
    s.draw(|rt| {
        p.draw_highlights(rt, items, (0, 0), 1.0, 10_000);
    });
    s
}

#[test]
#[ignore = "needs Direct2D"]
fn highlight_paint_puts_every_style_where_it_belongs() {
    let email = [hl(ITEM, Category::Email)];
    let far = |s: &Offscreen| s.alpha(380, 280);

    // Outline: a line just outside the edge, a faint fill inside.
    let s = render(look_for(OverlayStyle::Outline, OverlayLabels::Off), &email);
    assert!(s.alpha(200, 99) > 150, "top edge {:?}", s.px(200, 99));
    assert!(s.alpha(99, 120) > 150, "left edge");
    let inside = s.alpha(200, 120);
    assert!(inside > 0 && inside < 60, "faint fill {inside}");
    assert_eq!(far(&s), 0);

    // Corners: brackets at the corners, nothing in the middle of the edges.
    let s = render(look_for(OverlayStyle::Corners, OverlayLabels::Off), &email);
    assert!(s.alpha(104, 99) > 150, "top-left bracket");
    assert!(s.alpha(296, 140) > 150, "bottom-right bracket");
    assert_eq!(s.alpha(200, 99), 0, "middle of the top edge");
    assert_eq!(s.alpha(99, 120), 0, "middle of the left edge");
    assert_eq!(s.alpha(200, 120), 0, "no fill");

    // Underline: only below the thing.
    let s = render(
        look_for(OverlayStyle::Underline, OverlayLabels::Off),
        &email,
    );
    for y in 90..140 {
        for x in (90..310).step_by(5) {
            assert_eq!(s.alpha(x, y), 0, "underline painted at ({x},{y})");
        }
    }
    assert!(s.alpha(200, 143) > 150, "the bar {:?}", s.px(200, 143));

    // Tint: a wash inside, nothing around it.
    let s = render(look_for(OverlayStyle::Tint, OverlayLabels::Off), &email);
    let wash = s.alpha(200, 120);
    assert!(wash > 40 && wash < 120, "wash {wash}");
    assert_eq!(s.alpha(200, 96), 0);

    // Glow: a halo reaches well outside the line.
    let s = render(look_for(OverlayStyle::Glow, OverlayLabels::Off), &email);
    assert!(s.alpha(200, 99) > 150);
    let halo = s.alpha(200, 90);
    assert!(halo > 0 && halo < 120, "halo {halo}");
    assert_eq!(far(&s), 0);

    // Stripes: alternating stripes inside an outline.
    let s = render(look_for(OverlayStyle::Stripes, OverlayLabels::Off), &email);
    let row: Vec<u8> = (110..290).map(|x| s.alpha(x, 120)).collect();
    let on = row.iter().filter(|a| **a > 60).count();
    let off = row.iter().filter(|a| **a < 45).count();
    assert!(on > 20 && off > 20, "stripes on {on} off {off}");
    assert!(s.alpha(200, 99) > 150, "outline");

    // Blocks: solid.
    let s = render(look_for(OverlayStyle::Blocks, OverlayLabels::Off), &email);
    assert!(s.alpha(200, 120) > 220);
    assert!(s.alpha(102, 102) > 200);
    assert_eq!(s.alpha(200, 96), 0);

    // Dots: a pin on the top-left corner, barely anything elsewhere.
    let s = render(look_for(OverlayStyle::Dots, OverlayLabels::Off), &email);
    assert!(s.alpha(100, 100) > 220, "pin");
    assert!(s.alpha(200, 120) < 40);
    assert!(s.alpha(299, 120) < 40, "no outline");
}

#[test]
#[ignore = "needs Direct2D"]
fn highlight_paint_draws_labels_and_skips_hidden_checking_areas() {
    // A tag beside the highlight (a line of text), with readable text in it.
    let s = render(
        look_for(OverlayStyle::Outline, OverlayLabels::Tag),
        &[hl(ITEM, Category::Email)],
    );
    let (mut bg, mut ink) = (0, 0);
    for y in 112..128 {
        for x in 306..350 {
            let [b, g, r, a] = s.px(x, y);
            if a > 200 {
                bg += 1;
                if (b as u32 + g as u32 + r as u32) < 250 {
                    ink += 1;
                }
            }
        }
    }
    assert!(bg > 200, "tag pill beside the highlight ({bg} px)");
    assert!(ink > 10, "dark text on the sky-blue tag ({ink} px)");

    // An icon badge on the corner.
    let s = render(
        look_for(OverlayStyle::Outline, OverlayLabels::Icon),
        &[hl(ITEM, Category::Password)],
    );
    assert!(s.alpha(100, 100) > 220);
    assert!(s.alpha(106, 100) > 200, "badge is ~17 px wide");

    // "Checking" areas: hidden means not drawn at all.
    let mut look = look_for(OverlayStyle::Outline, OverlayLabels::Tag);
    look.unverified = OverlayUnverified::Hidden;
    let s = render(look, &[hl(ITEM, Category::Unverified)]);
    assert!(s.pixels().chunks(4).all(|p| p[3] == 0));

    // Highlights on another monitor don't reach this one.
    let s = Offscreen::new(400, 300);
    let mut p = HighlightPainter::default();
    s.draw(|rt| {
        p.draw_highlights(
            rt,
            &[hl(Rect::new(2100, 100, 200, 40), Category::Email)],
            (0, 0),
            1.0,
            10_000,
        );
    });
    assert!(s.pixels().chunks(4).all(|p| p[3] == 0));
}

#[test]
#[ignore = "needs Direct2D"]
fn highlight_paint_scales_with_dpi_and_animates_in() {
    let look = look_for(OverlayStyle::Outline, OverlayLabels::Off);
    let s = Offscreen::new(400, 300);
    let mut p = HighlightPainter::new(look.clone());
    s.draw(|rt| {
        p.draw_highlights(rt, &[hl(ITEM, Category::Email)], (0, 0), 2.0, 10_000);
    });
    // 2 px at 100% is 4 px at 200%: rows 96..100 are line.
    assert!(s.alpha(200, 96) > 150 && s.alpha(200, 99) > 150);

    // Fade: invisible on the first frame, there after FADE_MS.
    let mut look = look;
    look.animation = OverlayAnimation::Fade;
    let mut p = HighlightPainter::new(look);
    let items = [hl(ITEM, Category::Email)];
    let until = std::cell::Cell::new(None);
    s.draw(|rt| until.set(p.draw_highlights(rt, &items, (0, 0), 1.0, 50_000)));
    assert_eq!(s.alpha(200, 99), 0);
    assert_eq!(until.get(), Some(50_000 + crate::highlight_style::FADE_MS));
    s.draw(|rt| until.set(p.draw_highlights(rt, &items, (0, 0), 1.0, 50_100)));
    let mid = s.alpha(200, 99);
    assert!(mid > 0 && mid < 230, "half-way {mid}");
    s.draw(|rt| until.set(p.draw_highlights(rt, &items, (0, 0), 1.0, 51_000)));
    assert!(s.alpha(200, 99) > 200);
    assert_eq!(until.get(), None, "done animating");
}

#[test]
#[ignore = "needs Direct2D"]
fn highlight_paint_draws_colour_blind_marks() {
    // Off: nothing past the outline's top-right corner.
    let look = look_for(OverlayStyle::Outline, OverlayLabels::Off);
    let s = render(look.clone(), &[hl(ITEM, Category::Password)]);
    assert_eq!(s.alpha(305, 95), 0);

    // On: a chip just outside the corner, with a shape in it.
    let mut look = look;
    look.color_blind_safe = true;
    let patch = |s: &Offscreen| -> Vec<[u8; 4]> {
        let mut v = Vec::new();
        for y in 93..105 {
            for x in 296..308 {
                v.push(s.px(x, y));
            }
        }
        v
    };
    let asterisk = render(look.clone(), &[hl(ITEM, Category::Password)]);
    assert!(asterisk.alpha(305, 95) > 200, "chip at the corner");
    assert!(asterisk.alpha(301, 98) > 200);
    let dot = render(look.clone(), &[hl(ITEM, Category::Email)]);
    assert_ne!(patch(&asterisk), patch(&dot), "each kind has its own shape");

    // By kind, colour-blind safe: whole-app hides are Okabe-Ito blue.
    look.color_mode = OverlayColorMode::ByGroup;
    let s = render(look, &[hl(ITEM, Category::Manual)]);
    let [b, _, r, a] = s.px(301, 104);
    assert!(a > 200 && b > r, "blue chip, got b{b} r{r}");
}

// ---------------------------------------------------------------------------
// Pictures for review (synthetic content only).

fn write_bmp(path: &std::path::Path, w: i32, h: i32, bgra: &[u8]) {
    let mut out = Vec::with_capacity(54 + bgra.len());
    let size = 54 + bgra.len() as u32;
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&(-h).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    out.extend_from_slice(bgra);
    std::fs::write(path, out).expect("write bmp");
}

struct Mock {
    brush: ID2D1SolidColorBrush,
    body: IDWriteTextFormat,
    mono: IDWriteTextFormat,
    dwrite: IDWriteFactory,
}

impl Mock {
    fn new(rt: &ID2D1RenderTarget) -> Self {
        let dwrite: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.unwrap();
        let fmt = |family: &str, px: f32| unsafe {
            dwrite
                .CreateTextFormat(
                    &HSTRING::from(family),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    px,
                    w!("en-us"),
                )
                .unwrap()
        };
        Self {
            brush: unsafe { rt.CreateSolidColorBrush(&color([1.0; 4]), None) }.unwrap(),
            body: fmt("Segoe UI", 14.0),
            mono: fmt("Cascadia Mono", 13.0),
            dwrite: dwrite.clone(),
        }
    }

    fn fill(&self, rt: &ID2D1RenderTarget, r: RectF, radius: f32, c: u32) {
        let c = [
            ((c >> 16) & 0xFF) as f32 / 255.0,
            ((c >> 8) & 0xFF) as f32 / 255.0,
            (c & 0xFF) as f32 / 255.0,
            1.0,
        ];
        unsafe {
            self.brush.SetColor(&color(c));
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: d2d_rect(&r),
                    radiusX: radius,
                    radiusY: radius,
                },
                &self.brush,
            );
        }
    }

    /// Draw text and return its box as a highlight rect.
    fn text(&self, rt: &ID2D1RenderTarget, x: f32, y: f32, s: &str, c: u32, mono: bool) -> Rect {
        let wide: Vec<u16> = s.encode_utf16().collect();
        let f = if mono { &self.mono } else { &self.body };
        let layout = unsafe { self.dwrite.CreateTextLayout(&wide, f, 2000.0, 100.0) }.unwrap();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut m) }.unwrap();
        let c = [
            ((c >> 16) & 0xFF) as f32 / 255.0,
            ((c >> 8) & 0xFF) as f32 / 255.0,
            (c & 0xFF) as f32 / 255.0,
            1.0,
        ];
        unsafe {
            self.brush.SetColor(&color(c));
            rt.DrawTextLayout(
                Vector2 { x, y },
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
        Rect::new(
            x as i32 - 1,
            y as i32,
            m.width.ceil() as i32 + 2,
            m.height.ceil() as i32,
        )
    }
}

/// A fake desktop: a light settings window, a dark terminal, a toast.
fn fake_screen(rt: &ID2D1RenderTarget) -> Vec<Highlight> {
    let m = Mock::new(rt);
    let mut out = Vec::new();
    m.fill(rt, RectF::new(0.0, 0.0, 960.0, 440.0), 0.0, 0x2C3E5C);
    m.fill(rt, RectF::new(0.0, 300.0, 960.0, 440.0), 0.0, 0x3B5378);
    // Light window.
    m.fill(rt, RectF::new(24.0, 24.0, 470.0, 300.0), 10.0, 0xF6F6F9);
    m.fill(rt, RectF::new(24.0, 24.0, 470.0, 60.0), 10.0, 0xFFFFFF);
    m.text(rt, 44.0, 33.0, "Account settings", 0x55576A, false);
    for (i, (label, value, cat)) in [
        ("Email", "alex.example@example.com", Category::Email),
        ("Phone", "+1 (555) 010-4477", Category::Phone),
        ("Card", "4242 4242 4242 4242", Category::PaymentCard),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 88.0 + i as f32 * 44.0;
        m.text(rt, 48.0, y, label, 0x55576A, false);
        out.push(hl(m.text(rt, 190.0, y, value, 0x1B1B22, false), cat));
    }
    m.text(rt, 48.0, 222.0, "Member since 2021", 0x8A8C9C, false);
    // Dark terminal.
    m.fill(rt, RectF::new(494.0, 24.0, 936.0, 300.0), 10.0, 0x16161B);
    m.text(rt, 514.0, 34.0, "Terminal", 0x8A8B99, false);
    m.text(rt, 514.0, 74.0, "$ cat .env", 0xEDEDF2, true);
    out.push(hl(
        m.text(
            rt,
            514.0,
            98.0,
            "DEMO_TOKEN=veil-demo-not-a-secret",
            0xEDEDF2,
            true,
        ),
        Category::ApiKey,
    ));
    m.text(rt, 514.0, 122.0, "$ ip addr", 0xEDEDF2, true);
    out.push(hl(
        m.text(rt, 514.0, 146.0, "inet 203.0.113.42/24", 0xEDEDF2, true),
        Category::IpAddress,
    ));
    m.text(rt, 514.0, 186.0, "$ npm run build", 0xEDEDF2, true);
    out.push(hl(Rect::new(510, 206, 404, 72), Category::Unverified));
    m.text(rt, 514.0, 210.0, "building...", 0x8A8B99, true);
    // A toast.
    m.fill(rt, RectF::new(600.0, 330.0, 936.0, 414.0), 8.0, 0x24242B);
    m.text(rt, 618.0, 342.0, "New message", 0xEDEDF2, false);
    m.text(
        rt,
        618.0,
        366.0,
        "Sam: are you streaming tonight?",
        0xA8A9B8,
        false,
    );
    out.push(hl(
        Rect::new(600, 330, 336, 84),
        Category::SystemNotification,
    ));
    out
}

#[test]
#[ignore = "needs Direct2D; writes pictures when VEIL_OVERLAY_SHOTS is set"]
fn highlight_paint_pictures_of_every_preset() {
    let Ok(dir) = std::env::var("VEIL_OVERLAY_SHOTS") else {
        eprintln!("VEIL_OVERLAY_SHOTS not set; skipping pictures");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let shots: Vec<(String, OverlayConfig)> = OverlayPreset::ALL
        .iter()
        .map(|p| {
            let mut c = OverlayConfig::default();
            p.apply(&mut c);
            (format!("{p:?}").to_lowercase(), c)
        })
        .chain([
            (
                "classic-by-kind-icons".to_string(),
                OverlayConfig {
                    color_mode: OverlayColorMode::ByGroup,
                    labels: OverlayLabels::Icon,
                    ..OverlayConfig::default()
                },
            ),
            ("minimal-violet-tags".to_string(), {
                let mut c = OverlayConfig::default();
                OverlayPreset::Minimal.apply(&mut c);
                c.color = "#8e7cff".into();
                c.labels = OverlayLabels::Tag;
                c
            }),
            ("soft-by-kind".to_string(), {
                let mut c = OverlayConfig::default();
                OverlayPreset::Soft.apply(&mut c);
                c.color_mode = OverlayColorMode::ByGroup;
                c
            }),
        ])
        .collect();
    for (name, cfg) in shots {
        for scale in [1.0f32, 1.5] {
            let s = Offscreen::new((960.0 * scale) as i32, (440.0 * scale) as i32);
            let mut p = HighlightPainter::new(OverlayLook::resolve(&cfg, false));
            s.draw(|rt| unsafe {
                rt.SetTransform(&windows::Foundation::Numerics::Matrix3x2 {
                    m11: scale,
                    m22: scale,
                    ..Default::default()
                });
                let items = fake_screen(rt);
                rt.SetTransform(&windows::Foundation::Numerics::Matrix3x2::identity());
                let items: Vec<Highlight> = items
                    .into_iter()
                    .map(|h| Highlight {
                        rect: Rect::new(
                            (h.rect.x as f32 * scale) as i32,
                            (h.rect.y as f32 * scale) as i32,
                            (h.rect.w as f32 * scale) as i32,
                            (h.rect.h as f32 * scale) as i32,
                        ),
                        ..h
                    })
                    .collect();
                // First sight starts the entrance; draw again once it's over.
                p.draw_highlights(rt, &items, (0, 0), scale, 0);
                p.draw_highlights(rt, &items, (0, 0), scale, 100_000);
            });
            let suffix = if scale == 1.0 { "" } else { "@150" };
            write_bmp(
                &dir.join(format!("overlay-{name}{suffix}.bmp")),
                s.w,
                s.h,
                &s.pixels(),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Keeping off Veil's own windows, and the heads-up note card.

#[test]
#[ignore = "needs Direct2D"]
fn highlight_paint_clears_veil_window_areas_to_the_pixel() {
    let look = look_for(OverlayStyle::Outline, OverlayLabels::Tag);
    let items = [hl(ITEM, Category::Email)];
    // A Veil window over the right part of the box (x >= 180), tag included.
    let veil = Rect::new(180, 60, 300, 120);
    let s = Offscreen::new(400, 300);
    let mut p = HighlightPainter::new(look);
    let all = Rect::new(0, 0, 400, 300);
    s.draw(|rt| {
        p.draw_highlights(rt, &items, (0, 0), 1.0, 10_000);
        clear_areas(rt, &[veil], &all);
    });
    // The visible rest of the box still shows...
    assert!(s.alpha(120, 99) > 150, "left part of the top edge");
    assert!(s.alpha(99, 120) > 150, "left edge");
    assert!(s.alpha(179, 99) > 150, "right up to the Veil window");
    // ...and nothing is left on the Veil window, its edge exact.
    for y in veil.y..veil.bottom() {
        for x in veil.x..veil.right().min(400) {
            assert_eq!(s.alpha(x, y), 0, "drawn on the Veil window at ({x},{y})");
        }
    }
    // Only inside `within`: an update area that ends at x = 250 leaves the
    // rest to the update that covers it.
    let s = Offscreen::new(400, 300);
    let mut p = HighlightPainter::new(look_for(OverlayStyle::Outline, OverlayLabels::Off));
    s.draw(|rt| {
        p.draw_highlights(rt, &items, (0, 0), 1.0, 10_000);
        clear_areas(rt, &[veil], &Rect::new(0, 0, 250, 300));
    });
    assert_eq!(s.alpha(200, 99), 0);
    assert!(s.alpha(260, 99) > 150, "outside the update area: untouched");
}

#[test]
#[ignore = "needs Direct2D and DirectWrite"]
fn heads_up_note_paints_a_readable_card_at_any_scale() {
    use super::super::heads_up::{NoteFonts, paint_note};
    use crate::heads_up::{CARD_H, HeadsUp, SHADOW, window_size};

    let note = HeadsUp {
        title: "Your password manager is open. It's hidden.",
        detail: "Viewers see a cover. Only you can see this.",
        near: None,
    };
    let fonts = NoteFonts::new().expect("DirectWrite");
    for scale in [1.0f32, 1.5, 2.0] {
        let text = fonts.layout(&note, scale).expect("layout");
        let (w, h) = window_size(text.width(), scale);
        let s = Offscreen::new(w, h);
        s.draw(|rt| paint_note(rt, &text, (w, h), scale));
        let shadow = (SHADOW * scale) as i32;
        let mid_y = h / 2;
        // Opaque, dark card.
        let inset = (12.0 * scale) as i32;
        let [b, g, r, a] = s.px(w - shadow - inset, shadow + inset);
        assert!(a > 240, "card is opaque at {scale}: {a}");
        assert!(r < 60 && g < 60 && b < 60, "card is dark at {scale}");
        // Outside the card only a faint shadow, nothing at the very corner.
        assert!(s.alpha(0, 0) < 20, "corner at {scale}");
        assert!(s.alpha(w / 2, 1) < 40, "shadow above at {scale}");
        // The shield badge: accent coloured, left of the text.
        let badge_x = shadow + ((16.0 + 16.0) * scale) as i32;
        let [b, g, r, _] = s.px(badge_x, mid_y);
        assert!(
            b > 200 && r > 120 && g < r,
            "shield at {scale}: {:?}",
            [b, g, r]
        );
        // Text: light pixels in the text column, on both lines.
        let tx0 = shadow + ((16.0 + 32.0 + 12.0) * scale) as i32;
        let light = |y0: i32, y1: i32| {
            (y0..y1)
                .flat_map(|y| (tx0..w - shadow).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let [b, g, r, _] = s.px(x, y);
                    r > 150 && g > 150 && b > 150
                })
                .count()
        };
        let card_top = shadow;
        let card_mid = shadow + (CARD_H * scale / 2.0) as i32;
        assert!(light(card_top, card_mid) > 40, "title text at {scale}");
        assert!(light(card_mid, h - shadow) > 20, "detail text at {scale}");
    }
}

/// Premultiplied BGRA `top` over opaque `bottom`, in place.
fn composite(bottom: &mut [u8], top: &[u8]) {
    let (bottom, _) = bottom.as_chunks_mut::<4>();
    let (top, _) = top.as_chunks::<4>();
    for (d, s) in bottom.iter_mut().zip(top) {
        let a = s[3] as u32;
        for i in 0..3 {
            d[i] = (s[i] as u32 + d[i] as u32 * (255 - a) / 255).min(255) as u8;
        }
        d[3] = 255;
    }
}

#[test]
#[ignore = "needs Direct2D; writes pictures when VEIL_OVERLAY_SHOTS is set"]
fn highlight_paint_pictures_of_veil_windows_and_notes() {
    use super::super::heads_up::{NoteFonts, paint_note};
    use crate::heads_up::{HeadsUp, window_size};

    let Ok(dir) = std::env::var("VEIL_OVERLAY_SHOTS") else {
        eprintln!("VEIL_OVERLAY_SHOTS not set; skipping pictures");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (w, h) = (960, 440);
    // What the user sees: the fake screen with a Veil window over part of
    // it (the app's dark card, here over the terminal and the toast).
    let veil = Rect::new(560, 150, 340, 230);
    let screen = Offscreen::new(w, h);
    let items = std::cell::RefCell::new(Vec::new());
    screen.draw(|rt| {
        *items.borrow_mut() = fake_screen(rt);
        let m = Mock::new(rt);
        m.fill(
            rt,
            RectF::new(
                veil.x as f32,
                veil.y as f32,
                veil.right() as f32,
                veil.bottom() as f32,
            ),
            8.0,
            0x1E1F24,
        );
        m.fill(
            rt,
            RectF::new(
                veil.x as f32,
                veil.y as f32,
                veil.right() as f32,
                veil.y as f32 + 32.0,
            ),
            8.0,
            0x2A2B33,
        );
        m.text(
            rt,
            veil.x as f32 + 14.0,
            veil.y as f32 + 7.0,
            "Veil",
            0xC9C6FF,
            false,
        );
        m.text(
            rt,
            veil.x as f32 + 14.0,
            veil.y as f32 + 52.0,
            "Protecting your stream",
            0xEDEDF2,
            false,
        );
    });
    let items = items.into_inner();
    for (name, clip) in [("before", Vec::new()), ("after", vec![veil])] {
        let layer = Offscreen::new(w, h);
        let mut p = HighlightPainter::new(OverlayLook::default());
        let all = Rect::new(0, 0, w, h);
        layer.draw(|rt| {
            p.draw_highlights(rt, &items, (0, 0), 1.0, 0);
            p.draw_highlights(rt, &items, (0, 0), 1.0, 100_000);
            clear_areas(rt, &clip, &all);
        });
        let mut px = screen.pixels();
        composite(&mut px, &layer.pixels());
        write_bmp(&dir.join(format!("veil-window-{name}.bmp")), w, h, &px);
    }
    // The heads-up note on a light and a dark background, 100% and 150%.
    let fonts = NoteFonts::new().expect("DirectWrite");
    let note = HeadsUp {
        title: "Your password manager is open. It's hidden.",
        detail: "Viewers see a cover. Only you can see this.",
        near: None,
    };
    for scale in [1.0f32, 1.5] {
        let text = fonts.layout(&note, scale).unwrap();
        let (nw, nh) = window_size(text.width(), scale);
        let card = Offscreen::new(nw, nh);
        card.draw(|rt| paint_note(rt, &text, (nw, nh), scale));
        for (bg, shade) in [("light", 0xF3u8), ("dark", 0x2Cu8)] {
            let mut px: Vec<u8> = (0..nw * nh)
                .flat_map(|_| [shade, shade, shade, 255])
                .collect();
            composite(&mut px, &card.pixels());
            let suffix = if scale == 1.0 { "" } else { "@150" };
            write_bmp(&dir.join(format!("note-{bg}{suffix}.bmp")), nw, nh, &px);
        }
    }
}
