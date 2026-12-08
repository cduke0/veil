//! The private highlight overlay's look, as pure data.
//!
//! `OverlayConfig` (the user's settings) resolves to an [`OverlayLook`]; each
//! frame, [`build_ops`] turns the highlights on one overlay surface into a
//! list of [`PaintOp`]s. The Windows painter (`win::highlight_paint`) only
//! executes those ops with Direct2D. The Veil app's live preview
//! (`app/src/lib/overlayStyle.ts`) mirrors this file and executes the same
//! ops on a canvas, so the preview looks like the real overlay. Change both
//! together.
//!
//! Nothing here touches the stream: the overlay is the user's own view.

use veil_core::config::{
    OVERLAY_OPACITY_RANGE, OVERLAY_PADDING_RANGE, OVERLAY_ROUNDNESS_RANGE, OVERLAY_THICKNESS_RANGE,
    OverlayAnimation, OverlayColorMode, OverlayConfig, OverlayLabels, OverlayStyle,
    OverlayUnverified,
};
use veil_core::{Category, CategoryGroup, Rect};

use crate::style::{Rgba, parse_hex_color};

/// New highlights fade in over this long.
pub const FADE_MS: u64 = 220;
/// The "pulse" ring takes this long to grow and fade.
pub const PULSE_MS: u64 = 900;
/// How far the pulse ring travels, px at 100% scale.
pub const PULSE_TRAVEL: f32 = 16.0;
/// Dash and gap, in multiples of the stroke width (round dash caps).
pub const DASHES: [f32; 2] = [3.0, 2.5];
/// A highlight that overlaps a known one of the same category by this much
/// slack (px) is the same thing, moved: it keeps its age.
pub const TRACK_SLACK: i32 = 8;
/// A highlight the same size as a known one of the same category, in line
/// with it and at most this far away (px), is that one after a fast scroll:
/// it keeps its age too.
pub const TRACK_JUMP: i32 = 480;
/// Size difference (px) that still counts as the same size.
const TRACK_SIZE_SLACK: i32 = 6;
/// Label text size, px at 100% scale.
pub const TAG_FONT_PX: f32 = 11.0;
/// Icon badge radius, px at 100% scale.
pub const BADGE_RADIUS: f32 = 8.5;
/// Dark edge under light lines so they read on white backgrounds.
const KEYLINE: Rgba = [0.0, 0.0, 0.0, 0.22];

const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
}

/// Colours for `colorMode = by_group`. Okabe-Ito where it can be (colour-blind
/// safe), plus Veil violet for whole apps and manual hides and Tol's rose
/// for gaming.
pub const GROUP_COLORS: [(CategoryGroup, Rgba); 9] = [
    (CategoryGroup::LoginsAndSecrets, rgb(0xD5, 0x5E, 0x00)),
    (CategoryGroup::PersonalDetails, rgb(0x56, 0xB4, 0xE9)),
    (CategoryGroup::Money, rgb(0x00, 0x9E, 0x73)),
    (CategoryGroup::Notifications, rgb(0xF0, 0xE4, 0x42)),
    (CategoryGroup::Discord, rgb(0xCC, 0x79, 0xA7)),
    (CategoryGroup::Browser, rgb(0x00, 0x72, 0xB2)),
    (CategoryGroup::Coding, rgb(0xD5, 0x5E, 0x00)),
    (CategoryGroup::WholeAppsAndSites, rgb(0x8E, 0x7C, 0xFF)),
    (CategoryGroup::Gaming, rgb(0xEE, 0x66, 0x77)),
];
/// "Checking" (unverified) in `by_group` mode.
pub const CHECKING_COLOR: Rgba = rgb(0xE6, 0x9F, 0x00);
/// Colours for `by_group` with `color_blind_safe` on: Okabe-Ito only, plus a
/// light grey, so every two colours stay apart under protanopia,
/// deuteranopia and tritanopia (see the tests). Two pairs share a colour on
/// purpose, secrets in code with logins and whole sites with the browser;
/// their marks tell them apart. "Checking" stays [`CHECKING_COLOR`].
pub const SAFE_GROUP_COLORS: [(CategoryGroup, Rgba); 9] = [
    (CategoryGroup::LoginsAndSecrets, rgb(0xD5, 0x5E, 0x00)),
    (CategoryGroup::PersonalDetails, rgb(0x56, 0xB4, 0xE9)),
    (CategoryGroup::Money, rgb(0x00, 0x9E, 0x73)),
    (CategoryGroup::Notifications, rgb(0xF0, 0xE4, 0x42)),
    (CategoryGroup::Discord, rgb(0xCC, 0x79, 0xA7)),
    (CategoryGroup::Browser, rgb(0x00, 0x72, 0xB2)),
    (CategoryGroup::Coding, rgb(0xD5, 0x5E, 0x00)),
    (CategoryGroup::WholeAppsAndSites, rgb(0x00, 0x72, 0xB2)),
    (CategoryGroup::Gaming, rgb(0xDD, 0xDD, 0xDD)),
];
const INK_DARK: Rgba = rgb(0x14, 0x14, 0x18);
/// The stream label's classic dark pill (`veil_core::compose::DARK`, drawn
/// by `win::text`), for tags on `blocks`.
const STREAM_PILL: Rgba = [18.0 / 255.0, 19.0 / 255.0, 22.0 / 255.0, 0.82];
const INK_LIGHT: Rgba = rgb(0xFF, 0xFF, 0xFF);

pub fn group_color(g: CategoryGroup) -> Rgba {
    GROUP_COLORS
        .iter()
        .find(|(k, _)| *k == g)
        .map_or(CHECKING_COLOR, |(_, c)| *c)
}

/// [`group_color`] for colour-blind-safe mode.
pub fn safe_group_color(g: CategoryGroup) -> Rgba {
    SAFE_GROUP_COLORS
        .iter()
        .find(|(k, _)| *k == g)
        .map_or(CHECKING_COLOR, |(_, c)| *c)
}

/// The shape on a highlight's mark in colour-blind-safe mode: the cue that
/// doesn't need colour. Every kind of thing has its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mark {
    /// Three crossed lines, like a masked password.
    Asterisk,
    /// A filled dot.
    Dot,
    /// A diamond outline.
    Diamond,
    /// A triangle outline, like an alert.
    Triangle,
    /// A filled square.
    Square,
    /// A ring.
    Ring,
    /// Two bars, like lines of code.
    Bars,
    /// A cross.
    Cross,
    /// A plus, like a game pad.
    Plus,
    /// Three dots: still being checked.
    Ellipsis,
}

pub const GROUP_MARKS: [(CategoryGroup, Mark); 9] = [
    (CategoryGroup::LoginsAndSecrets, Mark::Asterisk),
    (CategoryGroup::PersonalDetails, Mark::Dot),
    (CategoryGroup::Money, Mark::Diamond),
    (CategoryGroup::Notifications, Mark::Triangle),
    (CategoryGroup::Discord, Mark::Square),
    (CategoryGroup::Browser, Mark::Ring),
    (CategoryGroup::Coding, Mark::Bars),
    (CategoryGroup::WholeAppsAndSites, Mark::Cross),
    (CategoryGroup::Gaming, Mark::Plus),
];

/// The mark for a kind of thing ("checking" has its own).
pub fn mark_for(c: Category) -> Mark {
    if c == Category::Unverified {
        return Mark::Ellipsis;
    }
    let g = c.group();
    GROUP_MARKS
        .iter()
        .find(|(k, _)| *k == g)
        .map_or(Mark::Ellipsis, |(_, m)| *m)
}

/// Mark chip radius, px at 100% scale.
pub const MARK_RADIUS: f32 = 7.5;
/// The dark ring around a mark chip, px at 100% scale.
const MARK_RING: f32 = 1.5;
/// How far a mark's centre sits outside the highlight's corner.
const MARK_OFFSET: f32 = 1.5;

/// How far a mark reaches right of (and above) its highlight's corner.
fn mark_reach(s: f32) -> f32 {
    (MARK_OFFSET + MARK_RADIUS + MARK_RING) * s
}

