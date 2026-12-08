//! Pure parameters for the GPU compositor, labels and highlight outlines.

use veil_core::compose::{DRAW_ORDER, Palette, palette};
use veil_core::config::{ColorScheme, HideStyle, StyleConfig};
use veil_core::{Category, Rect};

use crate::temporal::Cover;

/// Linear 0..1 RGBA.
pub type Rgba = [f32; 4];

/// "#rrggbb" -> RGBA (alpha 1). Falls back to Discord-dark grey.
pub fn parse_hex_color(s: &str) -> Rgba {
    let fallback = [30.0 / 255.0, 31.0 / 255.0, 34.0 / 255.0, 1.0];
    let s = s.trim();
    if s.len() != 7 || !s.starts_with('#') {
        return fallback;
    }
    let ch = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
    match (ch(1), ch(3), ch(5)) {
        (Some(r), Some(g), Some(b)) => [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0],
        _ => fallback,
    }
}

/// How one cover is drawn on the GPU.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CoverStyle {
    /// Box-downsample by `4 * stage2`, blur the tiny image (`sigma` in
    /// downsampled pixels), upsample bilinearly.
    Blur {
        stage2: u32,
        sigma: f32,
    },
    /// `veil_core::compose::pixel`: blocks as tall as a line, mixed, a dead
    /// zone, keyed levels and texture. `strength` sets the block width.
    Pixelate {
        strength: u8,
    },
    Solid(Rgba),
}

impl CoverStyle {
    /// The hide style this draws.
    pub fn kind(&self) -> HideStyle {
        match self {
            CoverStyle::Blur { .. } => HideStyle::Blur,
            CoverStyle::Pixelate { .. } => HideStyle::Pixelate,
            CoverStyle::Solid(_) => HideStyle::Solid,
        }
    }
}

/// Downsample factor for blur. Even strength 1 throws away 63 of every 64
/// samples before blurring, so text can't be recovered by deconvolution.
pub fn blur_factor(strength: u8) -> u32 {
    match strength.clamp(1, 5) {
        1 => 8,
        2 => 12,
        3 => 16,
        4 => 24,
        _ => 32,
    }
}

/// How covers of `kind` are drawn, with `block` as the solid colour.
pub fn cover_style(style: &StyleConfig, kind: HideStyle, block: Rgba) -> CoverStyle {
    let strength = style.blur_strength.clamp(1, 5);
    match kind {
        HideStyle::Blur => {
            let f = blur_factor(strength);
            CoverStyle::Blur {
                stage2: f / 4,
                sigma: 1.0 + 0.25 * strength as f32,
            }
        }
        HideStyle::Pixelate => CoverStyle::Pixelate { strength },
        HideStyle::Solid => CoverStyle::Solid(block),
    }
}

/// BGRA bytes -> linear 0..1 RGBA.
pub fn rgba_of(bgra: [u8; 4]) -> Rgba {
    [
        bgra[2] as f32 / 255.0,
        bgra[1] as f32 / 255.0,
        bgra[0] as f32 / 255.0,
        bgra[3] as f32 / 255.0,
    ]
}

/// Everything the compositor needs from the style settings: the cover
/// style of each type and the colours of labels.
#[derive(Debug, Clone, PartialEq)]
pub struct CoverStyles {
    default: CoverStyle,
    by_type: Vec<(Category, CoverStyle)>,
    pub palette: Palette,
}

impl CoverStyles {
    pub fn new(style: &StyleConfig, scheme: ColorScheme) -> Self {
        let palette = palette(style, scheme);
        let block = rgba_of(palette.block);
        Self {
            default: cover_style(style, style.kind, block),
            by_type: style
                .by_type
                .iter()
                .map(|(c, k)| (*c, cover_style(style, *k, block)))
                .collect(),
            palette,
        }
    }

    /// How covers of this type are drawn.
    pub fn get(&self, category: Category) -> CoverStyle {
        self.by_type
            .iter()
            .find(|(c, _)| *c == category)
            .map_or(self.default, |(_, s)| *s)
    }
}

