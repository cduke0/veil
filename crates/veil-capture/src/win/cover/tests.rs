//! GPU covers against the CPU reference, on a synthetic page with real
//! text (fake strings drawn with DirectWrite). `VEIL_STYLE_SHOTS=<dir>`
//! writes pictures of every step for checking by eye (never commit them).

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE, ID2D1Image,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_TEXT_METRICS,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::w;

use veil_core::Category;
use veil_core::compose::{self, Context, CoverOp, pixel};
use veil_core::config::{ColorScheme, HideStyle, StyleConfig};
use veil_core::frame::CpuImage;

use super::*;
use crate::style::{CoverStyles, label_font_px};
use crate::temporal::Cover;
use crate::win::text::TextRenderer;

const W: u32 = 720;
const H: u32 = 400;
const KEY: u64 = 0x0FAC_ADE5_5EED_1234;

fn rgb(c: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((c >> 16) & 0xFF) as f32 / 255.0,
        g: ((c >> 8) & 0xFF) as f32 / 255.0,
        b: (c & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

struct Page {
    paper: u32,
    ink: u32,
    side: u32,
}

const LIGHT_PAGE: Page = Page {
    paper: 0xF6F6F9,
    ink: 0x1B1B22,
    side: 0x2B2D31,
};
const DARK_PAGE: Page = Page {
    paper: 0x313338,
    ink: 0xDBDEE1,
    side: 0x1E1F22,
};

/// Lines of fake private text: (text, x, y). Returns each line's box.
fn draw_page(gpu: &Gpu, target: &Target, page: &Page, lines: &[(&str, f32, f32)]) -> Vec<Rect> {
    let ctx = &gpu.d2d;
    let format = unsafe {
        gpu.dwrite.CreateTextFormat(
            w!("Segoe UI"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            15.0,
            w!("en-us"),
        )
    }
    .expect("text format");
    let mut boxes = Vec::new();
    unsafe {
        ctx.SetTarget(target.bitmap.as_ref().expect("d2d bitmap"));
        ctx.BeginDraw();
        ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
        ctx.Clear(Some(&rgb(page.paper)));
        let brush = ctx
            .CreateSolidColorBrush(&rgb(page.side), None)
            .expect("brush");
        ctx.FillRectangle(
            &D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: 150.0,
                bottom: H as f32,
            },
            &brush,
        );
        brush.SetColor(&rgb(0x5D50EA));
        ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: Vector2 { x: 200.0, y: 50.0 },
                radiusX: 22.0,
                radiusY: 22.0,
            },
            &brush,
        );
        brush.SetColor(&rgb(page.ink));
        for (text, x, y) in lines {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let layout = gpu
                .dwrite
                .CreateTextLayout(&wide, &format, 1000.0, 100.0)
                .expect("layout");
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m).expect("metrics");
            ctx.DrawTextLayout(
                Vector2 { x: *x, y: *y },
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            // The box a detection would give: the line, a few px around it.
            boxes.push(Rect::new(
                *x as i32 - 3,
                *y as i32 - 2,
                m.width.ceil() as i32 + 6,
                m.height.ceil() as i32 + 4,
            ));
        }
        ctx.EndDraw(None, None).expect("end draw");
        ctx.SetTarget(None::<&ID2D1Image>);
        gpu.context.ClearState();
    }
    boxes
}

fn read(gpu: &Gpu, t: &Target) -> CpuImage {
    unsafe {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: t.w,
            Height: t.h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        gpu.device
            .CreateTexture2D(&desc, None, Some(&mut staging))
            .expect("staging");
        let staging = staging.expect("staging");
        gpu.context.CopyResource(&staging, &t.tex);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))
            .expect("map");
        let mut img = CpuImage::new(t.w, t.h);
        for y in 0..t.h as usize {
            let src = (map.pData as *const u8).add(y * map.RowPitch as usize);
            std::ptr::copy_nonoverlapping(
                src,
                img.data.as_mut_ptr().add(y * img.stride as usize),
                (t.w * 4) as usize,
            );
        }
        gpu.context.Unmap(&staging, 0);
        img
    }
}

