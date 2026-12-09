//! Direct2D/DirectWrite drawing: "Hidden by Veil" pills and the standby /
//! pause cards. Draws straight onto DXGI surfaces of our own textures.

use std::collections::HashMap;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1Bitmap1, ID2D1Image, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_METRICS,
    DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteFontCollection, IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::{BOOL, HSTRING, w};

use veil_core::compose::{Palette, label_text};

use super::device::{Gpu, dev_err};
use crate::CaptureError;
use crate::pause_image::{PauseImage, card_layout};
use crate::style::{fit_pill, label_padding, pills_overlap};
use crate::temporal::Cover;

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

/// Text plus its measured size.
struct Measured {
    layout: IDWriteTextLayout,
    w: f32,
    h: f32,
}

pub struct TextRenderer {
    family: HSTRING,
    formats: HashMap<(u32, i32), IDWriteTextFormat>,
    layouts: HashMap<(String, u32, i32), Measured>,
    ink: Option<ID2D1SolidColorBrush>,
    dim: Option<ID2D1SolidColorBrush>,
    /// Label pill and text, recoloured from the palette on every draw.
    label_pill: Option<ID2D1SolidColorBrush>,
    label_ink: Option<ID2D1SolidColorBrush>,
    band: Option<ID2D1SolidColorBrush>,
    /// The pause picture on the GPU, by picture id.
    picture: Option<(u64, ID2D1Bitmap1)>,
}

fn rgb_of(bgr: [u8; 3], a: f32) -> D2D1_COLOR_F {
    color(
        f32::from(bgr[2]) / 255.0,
        f32::from(bgr[1]) / 255.0,
        f32::from(bgr[0]) / 255.0,
        a,
    )
}

fn rect(r: [f32; 4]) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r[0],
        top: r[1],
        right: r[2],
        bottom: r[3],
    }
}

/// Segoe UI Variable on Windows 11, Segoe UI elsewhere.
fn pick_family(gpu: &Gpu) -> HSTRING {
    let mut coll: Option<IDWriteFontCollection> = None;
    if unsafe { gpu.dwrite.GetSystemFontCollection(&mut coll, false) }.is_ok()
        && let Some(coll) = coll
    {
        for name in [w!("Segoe UI Variable Text"), w!("Segoe UI Variable")] {
            let mut idx = 0u32;
            let mut exists = BOOL::from(false);
            if unsafe { coll.FindFamilyName(name, &mut idx, &mut exists) }.is_ok()
                && exists.as_bool()
            {
                return HSTRING::from_wide(unsafe { name.as_wide() });
            }
        }
    }
    HSTRING::from("Segoe UI")
}

impl TextRenderer {
    pub fn new(gpu: &Gpu) -> Self {
        Self {
            family: pick_family(gpu),
            formats: HashMap::new(),
            layouts: HashMap::new(),
            ink: None,
            dim: None,
            label_pill: None,
            label_ink: None,
            band: None,
            picture: None,
        }
    }

