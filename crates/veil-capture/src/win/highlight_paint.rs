//! Draws the private highlight overlay with Direct2D.
//!
//! All the looks live in [`crate::highlight_style`]: this file only executes
//! its [`PaintOp`]s. It works on any `ID2D1RenderTarget` (the overlay's DC
//! render target today; an `ID2D1DeviceContext` derefs to one too). The
//! caller owns `BeginDraw`/`EndDraw` and anything else it draws (pick mode).
//!
//! Resources are cached: one solid brush per render target (recoloured per
//! op), stroke styles per factory, text formats and layouts per size. A
//! normal frame creates no Direct2D or DirectWrite objects.

use std::collections::HashMap;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_CAP_STYLE_FLAT,
    D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM, D2D1_DASH_STYLE_SOLID,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_LINE_JOIN_MITER, D2D1_LINE_JOIN_ROUND,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat,
    IDWriteTextLayout,
};
use windows::core::{BOOL, HSTRING, PCWSTR, w};

use veil_core::{Category, Rect};

use super::shared::Highlight;
use crate::highlight_style::{
    AppearTracker, DASHES, OverlayLook, PaintItem, PaintOp, RectF, TagAlign, build_ops,
};
use crate::style::Rgba;

/// Render targets we keep a brush for (one per monitor overlay is typical).
const MAX_BRUSHES: usize = 8;
const MAX_LAYOUTS: usize = 128;

fn color(c: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c[0],
        g: c[1],
        b: c[2],
        a: c[3],
    }
}

fn d2d_rect(r: &RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

struct Strokes {
    factory: ID2D1Factory,
    /// Round caps for lines.
    round: ID2D1StrokeStyle,
    /// Dashes with round caps.
    dashed: ID2D1StrokeStyle,
    /// Sharp corners for square rectangles.
    miter: ID2D1StrokeStyle,
}

impl Strokes {
    fn new(factory: ID2D1Factory) -> Option<Self> {
        let props = |cap, dash_cap, join, dash| D2D1_STROKE_STYLE_PROPERTIES {
            startCap: cap,
            endCap: cap,
            dashCap: dash_cap,
            lineJoin: join,
            miterLimit: 10.0,
            dashStyle: dash,
            dashOffset: 0.0,
        };
        unsafe {
            let round = factory
                .CreateStrokeStyle(
                    &props(
                        D2D1_CAP_STYLE_ROUND,
                        D2D1_CAP_STYLE_ROUND,
                        D2D1_LINE_JOIN_ROUND,
                        D2D1_DASH_STYLE_SOLID,
                    ),
                    None,
                )
                .ok()?;
            let dashed = factory
                .CreateStrokeStyle(
                    &props(
                        D2D1_CAP_STYLE_ROUND,
                        D2D1_CAP_STYLE_ROUND,
                        D2D1_LINE_JOIN_ROUND,
                        D2D1_DASH_STYLE_CUSTOM,
                    ),
                    Some(&DASHES),
                )
                .ok()?;
            let miter = factory
                .CreateStrokeStyle(
                    &props(
                        D2D1_CAP_STYLE_FLAT,
                        D2D1_CAP_STYLE_FLAT,
                        D2D1_LINE_JOIN_MITER,
                        D2D1_DASH_STYLE_SOLID,
                    ),
                    None,
                )
                .ok()?;
            Some(Self {
                factory,
                round,
                dashed,
                miter,
            })
        }
    }
}

/// Make `areas` (target pixels) transparent again, inside `within`. Call
/// after painting, between `BeginDraw` and `EndDraw`: where one of Veil's
/// own windows is what the user sees, the overlay leaves nothing (see
/// `overlay_clip`). Edges are whole pixels (aliased clip).
pub fn clear_areas(rt: &ID2D1RenderTarget, areas: &[Rect], within: &Rect) {
    for a in areas {
        let c = a.intersect(within);
        if c.is_empty() {
            continue;
        }
        let r = D2D_RECT_F {
            left: c.x as f32,
            top: c.y as f32,
            right: c.right() as f32,
            bottom: c.bottom() as f32,
        };
        unsafe {
            rt.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED);
            rt.Clear(Some(&D2D1_COLOR_F::default()));
            rt.PopAxisAlignedClip();
        }
    }
}

/// The first of `names` the system has, if any.
pub(super) fn find_family(dwrite: &IDWriteFactory, names: &[PCWSTR]) -> Option<HSTRING> {
    let mut coll: Option<IDWriteFontCollection> = None;
    unsafe { dwrite.GetSystemFontCollection(&mut coll, false) }.ok()?;
    let coll = coll?;
    names.iter().find_map(|name| {
        let mut idx = 0u32;
        let mut exists = BOOL::from(false);
        let found = unsafe { coll.FindFamilyName(*name, &mut idx, &mut exists) }.is_ok()
            && exists.as_bool();
        found.then(|| HSTRING::from_wide(unsafe { name.as_wide() }))
    })
}