/// Ops for one mark: a chip in `color` with a dark ring, and the shape in
/// whichever ink contrasts with the chip. `alpha` scales everything. The
/// app's legend draws marks with this too (mirrored in `overlayStyle.ts`).
pub fn mark_ops(
    mark: Mark,
    cx: f32,
    cy: f32,
    s: f32,
    color: Rgba,
    alpha: f32,
    out: &mut Vec<PaintOp>,
) {
    let r = MARK_RADIUS * s;
    out.push(PaintOp::Dot {
        cx,
        cy,
        r: r + MARK_RING * s,
        color: with_alpha(KEYLINE, alpha * 1.2),
    });
    out.push(PaintOp::Dot {
        cx,
        cy,
        r,
        color: with_alpha(color, alpha),
    });
    let ink = with_alpha(contrast_ink(color), alpha);
    let g = 0.5 * r;
    let w = (1.5 * s).round().max(1.0);
    let line = |out: &mut Vec<PaintOp>, x0: f32, y0: f32, x1: f32, y1: f32| {
        out.push(PaintOp::Line {
            x0,
            y0,
            x1,
            y1,
            width: w,
            color: ink,
            dashed: false,
        });
    };
    match mark {
        Mark::Asterisk => {
            let (dx, dy) = (g * 0.866, g * 0.5);
            line(out, cx, cy - g, cx, cy + g);
            line(out, cx - dx, cy - dy, cx + dx, cy + dy);
            line(out, cx - dx, cy + dy, cx + dx, cy - dy);
        }
        Mark::Dot => out.push(PaintOp::Dot {
            cx,
            cy,
            r: g * 0.8,
            color: ink,
        }),
        Mark::Diamond => {
            let pts = [(cx, cy - g), (cx + g, cy), (cx, cy + g), (cx - g, cy)];
            for i in 0..4 {
                let (a, b) = (pts[i], pts[(i + 1) % 4]);
                line(out, a.0, a.1, b.0, b.1);
            }
        }
        Mark::Triangle => {
            let pts = [(cx, cy - g), (cx + g, cy + 0.8 * g), (cx - g, cy + 0.8 * g)];
            for i in 0..3 {
                let (a, b) = (pts[i], pts[(i + 1) % 3]);
                line(out, a.0, a.1, b.0, b.1);
            }
        }
        Mark::Square => {
            let h = 0.75 * g;
            out.push(PaintOp::Fill {
                rect: RectF::new(cx - h, cy - h, cx + h, cy + h),
                radius: 0.0,
                color: ink,
            });
        }
        Mark::Ring => {
            let h = 0.8 * g;
            out.push(PaintOp::Stroke {
                rect: RectF::new(cx - h, cy - h, cx + h, cy + h),
                radius: h,
                width: w,
                color: ink,
                dashed: false,
            });
        }
        Mark::Bars => {
            let d = 0.5 * g;
            line(out, cx - g, cy - d, cx + g, cy - d);
            line(out, cx - g, cy + d, cx + g, cy + d);
        }
        Mark::Cross => {
            let d = 0.8 * g;
            line(out, cx - d, cy - d, cx + d, cy + d);
            line(out, cx - d, cy + d, cx + d, cy - d);
        }
        Mark::Plus => {
            line(out, cx - g, cy, cx + g, cy);
            line(out, cx, cy - g, cx, cy + g);
        }
        Mark::Ellipsis => {
            let dr = (0.3 * g).max(1.0);
            for k in [-1.0f32, 0.0, 1.0] {
                out.push(PaintOp::Dot {
                    cx: cx + k * 0.85 * g,
                    cy,
                    r: dr,
                    color: ink,
                });
            }
        }
    }
}

/// Glyphs from Segoe Fluent Icons (Windows 11) / Segoe MDL2 Assets (Windows 10).
pub fn icon_glyph(c: Category) -> char {
    if c == Category::Unverified {
        return '\u{E721}'; // Search: "checking"
    }
    match c.group() {
        CategoryGroup::LoginsAndSecrets => '\u{E72E}',  // Lock
        CategoryGroup::PersonalDetails => '\u{E77B}',   // Contact
        CategoryGroup::Money => '\u{E8C7}',             // PaymentCard
        CategoryGroup::Notifications => '\u{EA8F}',     // Ringer
        CategoryGroup::Discord => '\u{E8BD}',           // Message
        CategoryGroup::Browser => '\u{E774}',           // Globe
        CategoryGroup::Coding => '\u{E943}',            // Code
        CategoryGroup::WholeAppsAndSites => '\u{ED1A}', // Hide
        CategoryGroup::Gaming => '\u{E7FC}',            // Game
    }
}

/// The tag text: the kind of thing, never the thing itself.
pub fn label_text(c: Category) -> &'static str {
    c.label()
}

fn with_alpha(c: Rgba, a: f32) -> Rgba {
    [c[0], c[1], c[2], (c[3] * a).clamp(0.0, 1.0)]
}

fn linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG relative luminance of an sRGB colour.
pub fn luminance(c: Rgba) -> f32 {
    0.2126 * linear(c[0]) + 0.7152 * linear(c[1]) + 0.0722 * linear(c[2])
}

/// Dark or white text, whichever contrasts more with `bg`.
pub fn contrast_ink(bg: Rgba) -> Rgba {
    let l = luminance(bg);
    let on_white = 1.05 / (l + 0.05);
    let on_dark = (l + 0.05) / (luminance(INK_DARK) + 0.05);
    if on_dark >= on_white {
        INK_DARK
    } else {
        INK_LIGHT
    }
}

/// `OverlayConfig` with numbers as floats and the colour parsed. Sizes are
/// px at 100% scale.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayLook {
    pub style: OverlayStyle,
    pub color_mode: OverlayColorMode,
    pub color: Rgba,
    /// 0.2..=1
    pub opacity: f32,
    pub thickness: f32,
    pub roundness: f32,
    pub padding: f32,
    pub unverified: OverlayUnverified,
    pub labels: OverlayLabels,
    pub animation: OverlayAnimation,
    /// The app's reduce-motion setting, or Windows' when that is unset.
    pub reduce_motion: bool,
    /// Colour-blind-safe palette and a mark on every highlight.
    pub color_blind_safe: bool,
}

impl OverlayLook {
    pub fn resolve(cfg: &OverlayConfig, reduce_motion: bool) -> Self {
        let num = |v: u8, (lo, hi): (u8, u8)| v.clamp(lo, hi) as f32;
        Self {
            style: cfg.style,
            color_mode: cfg.color_mode,
            color: parse_hex_color(&cfg.color),
            opacity: num(cfg.opacity, OVERLAY_OPACITY_RANGE) / 100.0,
            thickness: num(cfg.thickness, OVERLAY_THICKNESS_RANGE),
            roundness: num(cfg.roundness, OVERLAY_ROUNDNESS_RANGE),
            padding: num(cfg.padding, OVERLAY_PADDING_RANGE),
            unverified: cfg.unverified,
            labels: cfg.labels,
            animation: cfg.animation,
            reduce_motion,
            color_blind_safe: cfg.color_blind_safe,
        }
    }

    /// The colour a highlight of this category is drawn in.
    pub fn color_for(&self, c: Category) -> Rgba {
        match self.color_mode {
            OverlayColorMode::Single => self.color,
            OverlayColorMode::ByGroup if c == Category::Unverified => CHECKING_COLOR,
            OverlayColorMode::ByGroup if self.color_blind_safe => safe_group_color(c.group()),
            OverlayColorMode::ByGroup => group_color(c.group()),
        }
    }

    /// How far (px at 100% scale) anything this look draws can reach outside
    /// a highlight's rect: padding, strokes, glow, the pulse ring and, with
    /// labels on, a tag beside it.
    pub fn reach_px(&self) -> f32 {
        if self.labels == OverlayLabels::Off {
            96.0
        } else {
            224.0
        }
    }

    /// How long a new highlight animates.
    pub fn animation_ms(&self) -> u64 {
        match self.animation {
            OverlayAnimation::None => 0,
            OverlayAnimation::Fade => FADE_MS,
            OverlayAnimation::Pulse if self.reduce_motion => FADE_MS,
            OverlayAnimation::Pulse => PULSE_MS,
        }
    }
}

impl Default for OverlayLook {
    fn default() -> Self {
        Self::resolve(&OverlayConfig::default(), false)
    }
}

/// Entrance of a highlight `age_ms` after it first appeared.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Appear {
    /// Multiplies every alpha.
    pub alpha: f32,
    /// Pulse ring progress 0..1, while it runs.
    pub pulse: Option<f32>,
}

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Reduce motion keeps opacity fades and drops the moving ring.
pub fn appear(animation: OverlayAnimation, age_ms: u64, reduce_motion: bool) -> Appear {
    let fade = ease_out_cubic(age_ms as f32 / FADE_MS as f32);
    match animation {
        OverlayAnimation::None => Appear {
            alpha: 1.0,
            pulse: None,
        },
        OverlayAnimation::Fade => Appear {
            alpha: fade,
            pulse: None,
        },
        OverlayAnimation::Pulse => Appear {
            alpha: fade,
            pulse: (!reduce_motion && age_ms < PULSE_MS).then(|| age_ms as f32 / PULSE_MS as f32),
        },
    }
}

/// Remembers when each highlight first appeared, so moving or re-sent
/// highlights don't animate again.
#[derive(Debug, Default)]
pub struct AppearTracker {
    known: Vec<(Rect, Category, u64)>,
    next: Vec<(Rect, Category, u64)>,
}

