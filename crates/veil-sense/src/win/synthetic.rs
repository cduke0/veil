//! Synthetic screen images rendered with GDI, for demos and tests. All text
//! here is fake and obviously so.

use veil_core::detect::TextLayout;
use veil_core::frame::CpuImage;
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
    DEFAULT_PITCH, DIB_RGB_COLORS, DeleteDC, DeleteObject, FF_DONTCARE, FW_NORMAL, FillRect,
    GdiFlush, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
};
use windows::core::HSTRING;

use crate::SenseError;

/// One run of text to draw.
#[derive(Debug, Clone)]
pub struct TextSpec {
    pub text: String,
    pub x: i32,
    pub y: i32,
    /// Font height in pixels (character cell).
    pub px: i32,
    pub font: &'static str,
}

impl TextSpec {
    pub fn new(text: &str, x: i32, y: i32, px: i32) -> Self {
        Self {
            text: text.into(),
            x,
            y,
            px,
            font: "Segoe UI",
        }
    }

    pub fn mono(mut self) -> Self {
        self.font = "Consolas";
        self
    }
}

/// Fake private data used by the demo and tests.
pub const FAKE_EMAIL: &str = "test.user@example.com";
/// A Luhn-valid Visa test number.
pub const FAKE_CARD: &str = "4012 8888 8888 1881";
/// The classic test card. Windows OCR drops any line containing runs like
/// "1111" (whole line, every scale and font), so this one is NOT readable;
/// the demo shows it as a known engine gap.
pub const FAKE_CARD_ONES: &str = "4111 1111 1111 1111";
/// An Australian number reserved for fiction (0491 570 156).
pub const FAKE_PHONE: &str = "+61 491 570 156";
/// Documentation address range (RFC 5737).
pub const FAKE_IP: &str = "192.0.2.44";

/// Render text runs onto a `width` x `height` BGRA image. `dark` draws light
/// text on a dark background (dark mode).
pub fn render_text(width: u32, height: u32, runs: &[TextSpec], dark: bool) -> CpuImage {
    let (bg, fg) = if dark {
        (COLORREF(0x0022_1F1E), COLORREF(0x00F2_F3F5))
    } else {
        (COLORREF(0x00FF_FFFF), COLORREF(0x0020_2020))
    };
    let mut out = CpuImage::new(width, height);
    if width == 0 || height == 0 {
        return out;
    }
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.0.is_null() {
            return out;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(dc);
            return out;
        };
        let old_bitmap = SelectObject(dc, bitmap.into());
        let brush = CreateSolidBrush(bg);
        FillRect(
            dc,
            &RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            },
            brush,
        );
        let _ = DeleteObject(brush.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, fg);
        for run in runs {
            let face = HSTRING::from(run.font);
            let font = CreateFontW(
                -run.px,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                &face,
            );
            let old_font = SelectObject(dc, font.into());
            let wide: Vec<u16> = run.text.encode_utf16().collect();
            let _ = TextOutW(dc, run.x, run.y, &wide);
            SelectObject(dc, old_font);
            let _ = DeleteObject(font.into());
        }
        let _ = GdiFlush();
        if !bits.is_null() {
            let src = std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize);
            out.data.copy_from_slice(src);
            for px in out.data.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
        SelectObject(dc, old_bitmap);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
    }
    out
}

/// A screen-like image with fake private data at `px` pixels, one item per
/// line. Returns the image and the strings drawn.
pub fn fake_data_image(px: i32, dark: bool) -> (CpuImage, Vec<&'static str>) {
    let items = vec![
        "Contact",
        FAKE_EMAIL,
        "Card number",
        FAKE_CARD,
        "Phone",
        FAKE_PHONE,
        "Server",
        FAKE_IP,
    ];
    let line = (px as f32 * 1.8).ceil() as i32;
    let runs: Vec<TextSpec> = items
        .iter()
        .enumerate()
        .map(|(i, t)| TextSpec::new(t, 24, 16 + i as i32 * line, px))
        .collect();
    let height = (32 + items.len() as i32 * line) as u32;
    let width = (px as u32 * 22).max(360);
    (render_text(width, height, &runs, dark), items)
}

pub use super::ocr::{OneShot, OneShotStats};

/// OCR an image at a fixed upscale factor (`None`: automatic), for
/// comparing settings in the demo.
pub fn ocr_image_at_scale(
    image: &CpuImage,
    origin: (i32, i32),
    scale: Option<f32>,
) -> Result<TextLayout, SenseError> {
    let opts = OneShot {
        scale,
        ..OneShot::default()
    };
    super::ocr::recognize_image_with(image, origin, opts).map(|(layout, _)| layout)
}

/// OCR an image with explicit settings (first-pass scale, refinement on or
/// off), returning counts and timings too. For tuning on fake images.
pub fn ocr_image_with(
    image: &CpuImage,
    origin: (i32, i32),
    opts: OneShot,
) -> Result<(TextLayout, OneShotStats), SenseError> {
    super::ocr::recognize_image_with(image, origin, opts)
}

/// Words of a layout joined per line (test helper; fake data only).
pub fn layout_lines(layout: &TextLayout) -> Vec<String> {
    layout
        .lines
        .iter()
        .map(|l| {
            l.words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

/// Does `layout` contain `needle`, ignoring spaces and case?
pub fn layout_contains(layout: &TextLayout, needle: &str) -> bool {
    let squash = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let needle = squash(needle);
    layout_lines(layout)
        .iter()
        .any(|l| squash(l).contains(&needle))
}