fn write_bmp(name: &str, img: &CpuImage) {
    let Some(dir) = std::env::var_os("VEIL_STYLE_SHOTS") else {
        return;
    };
    let path = std::path::Path::new(&dir).join(name);
    let (w, h) = (img.width as i32, img.height as i32);
    let mut out = Vec::new();
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(54 + img.data.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&(-h).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    out.extend_from_slice(&img.data);
    std::fs::write(path, out).expect("write bmp");
}

struct Bench {
    gpu: Gpu,
    gfx: Gfx,
    painter: CoverPainter,
    src: Target,
    comp: Target,
}

impl Bench {
    fn new() -> Self {
        let gpu = Gpu::new().expect("gpu");
        let gfx = Gfx::new(&gpu).expect("gfx");
        let src = Target::new(&gpu, W, H, true).expect("src");
        let comp = Target::new(&gpu, W, H, true).expect("comp");
        Self {
            gpu,
            gfx,
            painter: CoverPainter::default(),
            src,
            comp,
        }
    }

    /// Copy the page into `comp` and draw the covers with their types'
    /// styles, as the pipeline does.
    fn cover(&mut self, covers: &[Cover], styles: &CoverStyles) {
        self.gfx
            .draw(
                &self.gpu,
                &self.comp.rtv,
                Rect::new(0, 0, W as i32, H as i32),
                &self.gfx.shaders.copy,
                Some(&self.src.srv),
                &Params::default(),
            )
            .expect("copy");
        self.painter
            .draw_all(
                &self.gpu,
                &self.gfx,
                &self.src.srv,
                &self.comp,
                (W, H),
                covers,
                styles,
                KEY,
            )
            .expect("covers");
        self.gfx.unbind(&self.gpu);
    }
}

/// The biggest difference between a block (averaged and mixed like
/// pixelate does) and the cover's mean: how close real text comes to the
/// dead zone.
fn text_deviation(page: &CpuImage, r: Rect) -> f32 {
    let g = pixel::grid(r.w, r.h, 1, page.height);
    let mut avg = Vec::new();
    for i in 0..g.cols {
        let (x0, x1) = pixel::span(i, g.cols, r.w);
        let mut sum = [0f32; 3];
        for y in r.y..r.bottom() {
            for x in r.x + x0..r.x + x1 {
                let p = page.pixel(x as u32, y as u32);
                for k in 0..3 {
                    sum[k] += f32::from(p[k]);
                }
            }
        }
        let n = ((x1 - x0) * r.h) as f32;
        avg.push(sum.map(|v| v / n));
    }
    let n = avg.len();
    let mean: Vec<f32> = (0..3)
        .map(|k| avg.iter().map(|a| a[k]).sum::<f32>() / n as f32)
        .collect();
    let mut worst = 0f32;
    for i in 0..n {
        let (l, c, rt) = (avg[i.saturating_sub(1)], avg[i], avg[(i + 1).min(n - 1)]);
        for k in 0..3 {
            let m = (l[k] + 2.0 * c[k] + rt[k]) / 4.0;
            worst = worst.max((m - mean[k]).abs());
        }
    }
    worst
}

fn pixelate_only() -> StyleConfig {
    StyleConfig {
        kind: HideStyle::Pixelate,
        label: false,
        ..StyleConfig::default()
    }
}

fn covers_of(rects: &[Rect], category: Category) -> Vec<Cover> {
    rects.iter().map(|&rect| Cover { rect, category }).collect()
}

#[test]
#[ignore = "manual Windows integration test (needs a GPU or WARP)"]
fn gpu_pixelate_matches_the_cpu_reference() {
    let mut b = Bench::new();
    let lines = [
        ("alex.example@example.com", 180.0, 90.0),
        ("4242 4242 4242 4242", 180.0, 130.0),
        ("+1 (555) 010-4477", 180.0, 170.0),
        ("hunter2-correct-horse-battery", 180.0, 210.0),
    ];
    let mut boxes = draw_page(&b.gpu, &b.src, &LIGHT_PAGE, &lines);
    // A window-sized cover (several rows, a sidebar edge, the avatar) and
    // one sticking out of the frame.
    boxes.push(Rect::new(20, 20, 500, 360));
    boxes.push(Rect::new(600, 300, 200, 200));
    let page = read(&b.gpu, &b.src);
    write_bmp("page-light.bmp", &page);

    let style = pixelate_only();
    let styles = CoverStyles::new(&style, ColorScheme::Dark);
    // One cover at a time, so overlapping covers compare cleanly.
    let mut worst = 0;
    let mut off = 0usize;
    let mut total = 0usize;
    let mut shot = page.clone();
    for (n, r) in boxes.iter().enumerate() {
        let covers = covers_of(&[*r], Category::Email);
        b.cover(&covers, &styles);
        let gpu_out = read(&b.gpu, &b.comp);
        let mut cpu_out = page.clone();
        compose::apply_with(
            &mut cpu_out,
            &[CoverOp {
                rect: *r,
                category: Category::Email,
            }],
            &style,
            &Context {
                scheme: ColorScheme::Dark,
                key: KEY,
            },
        );
        let vis = r.intersect(&Rect::new(0, 0, W as i32, H as i32));
        for y in 0..H {
            for x in 0..W {
                let (g, c) = (gpu_out.pixel(x, y), cpu_out.pixel(x, y));
                if !vis.contains_point(x as i32, y as i32) {
                    assert_eq!(g, page.pixel(x, y), "cover {n}: ({x},{y}) outside changed");
                    continue;
                }
                total += 1;
                let d = (0..3)
                    .map(|k| (i32::from(g[k]) - i32::from(c[k])).abs())
                    .max()
                    .unwrap_or(0);
                worst = worst.max(d);
                if d > 0 {
                    off += 1;
                }
                if n < lines.len() {
                    shot.set_pixel(x, y, g);
                }
            }
        }
        if n < lines.len() {
            let margin = text_deviation(&page, vis);
            eprintln!("line {n}: biggest block difference from the mean {margin:.1}");
            assert!(margin < pixel::DEAD_ZONE * 0.6, "line {n}: {margin}");
            // A line of text: every block is in the dead zone, so the GPU
            // and the reference agree exactly.
            for y in vis.y..vis.bottom() {
                for x in vis.x..vis.right() {
                    assert_eq!(
                        gpu_out.pixel(x as u32, y as u32),
                        cpu_out.pixel(x as u32, y as u32),
                        "line {n} at ({x},{y})"
                    );
                }
            }
        }
        if n == 4 {
            write_bmp("pixelate-window-gpu.bmp", &gpu_out);
            write_bmp("pixelate-window-cpu.bmp", &cpu_out);
        }
    }
    eprintln!("GPU vs CPU pixelate: {off} of {total} pixels differ, by at most {worst} levels");
    assert!(worst <= pixel::STEP as i32, "worst {worst}");
    assert!(off * 500 <= total, "{off} of {total} pixels differ");
    write_bmp("pixelate-lines-gpu.bmp", &shot);
}

#[test]
#[ignore = "manual Windows integration test (needs a GPU or WARP)"]
fn gpu_pixelate_shows_two_strings_under_one_box_the_same() {
    // Real font, same digits in a different order: the same box, the same
    // ink. A plain pixelation would differ; the GPU output is identical.
    let mut b = Bench::new();
    let a = draw_page(
        &b.gpu,
        &b.src,
        &LIGHT_PAGE,
        &[("5281 0743 6912 4705", 180.0, 120.0)],
    );
    let page_a = read(&b.gpu, &b.src);
    let styles = CoverStyles::new(&pixelate_only(), ColorScheme::Dark);
    b.cover(&covers_of(&a, Category::PaymentCard), &styles);
    let out_a = read(&b.gpu, &b.comp);
    let bx = draw_page(
        &b.gpu,
        &b.src,
        &LIGHT_PAGE,
        &[("0743 5281 4705 6912", 180.0, 120.0)],
    );
    let page_b = read(&b.gpu, &b.src);
    assert_eq!(a, bx, "tabular digits: the same box");
    let r = a[0];
    let differs = (r.y..r.bottom()).any(|y| {
        (r.x..r.right())
            .any(|x| page_a.pixel(x as u32, y as u32) != page_b.pixel(x as u32, y as u32))
    });
    assert!(differs, "the two pages must differ under the box");
    b.cover(&covers_of(&bx, Category::PaymentCard), &styles);
    let out_b = read(&b.gpu, &b.comp);
    for y in 0..H {
        for x in 0..W {
            assert_eq!(out_a.pixel(x, y), out_b.pixel(x, y), "({x},{y})");
        }
    }
    write_bmp("two-strings-a.bmp", &page_a);
    write_bmp("two-strings-b.bmp", &page_b);
    write_bmp("two-strings-pixelated.bmp", &out_a);
}

#[test]
#[ignore = "manual Windows integration test (needs a GPU or WARP)"]
fn gpu_styles_per_type_and_theme_labels() {
    let mut b = Bench::new();
    let lines = [
        ("alex.example@example.com", 180.0, 90.0),
        ("hunter2-correct-horse", 180.0, 140.0),
        ("4242 4242 4242 4242", 180.0, 190.0),
    ];
    let cats = [Category::Email, Category::Password, Category::PaymentCard];
    let mut style = StyleConfig {
        kind: HideStyle::Blur,
        label: true,
        match_theme: true,
        ..StyleConfig::default()
    };
    style.by_type.insert(Category::Password, HideStyle::Solid);
    style
        .by_type
        .insert(Category::PaymentCard, HideStyle::Pixelate);
    let mut text = TextRenderer::new(&b.gpu);
    for (page, scheme, name) in [
        (&LIGHT_PAGE, ColorScheme::Light, "styles-light.bmp"),
        (&DARK_PAGE, ColorScheme::Dark, "styles-dark.bmp"),
    ] {
        let boxes = draw_page(&b.gpu, &b.src, page, &lines);
        // Labels need room: covers a little taller than the lines.
        let covers: Vec<Cover> = boxes
            .iter()
            .zip(cats)
            .map(|(r, category)| Cover {
                rect: Rect::new(r.x, r.y - 6, r.w + 40, r.h + 12),
                category,
            })
            .collect();
        let styles = CoverStyles::new(&style, scheme);
        b.cover(&covers, &styles);
        let before_labels = read(&b.gpu, &b.comp);
        text.draw_labels(
            &b.gpu,
            b.comp.bitmap.as_ref().expect("bitmap"),
            &covers,
            true,
            label_font_px(1080),
            &styles.palette,
        )
        .expect("labels");
        unsafe { b.gpu.context.ClearState() };
        let out = read(&b.gpu, &b.comp);
        write_bmp(name, &out);
        let luma = |p: [u8; 4]| (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) / 3;
        // Password: a solid block in the theme's colour (corner, clear of
        // the label).
        let pw = covers[1].rect;
        let block = compose::palette(&style, scheme).block;
        let corner = before_labels.pixel(pw.x as u32 + 1, pw.y as u32 + 1);
        assert!(
            (0..3).all(|k| (i32::from(corner[k]) - i32::from(block[k])).abs() <= 1),
            "{name}: block {corner:?} vs {block:?}"
        );
        // Labels: the pill's middle row has the theme's pill and text.
        let email = covers[0].rect;
        let cy = (email.y + email.h / 2) as u32;
        let row: Vec<u32> = (email.x..email.right())
            .map(|x| luma(out.pixel(x as u32, cy)))
            .collect();
        let (bright, dark) = (
            row.iter().filter(|&&l| l > 200).count(),
            row.iter().filter(|&&l| l < 70).count(),
        );
        match scheme {
            ColorScheme::Light => assert!(bright > row.len() / 3, "{name}: light pill"),
            ColorScheme::Dark => assert!(dark > row.len() / 3, "{name}: dark pill"),
        }
        assert!(bright > 5 && dark > 5, "{name}: text on the pill");
    }
}

#[test]
#[ignore = "manual Windows integration test (needs a GPU or WARP)"]
fn gpu_overlapping_covers_show_the_strongest_style() {
    let mut b = Bench::new();
    let lines = [
        ("hunter2-correct-horse-battery", 120.0, 100.0),
        ("4242 4242 4242 4242", 260.0, 150.0),
    ];
    let boxes = draw_page(&b.gpu, &b.src, &LIGHT_PAGE, &lines);
    let page = read(&b.gpu, &b.src);
    let mut style = StyleConfig {
        kind: HideStyle::Blur,
        color: "#102030".into(),
        label: false,
        ..StyleConfig::default()
    };
    style.by_type.insert(Category::Password, HideStyle::Solid);
    style
        .by_type
        .insert(Category::PaymentCard, HideStyle::Pixelate);
    // A password field shown solid, an unverified 64 px tile (blur) over its
    // lower half, and a card number (pixelate) over both, sorted by position
    // as the temporal model hands them over: the tile comes after the field.
    let f = boxes[0];
    let field = Rect::new(f.x - 6, f.y - 6, f.w + 12, f.h + 12);
    let tile = Rect::new(field.x + 30, field.y + field.h / 2, 64, 64);
    let card = Rect::new(field.x + 70, field.y - 12, 240, 100);
    let covers = vec![
        Cover {
            rect: card,
            category: Category::PaymentCard,
        },
        Cover {
            rect: field,
            category: Category::Password,
        },
        Cover {
            rect: tile,
            category: Category::Unverified,
        },
    ];
    assert!(card.intersects(&field) && card.intersects(&tile) && tile.intersects(&field));
    let styles = CoverStyles::new(&style, ColorScheme::Dark);

    // Drawn in the order they come, the tile would blur the field's text.
    b.cover(&[], &styles);
    for c in &covers {
        b.painter
            .draw(
                &b.gpu,
                &b.gfx,
                &b.src.srv,
                &b.comp,
                (W, H),
                c.rect,
                styles.get(c.category),
                KEY,
            )
            .expect("cover");
    }
    b.gfx.unbind(&b.gpu);
    let naive = read(&b.gpu, &b.comp);
    let block = compose::parse_color("#102030").expect("colour");
    let leaked = (tile.y..tile.bottom().min(field.bottom()))
        .flat_map(|y| (tile.x..tile.right()).map(move |x| (x, y)))
        .filter(|&(x, y)| !card.contains_point(x, y))
        .filter(|&(x, y)| naive.pixel(x as u32, y as u32) != block)
        .count();
    assert!(
        leaked > 0,
        "the scenario needs the tile drawn over the field"
    );

    let alone = |b: &mut Bench, c: &Cover| {
        b.cover(std::slice::from_ref(c), &styles);
        read(&b.gpu, &b.comp)
    };
    let (card_alone, tile_alone) = (alone(&mut b, &covers[0]), alone(&mut b, &covers[2]));
    b.cover(&covers, &styles);
    let gpu_out = read(&b.gpu, &b.comp);
    write_bmp("overlap-gpu.bmp", &gpu_out);
    let mut cpu_out = page.clone();
    let ops: Vec<CoverOp> = covers
        .iter()
        .map(|c| CoverOp {
            rect: c.rect,
            category: c.category,
        })
        .collect();
    compose::apply_with(
        &mut cpu_out,
        &ops,
        &style,
        &Context {
            scheme: ColorScheme::Dark,
            key: KEY,
        },
    );
    write_bmp("overlap-cpu.bmp", &cpu_out);
    for y in 0..H {
        for x in 0..W {
            let (xi, yi) = (x as i32, y as i32);
            let (g, c) = (gpu_out.pixel(x, y), cpu_out.pixel(x, y));
            if field.contains_point(xi, yi) {
                // Solid wins over both: exactly the block, on GPU and CPU.
                assert_eq!(g, block, "field ({x},{y})");
                assert_eq!(c, block, "cpu field ({x},{y})");
            } else if card.contains_point(xi, yi) {
                // Pixelate wins over blur, from the captured frame: the
                // same pixels as the card alone, and as the CPU reference.
                assert_eq!(g, card_alone.pixel(x, y), "card ({x},{y})");
                assert_eq!(g, c, "card vs cpu ({x},{y})");
            } else if tile.contains_point(xi, yi) {
                // Blur (GPU and CPU blur differ by design): as the tile alone.
                assert_eq!(g, tile_alone.pixel(x, y), "tile ({x},{y})");
            } else {
                assert_eq!(g, page.pixel(x, y), "outside ({x},{y})");
                assert_eq!(c, page.pixel(x, y), "cpu outside ({x},{y})");
            }
        }
    }
}