impl AppearTracker {
    /// Match `items` (desktop rects) against what was known and return each
    /// one's first-seen time, in order. Calling it again with the same list
    /// changes nothing, so every overlay can call it for the same frame.
    pub fn update(&mut self, items: &[(Rect, Category)], now_ms: u64) -> &[(Rect, Category, u64)] {
        let same = items.len() == self.known.len()
            && items
                .iter()
                .zip(&self.known)
                .all(|(a, b)| a.0 == b.0 && a.1 == b.1);
        if same {
            return &self.known;
        }
        self.next.clear();
        for &(rect, cat) in items {
            let grown = rect.inflate(TRACK_SLACK);
            let overlapping = self
                .known
                .iter()
                .filter(|k| k.1 == cat && grown.intersects(&k.0))
                .max_by_key(|k| (grown.intersect(&k.0).area(), std::cmp::Reverse(k.2)));
            let jumped = || {
                self.known
                    .iter()
                    .filter(|k| k.1 == cat && moved_from(&k.0, &rect))
                    .min_by_key(|k| ((k.0.x - rect.x).abs() + (k.0.y - rect.y).abs(), k.2))
            };
            let born = overlapping.or_else(jumped).map_or(now_ms, |k| k.2);
            self.next.push((rect, cat, born));
        }
        std::mem::swap(&mut self.known, &mut self.next);
        &self.known
    }

    /// Forget everything: the next highlights are all new.
    pub fn reset(&mut self) {
        self.known.clear();
    }
}

/// Could `to` be `from` after content scrolled: same size, in the same
/// column or row, not too far.
fn moved_from(from: &Rect, to: &Rect) -> bool {
    let same_size =
        (from.w - to.w).abs() <= TRACK_SIZE_SLACK && (from.h - to.h).abs() <= TRACK_SIZE_SLACK;
    let (dx, dy) = ((from.x - to.x).abs(), (from.y - to.y).abs());
    let in_line = dx <= TRACK_SIZE_SLACK || dy <= TRACK_SIZE_SLACK;
    same_size && in_line && dx.max(dy) <= TRACK_JUMP
}

/// Float rect, left/top/right/bottom.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn from_rect(r: &Rect) -> Self {
        Self::new(r.x as f32, r.y as f32, r.right() as f32, r.bottom() as f32)
    }

    pub fn inflate(&self, d: f32) -> Self {
        Self::new(self.left - d, self.top - d, self.right + d, self.bottom + d)
    }

    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }

    pub fn intersects(&self, o: &RectF) -> bool {
        self.left < o.right && o.left < self.right && self.top < o.bottom && o.top < self.bottom
    }

    pub fn contains(&self, o: &RectF) -> bool {
        o.left >= self.left && o.top >= self.top && o.right <= self.right && o.bottom <= self.bottom
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagAlign {
    /// `x` is the pill's left edge.
    Left,
    /// `x` is the pill's centre.
    Center,
}

/// One drawing step, in surface pixels. Executors draw them in order.
#[derive(Debug, Clone, PartialEq)]
pub enum PaintOp {
    /// Filled (rounded) rectangle.
    Fill {
        rect: RectF,
        radius: f32,
        color: Rgba,
    },
    /// Stroke centred on a (rounded) rectangle's edge. Dashes follow
    /// [`DASHES`] in multiples of `width`, with round caps.
    Stroke {
        rect: RectF,
        radius: f32,
        width: f32,
        color: Rgba,
        dashed: bool,
    },
    /// Straight line with round caps.
    Line {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        color: Rgba,
        dashed: bool,
    },
    /// Filled circle.
    Dot {
        cx: f32,
        cy: f32,
        r: f32,
        color: Rgba,
    },
    /// Clip what follows to an axis-aligned rect, until `PopClip`.
    PushClip(RectF),
    PopClip,
    /// A text pill. The executor measures `text` (semibold UI font,
    /// `font_px`), makes the pill `text width + 2 * pad_x` wide and `height`
    /// tall at (`x`, `top`) per `align`, keeps it inside the surface
    /// horizontally, and skips it if it would leave `fit` or overlap a pill
    /// or badge it already drew this frame. Text is centred vertically.
    Tag {
        x: f32,
        top: f32,
        height: f32,
        align: TagAlign,
        text: &'static str,
        font_px: f32,
        pad_x: f32,
        radius: f32,
        bg: Rgba,
        fg: Rgba,
        fit: Option<RectF>,
    },
    /// A round icon badge (skipped if it overlaps an earlier pill or badge).
    Badge {
        cx: f32,
        cy: f32,
        r: f32,
        glyph: char,
        glyph_px: f32,
        bg: Rgba,
        fg: Rgba,
        /// Soft ring under the badge.
        ring: Rgba,
        ring_width: f32,
    },
}

/// One highlight on one surface: rect in surface pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaintItem {
    pub rect: Rect,
    pub category: Category,
    pub born_ms: u64,
}

/// Everything the ops for one item need.
struct Ctx {
    s: f32,
    t: f32,
    rad: f32,
    r: RectF,
    c: Rgba,
    /// Alpha for shapes: opacity x entrance x (dimmer for "checking").
    m: f32,
    /// Alpha for labels: opacity x entrance, never dimmed so text stays readable.
    ml: f32,
    dashed: bool,
}

impl Ctx {
    fn col(&self, a: f32) -> Rgba {
        with_alpha(self.c, self.m * a)
    }

    /// The rect the main stroke runs along: just outside the content.
    fn edge(&self) -> (RectF, f32) {
        let e = self.r.inflate(self.t / 2.0);
        let radius = if self.rad > 0.0 {
            self.rad + self.t / 2.0
        } else {
            0.0
        };
        (e, radius)
    }

    fn keyline_stroke(&self, out: &mut Vec<PaintOp>, rect: RectF, radius: f32) {
        if !self.dashed {
            out.push(PaintOp::Stroke {
                rect,
                radius,
                width: self.t + 2.0 * self.s,
                color: with_alpha(KEYLINE, self.m),
                dashed: false,
            });
        }
    }

    /// Hairline outline for styles that have no line of their own.
    fn dashed_outline(&self, out: &mut Vec<PaintOp>, radius: f32) {
        if self.dashed {
            let w = (1.5 * self.s).round().max(1.0);
            out.push(PaintOp::Stroke {
                rect: self.r.inflate(w / 2.0),
                radius: if radius > 0.0 { radius + w / 2.0 } else { 0.0 },
                width: w,
                color: self.col(0.9),
                dashed: true,
            });
        }
    }
}

/// Vertical extent of the underline bar: (centre y, height).
fn underline_bar(cx: &Ctx) -> (f32, f32) {
    let h = (cx.t + cx.s).round().max(2.0);
    let gap = (2.0 * cx.s).round();
    (cx.r.bottom + gap + h / 2.0, h)
}

/// Radius of the pin in the `dots` style.
fn dot_radius(look: &OverlayLook, s: f32) -> f32 {
    (2.5 + look.thickness) * s
}

fn stripe_radius(rad: f32, s: f32) -> f32 {
    rad.min(4.0 * s)
}