struct Measured {
    layout: IDWriteTextLayout,
    w: f32,
    h: f32,
}

/// DirectWrite formats and layouts for tags and icon badges.
struct Text {
    dwrite: IDWriteFactory,
    family: HSTRING,
    /// `None` when neither icon font is installed: badges go without a glyph.
    icons: Option<HSTRING>,
    formats: HashMap<(u32, bool), IDWriteTextFormat>,
    tags: HashMap<(&'static str, u32), Measured>,
    glyphs: HashMap<(char, u32), Measured>,
}

impl Text {
    fn new() -> Option<Self> {
        let dwrite: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.ok()?;
        let family = find_family(
            &dwrite,
            &[w!("Segoe UI Variable Text"), w!("Segoe UI Variable")],
        )
        .unwrap_or_else(|| HSTRING::from("Segoe UI"));
        let icons = find_family(
            &dwrite,
            &[w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")],
        );
        Some(Self {
            dwrite,
            family,
            icons,
            formats: HashMap::new(),
            tags: HashMap::new(),
            glyphs: HashMap::new(),
        })
    }

    fn format(&mut self, px: f32, icon: bool) -> Option<IDWriteTextFormat> {
        let key = ((px * 4.0).round() as u32, icon);
        if let Some(f) = self.formats.get(&key) {
            return Some(f.clone());
        }
        let family = if icon {
            self.icons.clone()?
        } else {
            self.family.clone()
        };
        let weight = if icon {
            DWRITE_FONT_WEIGHT_NORMAL
        } else {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        };
        let f = unsafe {
            self.dwrite.CreateTextFormat(
                &family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                px,
                w!("en-us"),
            )
        }
        .ok()?;
        unsafe {
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if icon {
                let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            }
        }
        if self.formats.len() > 16 {
            self.formats.clear();
        }
        self.formats.insert(key, f.clone());
        Some(f)
    }

    fn layout(&mut self, text: &str, px: f32, icon: bool, box_px: f32) -> Option<Measured> {
        let format = self.format(px, icon)?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        let (mw, mh) = if icon {
            (box_px, box_px)
        } else {
            (100_000.0, 10_000.0)
        };
        let layout = unsafe { self.dwrite.CreateTextLayout(&wide, &format, mw, mh) }.ok()?;
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut m) }.ok()?;
        Some(Measured {
            layout,
            w: m.width,
            h: m.height,
        })
    }

    fn tag(&mut self, text: &'static str, px: f32) -> Option<(IDWriteTextLayout, f32, f32)> {
        let key = (text, (px * 4.0).round() as u32);
        if !self.tags.contains_key(&key) {
            let m = self.layout(text, px, false, 0.0)?;
            if self.tags.len() >= MAX_LAYOUTS {
                self.tags.clear();
            }
            self.tags.insert(key, m);
        }
        self.tags.get(&key).map(|m| (m.layout.clone(), m.w, m.h))
    }

    /// A glyph laid out centred in a `box_px` square.
    fn glyph(&mut self, glyph: char, px: f32, box_px: f32) -> Option<IDWriteTextLayout> {
        let key = (
            glyph,
            ((px * 4.0).round() as u32) << 12 | (box_px.round() as u32 & 0xFFF),
        );
        if !self.glyphs.contains_key(&key) {
            let m = self.layout(glyph.encode_utf8(&mut [0; 4]), px, true, box_px)?;
            if self.glyphs.len() >= MAX_LAYOUTS {
                self.glyphs.clear();
            }
            self.glyphs.insert(key, m);
        }
        self.glyphs.get(&key).map(|m| m.layout.clone())
    }
}

/// Paints highlights in the user's chosen look. Keep one for the overlay's
/// lifetime: it remembers when each highlight appeared (for the entrance
/// animation) and caches its Direct2D resources.
pub struct HighlightPainter {
    look: OverlayLook,
    tracker: AppearTracker,
    pairs: Vec<(Rect, Category)>,
    items: Vec<PaintItem>,
    ops: Vec<PaintOp>,
    placed: Vec<RectF>,
    brushes: Vec<(ID2D1RenderTarget, ID2D1SolidColorBrush)>,
    strokes: Option<Strokes>,
    text: Option<Text>,
    text_failed: bool,
}

impl Default for HighlightPainter {
    fn default() -> Self {
        Self::new(OverlayLook::default())
    }
}

impl HighlightPainter {
    pub fn new(look: OverlayLook) -> Self {
        Self {
            look,
            tracker: AppearTracker::default(),
            pairs: Vec::new(),
            items: Vec::new(),
            ops: Vec::new(),
            placed: Vec::new(),
            brushes: Vec::new(),
            strokes: None,
            text: None,
            text_failed: false,
        }
    }