    /// The pause picture as a Direct2D bitmap (made once per picture).
    fn picture(&mut self, gpu: &Gpu, image: &PauseImage) -> Result<ID2D1Bitmap1, CaptureError> {
        if let Some((id, bitmap)) = &self.picture
            && *id == image.id()
        {
            return Ok(bitmap.clone());
        }
        self.picture = None;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            ..Default::default()
        };
        let size = D2D_SIZE_U {
            width: image.width(),
            height: image.height(),
        };
        // SAFETY: `pixels` holds `height` rows of `width * 4` bytes and
        // outlives the call (Direct2D copies them).
        let bitmap = unsafe {
            gpu.d2d.CreateBitmap(
                size,
                Some(image.pixels().as_ptr().cast()),
                image.width() * 4,
                &props,
            )
        }
        .map_err(|e| dev_err("CreateBitmap (pause picture)", e))?;
        self.picture = Some((image.id(), bitmap.clone()));
        Ok(bitmap)
    }

    fn band_brush(&mut self, gpu: &Gpu) -> Result<ID2D1SolidColorBrush, CaptureError> {
        if let Some(b) = &self.band {
            return Ok(b.clone());
        }
        let b = unsafe {
            gpu.d2d
                .CreateSolidColorBrush(&color(0.0, 0.0, 0.0, 0.62), None)
        }
        .map_err(|e| dev_err("brush", e))?;
        self.band = Some(b.clone());
        Ok(b)
    }

    fn format(
        &mut self,
        gpu: &Gpu,
        px: f32,
        weight: DWRITE_FONT_WEIGHT,
    ) -> Result<IDWriteTextFormat, CaptureError> {
        let key = ((px * 4.0).round() as u32, weight.0);
        if let Some(f) = self.formats.get(&key) {
            return Ok(f.clone());
        }
        let f = unsafe {
            gpu.dwrite.CreateTextFormat(
                &self.family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                px,
                w!("en-us"),
            )
        }
        .map_err(|e| dev_err("CreateTextFormat", e))?;
        unsafe {
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        if self.formats.len() > 32 {
            self.formats.clear();
        }
        self.formats.insert(key, f.clone());
        Ok(f)
    }

    fn measure(
        &mut self,
        gpu: &Gpu,
        text: &str,
        px: f32,
        weight: DWRITE_FONT_WEIGHT,
    ) -> Result<(IDWriteTextLayout, f32, f32), CaptureError> {
        let key = (text.to_string(), (px * 4.0).round() as u32, weight.0);
        if let Some(m) = self.layouts.get(&key) {
            return Ok((m.layout.clone(), m.w, m.h));
        }
        let format = self.format(gpu, px, weight)?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        let layout = unsafe {
            gpu.dwrite
                .CreateTextLayout(&wide, &format, 100_000.0, 10_000.0)
        }
        .map_err(|e| dev_err("CreateTextLayout", e))?;
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut m) }.map_err(|e| dev_err("GetMetrics", e))?;
        if self.layouts.len() > 256 {
            self.layouts.clear();
        }
        self.layouts.insert(
            key,
            Measured {
                layout: layout.clone(),
                w: m.width,
                h: m.height,
            },
        );
        Ok((layout, m.width, m.height))
    }

    /// The cards' text brushes.
    fn brushes(
        &mut self,
        gpu: &Gpu,
    ) -> Result<(ID2D1SolidColorBrush, ID2D1SolidColorBrush), CaptureError> {
        let mk = |c: D2D1_COLOR_F| {
            unsafe { gpu.d2d.CreateSolidColorBrush(&c, None) }.map_err(|e| dev_err("brush", e))
        };
        if self.ink.is_none() || self.dim.is_none() {
            self.ink = Some(mk(color(1.0, 1.0, 1.0, 0.94))?);
            self.dim = Some(mk(color(1.0, 1.0, 1.0, 0.55))?);
        }
        match (&self.ink, &self.dim) {
            (Some(i), Some(d)) => Ok((i.clone(), d.clone())),
            _ => Err(CaptureError::Device("brushes".into())),
        }
    }

    /// The label brushes in `palette`'s colours.
    fn label_brushes(
        &mut self,
        gpu: &Gpu,
        palette: &Palette,
    ) -> Result<(ID2D1SolidColorBrush, ID2D1SolidColorBrush), CaptureError> {
        let pill_c = rgb_of(palette.pill, palette.pill_alpha);
        let ink_c = rgb_of(palette.ink, palette.ink_alpha);
        if self.label_pill.is_none() || self.label_ink.is_none() {
            let mk = |c: D2D1_COLOR_F| {
                unsafe { gpu.d2d.CreateSolidColorBrush(&c, None) }.map_err(|e| dev_err("brush", e))
            };
            self.label_pill = Some(mk(pill_c)?);
            self.label_ink = Some(mk(ink_c)?);
        }
        match (&self.label_pill, &self.label_ink) {
            (Some(p), Some(i)) => {
                unsafe {
                    p.SetColor(&pill_c);
                    i.SetColor(&ink_c);
                }
                Ok((p.clone(), i.clone()))
            }
            _ => Err(CaptureError::Device("brushes".into())),
        }
    }

    /// Draw a pill label centered in each cover that is big enough, in
    /// `palette`'s colours. Bigger covers get labels first; overlapping
    /// pills are skipped. Returns the pills drawn (left, top, right, bottom).
    pub fn draw_labels(
        &mut self,
        gpu: &Gpu,
        target: &ID2D1Bitmap1,
        covers: &[Cover],
        shows_type: bool,
        font_px: f32,
        palette: &Palette,
    ) -> Result<Vec<[f32; 4]>, CaptureError> {
        if covers.is_empty() {
            return Ok(Vec::new());
        }
        let (pill, ink) = self.label_brushes(gpu, palette)?;
        let mut order: Vec<&Cover> = covers.iter().collect();
        order.sort_by_key(|c| std::cmp::Reverse(c.rect.area()));
        let mut placed: Vec<[f32; 4]> = Vec::new();
        let (padx, pady) = label_padding(font_px);
        let ctx = &gpu.d2d;
        unsafe {
            ctx.SetTarget(target);
            ctx.BeginDraw();
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        let mut result = Ok(());
        for c in order {
            if placed.len() >= 64 {
                break;
            }
            let mut choice = None;
            for typed in [shows_type, false] {
                let text = label_text(c.category, typed);
                match self.measure(gpu, &text, font_px, DWRITE_FONT_WEIGHT_SEMI_BOLD) {
                    Ok((layout, w, h)) => {
                        if let Some(p) = fit_pill(&c.rect, w, h, font_px) {
                            choice = Some((layout, p));
                            break;
                        }
                    }
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
                if !shows_type {
                    break;
                }
            }
            let Some((layout, p)) = choice else { continue };
            if placed.iter().any(|q| pills_overlap(q, &p)) {
                continue;
            }
            placed.push(p);
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: p[0],
                    top: p[1],
                    right: p[2],
                    bottom: p[3],
                },
                radiusX: (p[3] - p[1]) / 2.0,
                radiusY: (p[3] - p[1]) / 2.0,
            };
            unsafe {
                ctx.FillRoundedRectangle(&rr, &pill);
                ctx.DrawTextLayout(
                    Vector2 {
                        x: p[0] + padx,
                        y: p[1] + pady,
                    },
                    &layout,
                    &ink,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
        }
        let end = unsafe { ctx.EndDraw(None, None) };
        unsafe { ctx.SetTarget(None::<&ID2D1Image>) };
        result?;
        end.map_err(|e| dev_err("EndDraw (labels)", e))?;
        Ok(placed)
    }

    /// Black card with a centered title and an optional smaller line below.
    /// With a picture: the picture as large as fits, and any text on a dark
    /// band along the bottom.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_card(
        &mut self,
        gpu: &Gpu,
        target: &ID2D1Bitmap1,
        w: u32,
        h: u32,
        title: &str,
        subtitle: &str,
        image: Option<&PauseImage>,
    ) -> Result<(), CaptureError> {
        let (ink, dim) = self.brushes(gpu)?;
        let picture = match image {
            Some(img) => Some(self.picture(gpu, img)?),
            None => None,
        };
        let band = if picture.is_some() {
            Some(self.band_brush(gpu)?)
        } else {
            None
        };
        let title_px = (h as f32 / 16.0).clamp(18.0, 96.0);
        let sub_px = (title_px * 0.42).clamp(12.0, 40.0);
        let t = if title.is_empty() {
            None
        } else {
            Some(self.measure(gpu, title, title_px, DWRITE_FONT_WEIGHT_SEMI_BOLD)?)
        };
        let s = if subtitle.is_empty() {
            None
        } else {
            Some(self.measure(gpu, subtitle, sub_px, DWRITE_FONT_WEIGHT_NORMAL)?)
        };
        let gap = if t.is_some() && s.is_some() {
            sub_px * 0.9
        } else {
            0.0
        };
        let total = t.as_ref().map_or(0.0, |x| x.2) + gap + s.as_ref().map_or(0.0, |x| x.2);
        let layout = card_layout(
            w,
            h,
            image.map(|i| (i.width(), i.height())),
            total,
            title_px * 0.6,
        );
        let mut y = layout.text_top;
        let ctx = &gpu.d2d;
        unsafe {
            ctx.SetTarget(target);
            ctx.BeginDraw();
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            ctx.Clear(Some(&color(0.0, 0.0, 0.0, 1.0)));
            if let (Some(bitmap), Some(r)) = (&picture, layout.image) {
                ctx.DrawBitmap(
                    bitmap,
                    Some(&rect(r)),
                    1.0,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            }
            if let (Some(brush), Some(r)) = (&band, layout.band) {
                ctx.FillRectangle(&rect(r), brush);
            }
            if let Some((layout, tw, th)) = &t {
                ctx.DrawTextLayout(
                    Vector2 {
                        x: (w as f32 - tw) / 2.0,
                        y,
                    },
                    layout,
                    &ink,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                y += th + gap;
            }
            if let Some((layout, sw, _)) = &s {
                ctx.DrawTextLayout(
                    Vector2 {
                        x: (w as f32 - sw) / 2.0,
                        y,
                    },
                    layout,
                    &dim,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
        }
        let end = unsafe { ctx.EndDraw(None, None) };
        unsafe { ctx.SetTarget(None::<&ID2D1Image>) };
        end.map_err(|e| dev_err("EndDraw (card)", e))
    }
}