fn shapes(look: &OverlayLook, cx: &Ctx, out: &mut Vec<PaintOp>) {
    let (s, t, r) = (cx.s, cx.t, cx.r);
    match look.style {
        OverlayStyle::Outline => {
            let (e, er) = cx.edge();
            out.push(PaintOp::Fill {
                rect: r,
                radius: cx.rad,
                color: cx.col(0.08),
            });
            cx.keyline_stroke(out, e, er);
            out.push(PaintOp::Stroke {
                rect: e,
                radius: er,
                width: t,
                color: cx.col(1.0),
                dashed: cx.dashed,
            });
        }
        OverlayStyle::Corners => {
            let (e, er) = cx.edge();
            let short = e.width().min(e.height());
            let arm = (short * 0.28)
                .clamp(6.0 * s, 24.0 * s)
                .max(er + 3.0 * s)
                .min(short / 2.0);
            let m = t + s;
            let boxes = [
                RectF::new(e.left - m, e.top - m, e.left + arm, e.top + arm),
                RectF::new(e.right - arm, e.top - m, e.right + m, e.top + arm),
                RectF::new(e.left - m, e.bottom - arm, e.left + arm, e.bottom + m),
                RectF::new(e.right - arm, e.bottom - arm, e.right + m, e.bottom + m),
            ];
            for b in boxes {
                out.push(PaintOp::PushClip(b));
                cx.keyline_stroke(out, e, er);
                out.push(PaintOp::Stroke {
                    rect: e,
                    radius: er,
                    width: t,
                    color: cx.col(1.0),
                    dashed: cx.dashed,
                });
                out.push(PaintOp::PopClip);
            }
        }
        OverlayStyle::Underline => {
            let (y, h) = underline_bar(cx);
            let x0 = r.left + h / 2.0;
            let x1 = (r.right - h / 2.0).max(x0);
            if !cx.dashed {
                out.push(PaintOp::Line {
                    x0,
                    y0: y,
                    x1,
                    y1: y,
                    width: h + 2.0 * s,
                    color: with_alpha(KEYLINE, cx.m * 0.8),
                    dashed: false,
                });
            }
            out.push(PaintOp::Line {
                x0,
                y0: y,
                x1,
                y1: y,
                width: h,
                color: cx.col(1.0),
                dashed: cx.dashed,
            });
        }
        OverlayStyle::Tint => {
            out.push(PaintOp::Fill {
                rect: r,
                radius: cx.rad,
                color: cx.col(0.3),
            });
            cx.dashed_outline(out, cx.rad);
        }
        OverlayStyle::Glow => {
            let (e, er) = cx.edge();
            let spread = (6.0 + 2.0 * look.thickness) * s;
            const LAYERS: usize = 6;
            let band = spread / LAYERS as f32;
            for i in 0..LAYERS {
                let off = t + band * (i as f32 + 0.5);
                let fall = 1.0 - i as f32 / LAYERS as f32;
                out.push(PaintOp::Stroke {
                    rect: r.inflate(off),
                    radius: cx.rad + off,
                    width: band + 0.5,
                    color: cx.col(0.2 * fall * fall),
                    dashed: false,
                });
            }
            out.push(PaintOp::Fill {
                rect: r,
                radius: cx.rad,
                color: cx.col(0.1),
            });
            out.push(PaintOp::Stroke {
                rect: e,
                radius: er,
                width: t,
                color: cx.col(1.0),
                dashed: cx.dashed,
            });
            if !cx.dashed {
                out.push(PaintOp::Stroke {
                    rect: e,
                    radius: er,
                    width: (t * 0.4).round().max(1.0),
                    color: with_alpha(INK_LIGHT, cx.m * 0.55),
                    dashed: false,
                });
            }
        }
        OverlayStyle::Stripes => {
            let rad = stripe_radius(cx.rad, s);
            out.push(PaintOp::Fill {
                rect: r,
                radius: rad,
                color: cx.col(0.1),
            });
            let mut period = (6.0 + 2.0 * look.thickness) * s;
            let span = r.width() + r.height();
            if span / period > 600.0 {
                period = span / 600.0;
            }
            let width = (period * 0.42).max(1.0);
            out.push(PaintOp::PushClip(r));
            let mut x = r.left - r.height();
            while x < r.right {
                out.push(PaintOp::Line {
                    x0: x,
                    y0: r.bottom,
                    x1: x + r.height(),
                    y1: r.top,
                    width,
                    color: cx.col(0.32),
                    dashed: false,
                });
                x += period;
            }
            out.push(PaintOp::PopClip);
            let e = r.inflate(t / 2.0);
            let er = if rad > 0.0 { rad + t / 2.0 } else { 0.0 };
            out.push(PaintOp::Stroke {
                rect: e,
                radius: er,
                width: t,
                color: cx.col(1.0),
                dashed: cx.dashed,
            });
        }
        OverlayStyle::Blocks => {
            out.push(PaintOp::Fill {
                rect: r,
                radius: cx.rad,
                color: cx.col(1.0),
            });
            if cx.dashed {
                let w = (1.5 * s).round().max(1.0);
                out.push(PaintOp::Stroke {
                    rect: r.inflate(-w / 2.0),
                    radius: (cx.rad - w / 2.0).max(0.0),
                    width: w,
                    color: with_alpha(contrast_ink(cx.c), cx.m * 0.85),
                    dashed: true,
                });
            }
        }
        OverlayStyle::Dots => {
            out.push(PaintOp::Fill {
                rect: r,
                radius: cx.rad,
                color: cx.col(0.07),
            });
            cx.dashed_outline(out, cx.rad);
            if look.labels != OverlayLabels::Icon {
                let d = dot_radius(look, s);
                out.push(PaintOp::Dot {
                    cx: r.left,
                    cy: r.top,
                    r: d + 2.5 * s,
                    color: with_alpha(KEYLINE, cx.m),
                });
                out.push(PaintOp::Dot {
                    cx: r.left,
                    cy: r.top,
                    r: d + 1.5 * s,
                    color: with_alpha(INK_LIGHT, cx.m * 0.95),
                });
                out.push(PaintOp::Dot {
                    cx: r.left,
                    cy: r.top,
                    r: d,
                    color: cx.col(1.0),
                });
            }
        }
    }
}

fn pulse_ring(look: &OverlayLook, cx: &Ctx, q: f32, out: &mut Vec<PaintOp>) {
    let travel = PULSE_TRAVEL * cx.s * ease_out_cubic(q);
    let fade = (1.0 - q) * (1.0 - q);
    let width = (cx.t * (1.0 - q)).max(1.0);
    let (rect, radius) = if look.style == OverlayStyle::Dots {
        let base = if look.labels == OverlayLabels::Icon {
            BADGE_RADIUS * cx.s
        } else {
            dot_radius(look, cx.s) + 1.5 * cx.s
        };
        let rr = base + travel;
        (
            RectF::new(cx.r.left - rr, cx.r.top - rr, cx.r.left + rr, cx.r.top + rr),
            rr,
        )
    } else {
        let off = cx.t / 2.0 + travel;
        (cx.r.inflate(off), cx.rad + off)
    };
    out.push(PaintOp::Stroke {
        rect,
        radius,
        width,
        color: with_alpha(cx.c, cx.m * 0.6 * fade),
        dashed: false,
    });
}

/// How far a style's shape reaches right of `r.right` (for tag placement).
fn reach_side(look: &OverlayLook, cx: &Ctx) -> f32 {
    match look.style {
        OverlayStyle::Dots => 0.0,
        _ => reach_above(look, cx),
    }
}

/// How far a style's shape reaches above `r.top` (for tag placement).
fn reach_above(look: &OverlayLook, cx: &Ctx) -> f32 {
    match look.style {
        OverlayStyle::Outline | OverlayStyle::Corners | OverlayStyle::Stripes => cx.t,
        OverlayStyle::Glow => cx.t + 2.0 * cx.s,
        OverlayStyle::Underline | OverlayStyle::Tint | OverlayStyle::Blocks => 0.0,
        OverlayStyle::Dots => dot_radius(look, cx.s) + 1.5 * cx.s,
    }
}

fn label(look: &OverlayLook, cx: &Ctx, cat: Category, bounds: RectF, out: &mut Vec<PaintOp>) {
    let (s, r) = (cx.s, cx.r);
    match look.labels {
        OverlayLabels::Off => {}
        OverlayLabels::Tag => {
            let font_px = (TAG_FONT_PX * s).round().max(9.0);
            let height = (font_px * 1.34 + 4.0 * s).round();
            let gap = (2.0 * s).round();
            // On blocks, the tag looks like the stream's own label: a dark pill.
            let (bg, fg) = if look.style == OverlayStyle::Blocks {
                (
                    with_alpha(STREAM_PILL, cx.ml),
                    with_alpha(INK_LIGHT, cx.ml * 0.94),
                )
            } else {
                (
                    with_alpha(cx.c, cx.ml * 0.95),
                    with_alpha(contrast_ink(cx.c), cx.ml),
                )
            };
            let radius = cx.rad.clamp(2.0 * s, height / 2.0);
            let tag = |x: f32, top: f32, align: TagAlign, fit: Option<RectF>| PaintOp::Tag {
                x,
                top,
                height,
                align,
                text: label_text(cat),
                font_px,
                pad_x: (6.0 * s).round(),
                radius,
                bg,
                fg,
                fit,
            };
            let reach = reach_above(look, cx);
            let above = r.top - reach - gap - height;
            let inside = (r.left + 2.0 * s, r.top + 2.0 * s);
            // A line of text gets its tag beside it, where there's usually
            // room, instead of over the line above.
            let mut side = r.right + reach_side(look, cx) + (3.0 * s).round();
            if look.color_blind_safe {
                // Clear of the mark on the top-right corner.
                side += mark_reach(s);
            }
            let estimate = label_text(cat).chars().count() as f32 * font_px * 0.6 + 12.0 * s;
            let line_like = r.height() <= height * 2.5;
            out.push(match look.style {
                OverlayStyle::Blocks => tag(
                    (r.left + r.right) / 2.0,
                    (r.top + r.bottom - height) / 2.0,
                    TagAlign::Center,
                    Some(r.inflate(-2.0 * s)),
                ),
                _ if line_like && side + estimate <= bounds.right => tag(
                    side,
                    ((r.top + r.bottom - height) / 2.0).round(),
                    TagAlign::Left,
                    None,
                ),
                OverlayStyle::Dots => {
                    let d = dot_radius(look, s) + 1.5 * s;
                    tag(
                        r.left + d + 3.0 * s,
                        r.top - height / 2.0,
                        TagAlign::Left,
                        None,
                    )
                }
                OverlayStyle::Underline => {
                    let (y, h) = underline_bar(cx);
                    let below = y + h / 2.0 + gap;
                    if below + height <= bounds.bottom {
                        tag(r.left, below, TagAlign::Left, None)
                    } else {
                        tag(r.left, above, TagAlign::Left, None)
                    }
                }
                _ if above < bounds.top => tag(inside.0, inside.1, TagAlign::Left, None),
                _ => tag(r.left - reach, above, TagAlign::Left, None),
            });
        }
        OverlayLabels::Icon => {
            let rr = BADGE_RADIUS * s;
            let (bx, by) = match look.style {
                OverlayStyle::Blocks => ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0),
                OverlayStyle::Underline => (r.left, underline_bar(cx).0),
                _ => (r.left, r.top),
            };
            if look.style == OverlayStyle::Blocks && (r.width() < 2.0 * rr || r.height() < 2.0 * rr)
            {
                return;
            }
            out.push(PaintOp::Badge {
                cx: bx,
                cy: by,
                r: rr,
                glyph: icon_glyph(cat),
                glyph_px: (10.0 * s).round(),
                bg: with_alpha(cx.c, cx.ml),
                fg: with_alpha(contrast_ink(cx.c), cx.ml),
                ring: with_alpha(KEYLINE, cx.ml * 1.2),
                ring_width: 1.5 * s,
            });
        }
    }
}