    /// Switch looks. Returns whether anything changed (then redraw).
    pub fn set_look(&mut self, look: OverlayLook) -> bool {
        if look == self.look {
            return false;
        }
        self.look = look;
        true
    }

    /// How far (px at 100% scale) a highlight's drawing reaches outside it.
    pub fn reach_px(&self) -> f32 {
        self.look.reach_px()
    }

    /// The overlay was hidden: whatever shows next is new.
    pub fn reset_animations(&mut self) {
        self.tracker.reset();
    }

    /// Draw `highlights` (desktop pixels) onto `rt`, whose top-left is the
    /// desktop point `origin` and whose units are physical pixels (96 dpi).
    /// `scale` is the monitor's DPI scale (1.0 at 96 dpi). Call between
    /// `BeginDraw` and `EndDraw`; pass every highlight, not just this
    /// surface's, so entrance animations are tracked once.
    ///
    /// Returns the engine-clock time until which an entrance animation is
    /// still running: keep redrawing until then.
    #[cfg_attr(not(test), allow(dead_code))] // the overlay uses the sized form
    pub fn draw_highlights(
        &mut self,
        rt: &ID2D1RenderTarget,
        highlights: &[Highlight],
        origin: (i32, i32),
        scale: f32,
        now_ms: u64,
    ) -> Option<u64> {
        let size = unsafe { rt.GetSize() };
        self.draw_highlights_sized(
            rt,
            highlights,
            origin,
            (size.width, size.height),
            scale,
            now_ms,
        )
    }