/// `covers` with their styles in drawing order ([`DRAW_ORDER`]: blur, then
/// pixelate, then solid), each style's covers in the order given. Every
/// cover samples the captured frame, so where covers overlap the one drawn
/// last shows: the strongest style wins, as in the CPU reference.
pub fn in_draw_order<'a>(
    covers: &'a [Cover],
    styles: &'a CoverStyles,
) -> impl Iterator<Item = (&'a Cover, CoverStyle)> + 'a {
    DRAW_ORDER.into_iter().flat_map(move |kind| {
        covers.iter().filter_map(move |c| {
            let s = styles.get(c.category);
            (s.kind() == kind).then_some((c, s))
        })
    })
}

/// Size of the downsampled image for a `w x h` rect.
pub fn downsampled_size(w: u32, h: u32, factor: u32) -> (u32, u32) {
    let f = factor.max(1);
    (w.div_ceil(f).max(1), h.div_ceil(f).max(1))
}

/// Label font size (px) for a source of height `source_h`.
pub fn label_font_px(source_h: u32) -> f32 {
    (source_h as f32 / 1080.0 * 13.0).clamp(11.0, 26.0)
}

/// Pill padding (px) around label text, horizontal and vertical.
pub fn label_padding(font_px: f32) -> (f32, f32) {
    (font_px * 0.75, font_px * 0.35)
}

/// Where to draw a label pill of `text_w x text_h` (plus padding) centered in
/// `rect`, or `None` if it doesn't fit with a small margin.
pub fn fit_pill(rect: &Rect, text_w: f32, text_h: f32, font_px: f32) -> Option<[f32; 4]> {
    let (px, py) = label_padding(font_px);
    let w = text_w + 2.0 * px;
    let h = text_h + 2.0 * py;
    let margin = 4.0;
    if w + 2.0 * margin > rect.w as f32 || h + 2.0 * margin > rect.h as f32 {
        return None;
    }
    let x = rect.x as f32 + (rect.w as f32 - w) / 2.0;
    let y = rect.y as f32 + (rect.h as f32 - h) / 2.0;
    Some([x, y, x + w, y + h])
}

pub fn pills_overlap(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// The overlay's original fixed look (sky-blue outline, dashed orange for
/// "checking"). The overlay now draws the user's `viewer.overlay` look with
/// `highlight_style` + `win::highlight_paint`; these stay for reference.
pub const HIGHLIGHT_HIDDEN: Rgba = [86.0 / 255.0, 180.0 / 255.0, 233.0 / 255.0, 0.9];
pub const HIGHLIGHT_UNVERIFIED: Rgba = [230.0 / 255.0, 159.0 / 255.0, 0.0, 0.9];
pub const HIGHLIGHT_STROKE_PX: f32 = 2.0;
pub const HIGHLIGHT_RADIUS_PX: f32 = 6.0;

/// Is this category drawn with the "unverified" highlight style?
pub fn is_unverified_style(c: Category) -> bool {
    c == Category::Unverified
}

/// Does a cover of this category get the "Hidden by Veil" label on stream?
/// The Spotlight curtain doesn't: it isn't one hidden thing, and its pieces
/// would only scatter pills around the spotlit window.
pub fn has_stream_label(c: Category) -> bool {
    c != Category::Spotlight
}

/// Does the highlight overlay outline it on the user's own screen? Not the
/// Spotlight curtain: an outline round everything else would only be noise.
pub fn has_highlight(c: Category) -> bool {
    c != Category::Spotlight
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spotlight_curtain_has_no_label_or_highlight() {
        assert!(!has_stream_label(Category::Spotlight));
        assert!(!has_highlight(Category::Spotlight));
        for &c in Category::ALL.iter().filter(|c| **c != Category::Spotlight) {
            assert!(has_stream_label(c) && has_highlight(c), "{c:?}");
        }
    }

    #[test]
    fn colors_parse_with_fallback() {
        assert_eq!(parse_hex_color("#ff0080"), [1.0, 0.0, 128.0 / 255.0, 1.0]);
        let fb = parse_hex_color("nope");
        assert_eq!(fb, parse_hex_color("#zzzzzz"));
        assert_eq!(fb[3], 1.0);
    }

    #[test]
    fn blur_is_always_heavily_downsampled() {
        for s in 0..=9u8 {
            let f = blur_factor(s);
            assert!(f >= 8, "strength {s} factor {f}");
            assert_eq!(f % 4, 0);
        }
        let style = StyleConfig::default();
        match CoverStyles::new(&style, ColorScheme::Dark).get(Category::Email) {
            CoverStyle::Blur { stage2, .. } => assert!(stage2 >= 2),
            other => panic!("default style should blur, got {other:?}"),
        }
    }

    #[test]
    fn covers_are_drawn_weakest_first() {
        let mut style = StyleConfig {
            kind: HideStyle::Blur,
            ..StyleConfig::default()
        };
        style.by_type.insert(Category::Password, HideStyle::Solid);
        style
            .by_type
            .insert(Category::PaymentCard, HideStyle::Pixelate);
        let styles = CoverStyles::new(&style, ColorScheme::Dark);
        let cover = |y: i32, category| Cover {
            rect: Rect::new(0, y, 10, 10),
            category,
        };
        // Sorted by position, as the temporal model hands them over.
        let covers = [
            cover(0, Category::PaymentCard),
            cover(1, Category::Password),
            cover(2, Category::Email),
            cover(3, Category::Unverified),
            cover(4, Category::PaymentCard),
        ];
        let order: Vec<(i32, HideStyle)> = in_draw_order(&covers, &styles)
            .map(|(c, s)| (c.rect.y, s.kind()))
            .collect();
        assert_eq!(
            order,
            [
                (2, HideStyle::Blur),
                (3, HideStyle::Blur),
                (0, HideStyle::Pixelate),
                (4, HideStyle::Pixelate),
                (1, HideStyle::Solid),
            ]
        );
    }

    #[test]
    fn styles_per_type_and_theme_colours() {
        let mut style = StyleConfig {
            kind: HideStyle::Blur,
            color: "#ff0000".into(),
            ..StyleConfig::default()
        };
        style.by_type.insert(Category::Password, HideStyle::Solid);
        style.by_type.insert(Category::Email, HideStyle::Pixelate);
        let s = CoverStyles::new(&style, ColorScheme::Light);
        assert_eq!(
            s.get(Category::Password),
            CoverStyle::Solid([1.0, 0.0, 0.0, 1.0])
        );
        assert_eq!(s.get(Category::Email), CoverStyle::Pixelate { strength: 3 });
        assert!(matches!(s.get(Category::Phone), CoverStyle::Blur { .. }));
        // The theme only counts when matching it is on.
        assert_eq!(s.palette, palette(&style, ColorScheme::Dark));
        style.match_theme = true;
        let s = CoverStyles::new(&style, ColorScheme::Light);
        assert_eq!(s.palette, veil_core::compose::LIGHT);
        assert_eq!(
            s.get(Category::Password),
            CoverStyle::Solid(rgba_of(veil_core::compose::LIGHT.block))
        );
    }

    #[test]
    fn downsampled_size_never_zero() {
        assert_eq!(downsampled_size(1, 1, 32), (1, 1));
        assert_eq!(downsampled_size(100, 33, 16), (7, 3));
    }

    #[test]
    fn pills_fit_or_skip() {
        let r = Rect::new(0, 0, 300, 40);
        let p = fit_pill(&r, 150.0, 16.0, 13.0).unwrap();
        assert!(p[0] >= 0.0 && p[2] <= 300.0 && p[1] >= 0.0 && p[3] <= 40.0);
        assert!((p[0] + p[2] - 300.0).abs() < 0.01, "centered");
        assert!(fit_pill(&Rect::new(0, 0, 100, 40), 150.0, 16.0, 13.0).is_none());
        assert!(fit_pill(&Rect::new(0, 0, 300, 20), 150.0, 16.0, 13.0).is_none());
        assert!(pills_overlap(
            &[0.0, 0.0, 10.0, 10.0],
            &[5.0, 5.0, 15.0, 15.0]
        ));
        assert!(!pills_overlap(
            &[0.0, 0.0, 10.0, 10.0],
            &[10.0, 0.0, 15.0, 10.0]
        ));
    }

    #[test]
    fn font_scales_with_source() {
        assert_eq!(label_font_px(1080), 13.0);
        assert!(label_font_px(2160) > label_font_px(1440));
        assert_eq!(label_font_px(100), 11.0);
    }
}