/// The mark sits just outside the top-right corner (the right end of an
/// underline), clear of the dots pin and icon badges on the left.
fn mark(look: &OverlayLook, cx: &Ctx, cat: Category, out: &mut Vec<PaintOp>) {
    let off = MARK_OFFSET * cx.s;
    let (x, y) = match look.style {
        OverlayStyle::Underline => (cx.r.right + off, underline_bar(cx).0),
        _ => (cx.r.right + off, cx.r.top - off),
    };
    mark_ops(mark_for(cat), x, y, cx.s, cx.c, cx.ml, out);
}

fn ctx_for(look: &OverlayLook, item: &PaintItem, scale: f32, now_ms: u64) -> Option<(Ctx, Appear)> {
    let unverified = item.category == Category::Unverified;
    if unverified && look.unverified == OverlayUnverified::Hidden {
        return None;
    }
    let a = appear(
        look.animation,
        now_ms.saturating_sub(item.born_ms),
        look.reduce_motion,
    );
    let ml = look.opacity * a.alpha;
    let mut m = ml;
    if unverified && look.unverified == OverlayUnverified::Dimmer {
        m *= 0.5;
    }
    let s = scale.max(0.5);
    Some((
        Ctx {
            s,
            t: (look.thickness * s).round().max(1.0),
            rad: look.roundness * s,
            r: RectF::from_rect(&item.rect).inflate(look.padding * s),
            c: look.color_for(item.category),
            m,
            ml,
            dashed: unverified && look.unverified == OverlayUnverified::Dashed,
        },
        a,
    ))
}

/// Paint ops for the highlights on one surface. `items` are in surface
/// pixels (the caller subtracts the surface origin) and get sorted in place:
/// "checking" areas first, then bigger before smaller, so small things stay
/// on top. `bounds` is the surface, `scale` its DPI scale (1.0 = 96 dpi).
///
/// Returns when the last entrance animation ends, if one is still running:
/// keep redrawing until then.
pub fn build_ops(
    look: &OverlayLook,
    items: &mut [PaintItem],
    bounds: RectF,
    scale: f32,
    now_ms: u64,
    out: &mut Vec<PaintOp>,
) -> Option<u64> {
    out.clear();
    items.sort_by_key(|i| {
        (
            i.category != Category::Unverified,
            std::cmp::Reverse(i.rect.area()),
        )
    });
    let reach = bounds.inflate(48.0 * scale.max(0.5));
    let anim = look.animation_ms();
    let mut until: Option<u64> = None;
    for item in items.iter() {
        let Some((cx, a)) = ctx_for(look, item, scale, now_ms) else {
            continue;
        };
        if !cx.r.intersects(&reach) {
            continue;
        }
        let end = item.born_ms.saturating_add(anim);
        if end > now_ms {
            until = Some(until.map_or(end, |u: u64| u.max(end)));
        }
        shapes(look, &cx, out);
        if let Some(q) = a.pulse {
            pulse_ring(look, &cx, q, out);
        }
    }
    if look.color_blind_safe {
        // Marks over every shape, under the labels.
        for item in items.iter() {
            if let Some((cx, _)) = ctx_for(look, item, scale, now_ms)
                && cx.r.intersects(&reach)
            {
                mark(look, &cx, item.category, out);
            }
        }
    }
    if look.labels != OverlayLabels::Off {
        // Labels go on top of every shape, biggest things first.
        for item in items.iter().filter(|i| i.category != Category::Unverified) {
            label_item(look, item, bounds, scale, now_ms, &reach, out);
        }
        for item in items.iter().filter(|i| i.category == Category::Unverified) {
            label_item(look, item, bounds, scale, now_ms, &reach, out);
        }
    }
    until
}