    /// [`Self::draw_highlights`] for a target whose drawable surface isn't
    /// the whole render target (a DirectComposition surface update, drawn
    /// through a transform): `size` is the surface's size in pixels.
    pub fn draw_highlights_sized(
        &mut self,
        rt: &ID2D1RenderTarget,
        highlights: &[Highlight],
        origin: (i32, i32),
        size: (f32, f32),
        scale: f32,
        now_ms: u64,
    ) -> Option<u64> {
        let size = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
            width: size.0,
            height: size.1,
        };
        self.pairs.clear();
        self.pairs
            .extend(highlights.iter().map(|h| (h.rect, h.category)));
        let known = self.tracker.update(&self.pairs, now_ms);
        let surface = Rect::new(
            origin.0,
            origin.1,
            size.width.ceil() as i32,
            size.height.ceil() as i32,
        );
        let margin = (64.0 * scale.max(0.5)) as i32;
        let near = surface.inflate(margin);
        self.items.clear();
        self.items
            .extend(known.iter().filter(|(r, _, _)| r.intersects(&near)).map(
                |&(r, category, born_ms)| PaintItem {
                    rect: r.offset(-origin.0, -origin.1),
                    category,
                    born_ms,
                },
            ));
        if self.items.is_empty() {
            return None;
        }
        let bounds = RectF::new(0.0, 0.0, size.width, size.height);
        let until = build_ops(
            &self.look,
            &mut self.items,
            bounds,
            scale,
            now_ms,
            &mut self.ops,
        );
        self.execute(rt, bounds);
        until
    }

    fn brush(&mut self, rt: &ID2D1RenderTarget) -> Option<ID2D1SolidColorBrush> {
        if let Some((_, b)) = self.brushes.iter().find(|(r, _)| r == rt) {
            return Some(b.clone());
        }
        let b = unsafe { rt.CreateSolidColorBrush(&color([1.0; 4]), None) }.ok()?;
        if self.brushes.len() >= MAX_BRUSHES {
            self.brushes.remove(0);
        }
        self.brushes.push((rt.clone(), b.clone()));
        Some(b)
    }

    fn strokes(&mut self, rt: &ID2D1RenderTarget) -> Option<&Strokes> {
        let factory = unsafe { rt.GetFactory() }.ok()?;
        if self.strokes.as_ref().is_none_or(|s| s.factory != factory) {
            self.strokes = Strokes::new(factory);
        }
        self.strokes.as_ref()
    }

    fn text(&mut self) -> Option<&mut Text> {
        if self.text.is_none() && !self.text_failed {
            self.text = Text::new();
            if self.text.is_none() {
                self.text_failed = true;
                tracing::warn!("DirectWrite unavailable; overlay labels are off");
            }
        }
        self.text.as_mut()
    }

    /// Draw `self.ops`. Mirrors `drawOps` in the app's `overlayStyle.ts`.
    fn execute(&mut self, rt: &ID2D1RenderTarget, bounds: RectF) {
        let Some(brush) = self.brush(rt) else { return };
        let Some((round, dashed, miter)) = self
            .strokes(rt)
            .map(|s| (s.round.clone(), s.dashed.clone(), s.miter.clone()))
        else {
            return;
        };
        unsafe { rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE) };
        self.placed.clear();
        let ops = std::mem::take(&mut self.ops);
        let mut clips = 0usize;
        for op in &ops {
            unsafe {
                match *op {
                    PaintOp::Fill {
                        rect,
                        radius,
                        color: c,
                    } => {
                        brush.SetColor(&color(c));
                        if radius > 0.0 {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: d2d_rect(&rect),
                                    radiusX: radius,
                                    radiusY: radius,
                                },
                                &brush,
                            );
                        } else {
                            rt.FillRectangle(&d2d_rect(&rect), &brush);
                        }
                    }
                    PaintOp::Stroke {
                        rect,
                        radius,
                        width,
                        color: c,
                        dashed: d,
                    } => {
                        brush.SetColor(&color(c));
                        let style = if d { &dashed } else { &miter };
                        if radius > 0.0 {
                            rt.DrawRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: d2d_rect(&rect),
                                    radiusX: radius,
                                    radiusY: radius,
                                },
                                &brush,
                                width,
                                style,
                            );
                        } else {
                            rt.DrawRectangle(&d2d_rect(&rect), &brush, width, style);
                        }
                    }
                    PaintOp::Line {
                        x0,
                        y0,
                        x1,
                        y1,
                        width,
                        color: c,
                        dashed: d,
                    } => {
                        brush.SetColor(&color(c));
                        rt.DrawLine(
                            Vector2 { x: x0, y: y0 },
                            Vector2 { x: x1, y: y1 },
                            &brush,
                            width,
                            if d { &dashed } else { &round },
                        );
                    }
                    PaintOp::Dot {
                        cx,
                        cy,
                        r,
                        color: c,
                    } => {
                        brush.SetColor(&color(c));
                        rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: Vector2 { x: cx, y: cy },
                                radiusX: r,
                                radiusY: r,
                            },
                            &brush,
                        );
                    }
                    PaintOp::PushClip(r) => {
                        rt.PushAxisAlignedClip(&d2d_rect(&r), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        clips += 1;
                    }
                    PaintOp::PopClip => {
                        if clips > 0 {
                            rt.PopAxisAlignedClip();
                            clips -= 1;
                        }
                    }
                    PaintOp::Tag {
                        x,
                        top,
                        height,
                        align,
                        text,
                        font_px,
                        pad_x,
                        radius,
                        bg,
                        fg,
                        fit,
                    } => {
                        let Some((layout, tw, th)) = self.text().and_then(|t| t.tag(text, font_px))
                        else {
                            continue;
                        };
                        let w = (tw + 2.0 * pad_x).ceil();
                        let mut left = match align {
                            TagAlign::Left => x,
                            TagAlign::Center => x - w / 2.0,
                        };
                        if align == TagAlign::Left {
                            left = left.min(bounds.right - w).max(bounds.left);
                        }
                        let pill = RectF::new(left, top, left + w, top + height);
                        if fit.is_some_and(|f| !f.contains(&pill))
                            || self.placed.iter().any(|p| p.intersects(&pill))
                        {
                            continue;
                        }
                        self.placed.push(pill);
                        brush.SetColor(&color(bg));
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: d2d_rect(&pill),
                                radiusX: radius,
                                radiusY: radius,
                            },
                            &brush,
                        );
                        brush.SetColor(&color(fg));
                        rt.DrawTextLayout(
                            Vector2 {
                                x: (left + pad_x).round(),
                                y: (top + (height - th) / 2.0).round(),
                            },
                            &layout,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                    }
                    PaintOp::Badge {
                        cx,
                        cy,
                        r,
                        glyph,
                        glyph_px,
                        bg,
                        fg,
                        ring,
                        ring_width,
                    } => {
                        let outer = r + ring_width;
                        let square = RectF::new(cx - outer, cy - outer, cx + outer, cy + outer);
                        if self.placed.iter().any(|p| p.intersects(&square)) {
                            continue;
                        }
                        self.placed.push(square);
                        for (rad, c) in [(outer, ring), (r, bg)] {
                            brush.SetColor(&color(c));
                            rt.FillEllipse(
                                &D2D1_ELLIPSE {
                                    point: Vector2 { x: cx, y: cy },
                                    radiusX: rad,
                                    radiusY: rad,
                                },
                                &brush,
                            );
                        }
                        let side = (2.0 * r).round();
                        if let Some(layout) =
                            self.text().and_then(|t| t.glyph(glyph, glyph_px, side))
                        {
                            brush.SetColor(&color(fg));
                            rt.DrawTextLayout(
                                Vector2 {
                                    x: cx - side / 2.0,
                                    y: cy - side / 2.0,
                                },
                                &layout,
                                &brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
                    }
                }
            }
        }
        for _ in 0..clips {
            unsafe { rt.PopAxisAlignedClip() };
        }
        self.ops = ops;
    }
}

#[cfg(test)]
mod tests;