fn label_item(
    look: &OverlayLook,
    item: &PaintItem,
    bounds: RectF,
    scale: f32,
    now_ms: u64,
    reach: &RectF,
    out: &mut Vec<PaintOp>,
) {
    if let Some((cx, _)) = ctx_for(look, item, scale, now_ms)
        && cx.r.intersects(reach)
    {
        label(look, &cx, item.category, bounds, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_core::config::OverlayPreset;

    #[test]
    fn blocks_tags_use_the_stream_label_pill() {
        let p = veil_core::compose::DARK;
        let want = [
            f32::from(p.pill[2]) / 255.0,
            f32::from(p.pill[1]) / 255.0,
            f32::from(p.pill[0]) / 255.0,
            p.pill_alpha,
        ];
        assert_eq!(STREAM_PILL, want);
    }

    /// The single-colour Classic look these tests start from (the default
    /// is Pins, coloured by kind).
    fn classic() -> OverlayConfig {
        let mut c = OverlayConfig {
            color_mode: OverlayColorMode::Single,
            ..OverlayConfig::default()
        };
        OverlayPreset::Classic.apply(&mut c);
        c
    }

    fn look(style: OverlayStyle) -> OverlayLook {
        let cfg = OverlayConfig {
            style,
            padding: 0,
            animation: OverlayAnimation::None,
            ..classic()
        };
        OverlayLook::resolve(&cfg, false)
    }

    fn item(rect: Rect, category: Category) -> PaintItem {
        PaintItem {
            rect,
            category,
            born_ms: 0,
        }
    }

    const BOUNDS: RectF = RectF::new(0.0, 0.0, 1920.0, 1080.0);

    fn ops(look: &OverlayLook, items: &[PaintItem], now: u64) -> (Vec<PaintOp>, Option<u64>) {
        let mut v = items.to_vec();
        let mut out = Vec::new();
        let until = build_ops(look, &mut v, BOUNDS, 1.0, now, &mut out);
        (out, until)
    }

    #[test]
    fn every_preset_and_style_resolves_and_draws() {
        let items = [
            item(Rect::new(100, 100, 240, 24), Category::Email),
            item(Rect::new(400, 300, 300, 200), Category::Unverified),
            item(Rect::new(0, 0, 50, 20), Category::Password),
        ];
        for &p in OverlayPreset::ALL {
            let mut cfg = classic();
            p.apply(&mut cfg);
            for mode in [OverlayColorMode::Single, OverlayColorMode::ByGroup] {
                for reduce in [false, true] {
                    cfg.color_mode = mode;
                    let l = OverlayLook::resolve(&cfg, reduce);
                    assert!(l.opacity > 0.0 && l.opacity <= 1.0);
                    let (out, _) = ops(&l, &items, 10_000);
                    assert!(!out.is_empty(), "{p:?} draws nothing");
                    let mut depth = 0i32;
                    for op in &out {
                        match op {
                            PaintOp::PushClip(_) => depth += 1,
                            PaintOp::PopClip => depth -= 1,
                            _ => {}
                        }
                        assert!(depth >= 0);
                    }
                    assert_eq!(depth, 0, "{p:?} leaves a clip pushed");
                }
            }
        }
    }

    #[test]
    fn every_look_stays_inside_its_reach() {
        let rect = Rect::new(400, 300, 240, 24);
        let items = [
            item(rect, Category::Email),
            item(rect, Category::Unverified),
        ];
        for &style in OverlayStyle::ALL {
            for labels in [OverlayLabels::Off, OverlayLabels::Tag, OverlayLabels::Icon] {
                for (animation, color_blind_safe) in [
                    (OverlayAnimation::None, false),
                    (OverlayAnimation::Pulse, false),
                    (OverlayAnimation::None, true),
                    (OverlayAnimation::Pulse, true),
                ] {
                    let cfg = OverlayConfig {
                        style,
                        labels,
                        animation,
                        color_blind_safe,
                        padding: OVERLAY_PADDING_RANGE.1,
                        thickness: OVERLAY_THICKNESS_RANGE.1,
                        roundness: OVERLAY_ROUNDNESS_RANGE.1,
                        ..classic()
                    };
                    let l = OverlayLook::resolve(&cfg, false);
                    for scale in [1.0f32, 2.5] {
                        let mut v = items.to_vec();
                        v.iter_mut().for_each(|i| i.born_ms = 9_800);
                        let mut out = Vec::new();
                        build_ops(&l, &mut v, BOUNDS, scale, 10_000, &mut out);
                        let reach = RectF::from_rect(&rect).inflate(l.reach_px() * scale);
                        let inside = |x: f32, y: f32| {
                            x >= reach.left - 0.5
                                && x <= reach.right + 0.5
                                && y >= reach.top - 0.5
                                && y <= reach.bottom + 0.5
                        };
                        for op in &out {
                            let ok = match *op {
                                PaintOp::Fill { rect: r, .. } => {
                                    inside(r.left, r.top) && inside(r.right, r.bottom)
                                }
                                PaintOp::Stroke { rect: r, width, .. } => {
                                    let r = r.inflate(width / 2.0);
                                    inside(r.left, r.top) && inside(r.right, r.bottom)
                                }
                                PaintOp::Line {
                                    x0,
                                    y0,
                                    x1,
                                    y1,
                                    width,
                                    ..
                                } => {
                                    let w = width / 2.0;
                                    inside(x0 - w, y0 - w)
                                        && inside(x1 + w, y1 + w)
                                        && inside(x0 + w, y0 + w)
                                        && inside(x1 - w, y1 - w)
                                }
                                PaintOp::Dot { cx, cy, r, .. }
                                | PaintOp::Badge { cx, cy, r, .. } => {
                                    inside(cx - r, cy - r) && inside(cx + r, cy + r)
                                }
                                PaintOp::Tag { x, top, height, .. } => {
                                    inside(x, top) && inside(x, top + height)
                                }
                                _ => true,
                            };
                            assert!(
                                ok,
                                "{style:?} {labels:?} {animation:?} marks {color_blind_safe} x{scale}: {op:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn colours_follow_the_mode() {
        let mut cfg = OverlayConfig {
            color: "#ff0000".into(),
            ..classic()
        };
        let l = OverlayLook::resolve(&cfg, false);
        assert_eq!(l.color_for(Category::Email), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(l.color_for(Category::Unverified), [1.0, 0.0, 0.0, 1.0]);
        cfg.color_mode = OverlayColorMode::ByGroup;
        let l = OverlayLook::resolve(&cfg, false);
        assert_eq!(l.color_for(Category::Unverified), CHECKING_COLOR);
        assert_eq!(l.color_for(Category::Email), rgb(0x56, 0xB4, 0xE9));
        assert_eq!(l.color_for(Category::Password), rgb(0xD5, 0x5E, 0x00));
        assert_eq!(l.color_for(Category::PaymentCard), rgb(0x00, 0x9E, 0x73));
        assert_eq!(l.color_for(Category::Manual), rgb(0x8E, 0x7C, 0xFF));
        // Every group has a colour, and the same group always gets the same one.
        for &c in Category::ALL {
            assert_eq!(l.color_for(c)[3], 1.0);
            assert_eq!(group_color(c.group()), group_color(c.group()));
        }
        assert_eq!(l.color_for(Category::Phone), l.color_for(Category::Email));
    }

    /// Machado, Oliveira and Fernandes (2009), full severity, on linear RGB.
    const CVD: [(&str, [[f32; 3]; 3]); 3] = [
        (
            "protanopia",
            [
                [0.152286, 1.052583, -0.204868],
                [0.114503, 0.786281, 0.099216],
                [-0.003882, -0.048116, 1.051998],
            ],
        ),
        (
            "deuteranopia",
            [
                [0.367322, 0.860646, -0.227968],
                [0.280085, 0.672501, 0.047413],
                [-0.011820, 0.042940, 0.968881],
            ],
        ),
        (
            "tritanopia",
            [
                [1.255528, -0.076749, -0.178779],
                [-0.078411, 0.930809, 0.147602],
                [0.004733, 0.691367, 0.303900],
            ],
        ),
    ];

    /// CIELAB (D65) of `c` as seen through `m`.
    fn lab_seen(c: Rgba, m: &[[f32; 3]; 3]) -> [f32; 3] {
        let l = [linear(c[0]), linear(c[1]), linear(c[2])];
        let v = m.map(|row| (row[0] * l[0] + row[1] * l[1] + row[2] * l[2]).clamp(0.0, 1.0));
        let x = 0.4124 * v[0] + 0.3576 * v[1] + 0.1805 * v[2];
        let y = 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2];
        let z = 0.0193 * v[0] + 0.1192 * v[1] + 0.9505 * v[2];
        let f = |t: f32| {
            if t > 216.0 / 24389.0 {
                t.cbrt()
            } else {
                (24389.0 / 27.0 * t + 16.0) / 116.0
            }
        };
        let (fx, fy, fz) = (f(x / 0.95047), f(y), f(z / 1.08883));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    }

    fn delta_e(a: [f32; 3], b: [f32; 3]) -> f32 {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    }

    fn all_groups() -> Vec<CategoryGroup> {
        let mut groups: Vec<CategoryGroup> = Vec::new();
        for &c in Category::ALL {
            if c != Category::Unverified && !groups.contains(&c.group()) {
                groups.push(c.group());
            }
        }
        groups
    }

    #[test]
    fn safe_palette_stays_apart_for_colour_blind_eyes() {
        let okabe_ito = [
            rgb(0xE6, 0x9F, 0x00),
            rgb(0x56, 0xB4, 0xE9),
            rgb(0x00, 0x9E, 0x73),
            rgb(0xF0, 0xE4, 0x42),
            rgb(0x00, 0x72, 0xB2),
            rgb(0xD5, 0x5E, 0x00),
            rgb(0xCC, 0x79, 0xA7),
            rgb(0xDD, 0xDD, 0xDD), // light grey for the dark overlay
        ];
        let groups = all_groups();
        assert_eq!(groups.len(), SAFE_GROUP_COLORS.len(), "a colour per group");
        let mut colours: Vec<Rgba> = vec![CHECKING_COLOR];
        for &g in &groups {
            let c = safe_group_color(g);
            assert!(okabe_ito.contains(&c), "{g:?} is off the palette");
            if !colours.contains(&c) {
                colours.push(c);
            }
        }
        // Every two different colours stay clearly apart, seen with each of
        // the common colour-vision deficiencies (and with typical vision).
        for (name, m) in CVD {
            for (i, a) in colours.iter().enumerate() {
                for b in &colours[i + 1..] {
                    let d = delta_e(lab_seen(*a, &m), lab_seen(*b, &m));
                    assert!(d >= 15.0, "{name}: {a:?} vs {b:?} only {d:.1} apart");
                }
            }
        }
        // The look picks it up only in by_group mode with the option on.
        let mut cfg = OverlayConfig {
            color_mode: OverlayColorMode::ByGroup,
            color_blind_safe: true,
            ..classic()
        };
        let l = OverlayLook::resolve(&cfg, false);
        assert_eq!(l.color_for(Category::Manual), rgb(0x00, 0x72, 0xB2));
        assert_eq!(l.color_for(Category::GameServer), rgb(0xDD, 0xDD, 0xDD));
        assert_eq!(l.color_for(Category::Email), rgb(0x56, 0xB4, 0xE9));
        assert_eq!(l.color_for(Category::Unverified), CHECKING_COLOR);
        cfg.color_mode = OverlayColorMode::Single;
        cfg.color = "#ff0000".into();
        let l = OverlayLook::resolve(&cfg, false);
        assert_eq!(l.color_for(Category::Manual), [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn every_kind_has_its_own_mark() {
        let groups = all_groups();
        let mut marks: Vec<Mark> = vec![mark_for(Category::Unverified)];
        for &g in &groups {
            let m = GROUP_MARKS
                .iter()
                .find(|(k, _)| *k == g)
                .map(|(_, m)| *m)
                .unwrap_or_else(|| panic!("{g:?} has no mark"));
            assert!(!marks.contains(&m), "{g:?} shares a mark");
            marks.push(m);
        }
        assert_eq!(marks.len(), groups.len() + 1);
        for &c in Category::ALL {
            if c != Category::Unverified {
                assert_ne!(mark_for(c), Mark::Ellipsis, "{c:?}");
            }
        }
        // Groups that share a colour are told apart by their marks.
        assert_eq!(
            safe_group_color(CategoryGroup::Coding),
            safe_group_color(CategoryGroup::LoginsAndSecrets)
        );
        assert_ne!(
            mark_for(Category::CredentialFile),
            mark_for(Category::Password)
        );
    }

    #[test]
    fn marks_stay_inside_their_chip() {
        for mark in [
            Mark::Asterisk,
            Mark::Dot,
            Mark::Diamond,
            Mark::Triangle,
            Mark::Square,
            Mark::Ring,
            Mark::Bars,
            Mark::Cross,
            Mark::Plus,
            Mark::Ellipsis,
        ] {
            for s in [1.0f32, 1.5, 2.0] {
                let mut out = Vec::new();
                let (x, y) = (50.0, 40.0);
                mark_ops(mark, x, y, s, rgb(0xF0, 0xE4, 0x42), 1.0, &mut out);
                assert!(out.len() >= 3, "{mark:?}: chip, ring and a shape");
                let chip = MARK_RADIUS * s;
                let inside =
                    |px: f32, py: f32| ((px - x).powi(2) + (py - y).powi(2)).sqrt() <= chip - 0.5;
                for op in &out[2..] {
                    let ok = match *op {
                        PaintOp::Line {
                            x0,
                            y0,
                            x1,
                            y1,
                            width,
                            ..
                        } => {
                            // Round caps reach half the width past each end.
                            let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt().max(1e-3);
                            let (ux, uy) =
                                ((x1 - x0) / len * width / 2.0, (y1 - y0) / len * width / 2.0);
                            inside(x0 - ux, y0 - uy) && inside(x1 + ux, y1 + uy)
                        }
                        PaintOp::Dot { cx, cy, r, .. } => {
                            inside(cx - r, cy)
                                && inside(cx + r, cy)
                                && inside(cx, cy - r)
                                && inside(cx, cy + r)
                        }
                        PaintOp::Fill { rect, .. } => {
                            inside(rect.left, rect.top) && inside(rect.right, rect.bottom)
                        }
                        PaintOp::Stroke { rect, width, .. } => {
                            let r = rect.inflate(width / 2.0);
                            inside(r.left, (r.top + r.bottom) / 2.0)
                                && inside(r.right, (r.top + r.bottom) / 2.0)
                        }
                        _ => false,
                    };
                    assert!(ok, "{mark:?} x{s}: {op:?}");
                }
                // Dark ink on the yellow chip.
                let ink = out[2..].iter().find_map(|o| match o {
                    PaintOp::Line { color, .. }
                    | PaintOp::Dot { color, .. }
                    | PaintOp::Fill { color, .. }
                    | PaintOp::Stroke { color, .. } => Some(*color),
                    _ => None,
                });
                assert_eq!(ink, Some(INK_DARK), "{mark:?}");
            }
        }
    }

    #[test]
    fn color_blind_safe_marks_every_highlight() {
        let chips = |out: &[PaintOp]| -> Vec<(f32, f32)> {
            out.iter()
                .filter_map(|o| match *o {
                    PaintOp::Dot { cx, cy, r, .. } if (r - MARK_RADIUS).abs() < 1e-4 => {
                        Some((cx, cy))
                    }
                    _ => None,
                })
                .collect()
        };
        let items = [
            item(Rect::new(100, 100, 200, 20), Category::Phone),
            item(Rect::new(400, 300, 300, 200), Category::Unverified),
            item(Rect::new(800, 100, 120, 20), Category::Password),
        ];
        for &style in OverlayStyle::ALL {
            let mut l = look(style);
            assert!(
                chips(&ops(&l, &items, 0).0).is_empty(),
                "{style:?}: no marks when off"
            );
            l.color_blind_safe = true;
            let (out, _) = ops(&l, &items, 0);
            let found = chips(&out);
            assert_eq!(found.len(), 3, "{style:?}");
            // Each one sits by its highlight's top-right corner.
            assert!(
                found
                    .iter()
                    .any(|&(x, y)| (x - 301.5).abs() < 0.01 && y <= 100.0 + 25.0)
            );
            assert!(found.iter().any(|&(x, _)| (x - 921.5).abs() < 0.01));
            // "Checking" hidden: no mark either.
            l.unverified = OverlayUnverified::Hidden;
            assert_eq!(chips(&ops(&l, &items, 0).0).len(), 2, "{style:?}");
        }
        // Marks come after the shapes and before the labels.
        let mut l = look(OverlayStyle::Outline);
        l.color_blind_safe = true;
        l.labels = OverlayLabels::Tag;
        let line = [item(Rect::new(100, 100, 200, 20), Category::Phone)];
        let (out, _) = ops(&l, &line, 0);
        let first_chip = out
            .iter()
            .position(|o| matches!(o, PaintOp::Dot { r, .. } if (*r - MARK_RADIUS).abs() < 1e-4))
            .unwrap();
        let first_tag = out
            .iter()
            .position(|o| matches!(o, PaintOp::Tag { .. }))
            .unwrap();
        assert!(first_chip < first_tag);
        assert!(
            out[..first_chip]
                .iter()
                .any(|o| matches!(o, PaintOp::Stroke { .. }))
        );
        // A tag beside a line of text clears the mark.
        let tag_x = out
            .iter()
            .find_map(|o| match o {
                PaintOp::Tag { x, .. } => Some(*x),
                _ => None,
            })
            .unwrap();
        assert!(tag_x >= 300.0 + mark_reach(1.0), "{tag_x}");
    }

    #[test]
    fn labels_name_the_kind_never_the_content() {
        assert_eq!(label_text(Category::Email), "Email");
        assert_eq!(label_text(Category::ApiKey), "Key / token");
        assert_eq!(label_text(Category::Unverified), "Checking");
        let mut l = look(OverlayStyle::Outline);
        l.labels = OverlayLabels::Tag;
        let tags = |out: &[PaintOp]| -> Vec<(&'static str, f32, f32)> {
            out.iter()
                .filter_map(|o| match o {
                    PaintOp::Tag { text, x, top, .. } => Some((*text, *x, *top)),
                    _ => None,
                })
                .collect()
        };
        // A line of text: the tag goes beside it.
        let (out, _) = ops(
            &l,
            &[item(Rect::new(100, 100, 200, 20), Category::Phone)],
            0,
        );
        let t = tags(&out);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].0, "Phone");
        assert!(t[0].1 > 300.0 && (95.0..=105.0).contains(&t[0].2), "{t:?}");
        // No room on the right: above it.
        let (out, _) = ops(
            &l,
            &[item(Rect::new(1800, 100, 110, 20), Category::Phone)],
            0,
        );
        assert!(tags(&out)[0].2 < 100.0);
        // A big area: above its top-left corner.
        let (out, _) = ops(
            &l,
            &[item(Rect::new(100, 100, 300, 200), Category::Phone)],
            0,
        );
        let t = tags(&out);
        assert!(t[0].1 <= 100.0 && t[0].2 < 100.0, "{t:?}");
        // At the top of the screen it moves inside.
        let (out, _) = ops(&l, &[item(Rect::new(100, 2, 300, 200), Category::Phone)], 0);
        assert!(tags(&out)[0].2 >= 2.0);
        // Tags come after every shape.
        let (out, _) = ops(
            &l,
            &[
                item(Rect::new(100, 100, 200, 20), Category::Phone),
                item(Rect::new(500, 100, 200, 20), Category::Email),
            ],
            0,
        );
        let first_tag = out
            .iter()
            .position(|o| matches!(o, PaintOp::Tag { .. }))
            .unwrap();
        assert!(
            out[first_tag..]
                .iter()
                .all(|o| matches!(o, PaintOp::Tag { .. }))
        );
        // Icons: one badge per item, glyph per kind.
        l.labels = OverlayLabels::Icon;
        let (out, _) = ops(
            &l,
            &[item(Rect::new(100, 100, 200, 20), Category::Password)],
            0,
        );
        assert!(out.iter().any(|o| matches!(
            o,
            PaintOp::Badge {
                glyph: '\u{E72E}',
                ..
            }
        )));
        assert_ne!(
            icon_glyph(Category::Email),
            icon_glyph(Category::Unverified)
        );
    }

    #[test]
    fn unverified_treatments() {
        let unv = [item(Rect::new(100, 100, 200, 100), Category::Unverified)];
        let mut l = look(OverlayStyle::Outline);
        let dashed = |out: &[PaintOp]| {
            out.iter().any(|o| {
                matches!(
                    o,
                    PaintOp::Stroke { dashed: true, .. } | PaintOp::Line { dashed: true, .. }
                )
            })
        };
        let max_alpha = |out: &[PaintOp]| {
            out.iter()
                .filter_map(|o| match o {
                    PaintOp::Stroke { color, .. } | PaintOp::Fill { color, .. } => Some(color[3]),
                    _ => None,
                })
                .fold(0.0f32, f32::max)
        };
        let (out, _) = ops(&l, &unv, 0);
        assert!(dashed(&out));
        l.unverified = OverlayUnverified::Same;
        let (same, _) = ops(&l, &unv, 0);
        assert!(!dashed(&same));
        l.unverified = OverlayUnverified::Dimmer;
        let (dim, _) = ops(&l, &unv, 0);
        assert!(!dashed(&dim));
        assert!((max_alpha(&dim) - max_alpha(&same) * 0.5).abs() < 1e-4);
        l.unverified = OverlayUnverified::Hidden;
        assert!(ops(&l, &unv, 0).0.is_empty());
        // Styles without lines of their own still get a dashed cue.
        for style in [OverlayStyle::Tint, OverlayStyle::Blocks, OverlayStyle::Dots] {
            let l = look(style);
            assert!(dashed(&ops(&l, &unv, 0).0), "{style:?}");
        }
        // Regular hides are never dashed.
        for &style in OverlayStyle::ALL {
            let l = look(style);
            assert!(!dashed(
                &ops(&l, &[item(Rect::new(10, 10, 80, 20), Category::Email)], 0).0
            ));
        }
    }

    #[test]
    fn corners_stay_in_the_corners() {
        let l = look(OverlayStyle::Corners);
        let (out, _) = ops(
            &l,
            &[item(Rect::new(100, 100, 400, 200), Category::Email)],
            0,
        );
        let clips: Vec<RectF> = out
            .iter()
            .filter_map(|o| match o {
                PaintOp::PushClip(r) => Some(*r),
                _ => None,
            })
            .collect();
        assert_eq!(clips.len(), 4);
        for c in &clips {
            assert!(c.width() < 60.0 && c.height() < 60.0, "{c:?}");
            // The middle of the top edge is in no clip box.
            assert!(!(c.left <= 300.0 && c.right >= 300.0));
        }
        // Every stroke is inside a clip.
        let mut depth = 0;
        for op in &out {
            match op {
                PaintOp::PushClip(_) => depth += 1,
                PaintOp::PopClip => depth -= 1,
                PaintOp::Stroke { .. } => assert_eq!(depth, 1),
                _ => {}
            }
        }
    }

    #[test]
    fn underline_only_paints_below() {
        let l = look(OverlayStyle::Underline);
        let (out, _) = ops(
            &l,
            &[item(Rect::new(100, 100, 300, 30), Category::Email)],
            0,
        );
        assert!(!out.is_empty());
        for op in &out {
            match op {
                PaintOp::Line { y0, y1, width, .. } => {
                    assert!(y0.min(*y1) - width / 2.0 >= 130.0 - 1e-3, "{op:?}");
                }
                other => panic!("underline draws only lines, got {other:?}"),
            }
        }
    }

    #[test]
    fn sizes_scale_with_dpi_and_stay_crisp() {
        let l = look(OverlayStyle::Outline);
        for (scale, want) in [(1.0, 2.0), (1.5, 3.0), (2.0, 4.0), (1.25, 3.0)] {
            let mut items = [item(Rect::new(100, 100, 300, 30), Category::Email)];
            let mut out = Vec::new();
            build_ops(&l, &mut items, BOUNDS, scale, 0, &mut out);
            let w = out
                .iter()
                .rev()
                .find_map(|o| match o {
                    PaintOp::Stroke { width, .. } => Some(*width),
                    _ => None,
                })
                .unwrap();
            assert_eq!(w, want, "scale {scale}");
            assert_eq!(w.fract(), 0.0, "whole pixels");
        }
    }

    #[test]
    fn padding_grows_the_highlight() {
        let mut l = look(OverlayStyle::Tint);
        l.padding = 4.0;
        let (out, _) = ops(&l, &[item(Rect::new(100, 100, 50, 20), Category::Email)], 0);
        match &out[0] {
            PaintOp::Fill { rect, .. } => assert_eq!(*rect, RectF::new(96.0, 96.0, 154.0, 124.0)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn far_away_items_are_skipped() {
        let l = look(OverlayStyle::Outline);
        let (out, _) = ops(
            &l,
            &[item(Rect::new(5000, 5000, 50, 20), Category::Email)],
            0,
        );
        assert!(out.is_empty());
    }

    #[test]
    fn entrance_timing() {
        assert_eq!(appear(OverlayAnimation::None, 0, false).alpha, 1.0);
        let start = appear(OverlayAnimation::Fade, 0, false);
        assert_eq!(start.alpha, 0.0);
        assert!(start.pulse.is_none());
        let mid = appear(OverlayAnimation::Fade, FADE_MS / 2, false).alpha;
        assert!(
            mid > 0.5 && mid < 1.0,
            "ease-out: past halfway at half time"
        );
        assert_eq!(appear(OverlayAnimation::Fade, FADE_MS, false).alpha, 1.0);
        let p = appear(OverlayAnimation::Pulse, 300, false);
        assert!(
            p.pulse
                .is_some_and(|q| (q - 300.0 / PULSE_MS as f32).abs() < 1e-6)
        );
        assert!(
            appear(OverlayAnimation::Pulse, PULSE_MS, false)
                .pulse
                .is_none()
        );
        // Reduce motion: the fade stays, the ring goes.
        let r = appear(OverlayAnimation::Pulse, 100, true);
        assert!(r.pulse.is_none());
        assert!(r.alpha > 0.0 && r.alpha < 1.0);

        let mut cfg = OverlayConfig {
            animation: OverlayAnimation::Pulse,
            ..classic()
        };
        assert_eq!(OverlayLook::resolve(&cfg, false).animation_ms(), PULSE_MS);
        assert_eq!(OverlayLook::resolve(&cfg, true).animation_ms(), FADE_MS);
        cfg.animation = OverlayAnimation::None;
        assert_eq!(OverlayLook::resolve(&cfg, false).animation_ms(), 0);
    }

    #[test]
    fn build_ops_reports_running_animations() {
        let mut l = look(OverlayStyle::Outline);
        l.animation = OverlayAnimation::Pulse;
        let items = [PaintItem {
            rect: Rect::new(100, 100, 50, 20),
            category: Category::Email,
            born_ms: 1000,
        }];
        let (out, until) = ops(&l, &items, 1100);
        assert_eq!(until, Some(1000 + PULSE_MS));
        let strokes = out
            .iter()
            .filter(|o| matches!(o, PaintOp::Stroke { .. }))
            .count();
        let (_, after) = ops(&l, &items, 1000 + PULSE_MS);
        assert_eq!(after, None);
        let (calm, _) = ops(&l, &items, 5000);
        let calm_strokes = calm
            .iter()
            .filter(|o| matches!(o, PaintOp::Stroke { .. }))
            .count();
        assert_eq!(strokes, calm_strokes + 1, "one pulse ring while it runs");
        l.reduce_motion = true;
        let (rm, until) = ops(&l, &items, 1100);
        assert_eq!(until, Some(1000 + FADE_MS));
        assert_eq!(
            rm.iter()
                .filter(|o| matches!(o, PaintOp::Stroke { .. }))
                .count(),
            calm_strokes
        );
    }

    #[test]
    fn tracker_keeps_age_of_moved_things() {
        let mut t = AppearTracker::default();
        let a = (Rect::new(100, 100, 200, 20), Category::Email);
        let b = (Rect::new(100, 300, 200, 20), Category::Phone);
        assert_eq!(t.update(&[a], 1000)[0].2, 1000);
        // Same list again (another monitor drawing the same frame): no change.
        assert_eq!(t.update(&[a], 1500)[0].2, 1000);
        // Scrolled by 12 px and a new one appears.
        let moved = (Rect::new(100, 88, 200, 20), Category::Email);
        let r = t.update(&[moved, b], 2000).to_vec();
        assert_eq!(r[0].2, 1000);
        assert_eq!(r[1].2, 2000);
        // A fast scroll: 120 px in one step, same size and column.
        let fast = (Rect::new(100, -32, 200, 20), Category::Email);
        assert_eq!(t.update(&[fast, b], 2100)[0].2, 1000);
        // Something else of that size somewhere else: new.
        let elsewhere = (Rect::new(700, 400, 200, 20), Category::Email);
        assert_eq!(t.update(&[elsewhere], 2200)[0].2, 2200);
        // Same place, other kind: that's new.
        let other = (Rect::new(100, 88, 200, 20), Category::Password);
        assert_eq!(t.update(&[other], 3000)[0].2, 3000);
        t.reset();
        assert_eq!(t.update(&[other], 4000)[0].2, 4000);
    }

    #[test]
    fn ink_contrasts_with_the_tag() {
        assert_eq!(contrast_ink(rgb(0x56, 0xB4, 0xE9)), INK_DARK);
        assert_eq!(contrast_ink(rgb(0xF0, 0xE4, 0x42)), INK_DARK);
        assert_eq!(contrast_ink(rgb(0x00, 0x72, 0xB2)), INK_LIGHT);
        assert_eq!(contrast_ink(rgb(0x1E, 0x1F, 0x22)), INK_LIGHT);
    }
}
