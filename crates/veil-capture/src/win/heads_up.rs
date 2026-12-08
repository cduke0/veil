//! The heads-up note window, owned by the UI thread (see `crate::heads_up`
//! for what it is and the pure parts: placement, size, fades).
//!
//! One window, made once with the others and reused for every note:
//! layered (per-pixel alpha through `UpdateLayeredWindow`), click-through,
//! topmost, tool window, never activated, and `WDA_EXCLUDEFROMCAPTURE`
//! before it is ever shown. If exclusion fails the window is destroyed and
//! notes are simply never shown. The card is painted once per note with
//! Direct2D into a small bitmap; fades only change the window's constant
//! alpha and position.

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1Factory, ID2D1RenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteTextLayout,
};
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::UI::Shell::{
    QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, HWND_TOPMOST, KillTimer, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SetTimer, SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow,
};
use windows::core::{HSTRING, w};

use veil_core::Rect;

use super::highlight_paint::find_family;
use super::monitors;
use super::ui::LayerSurface;
use crate::heads_up::{GAP, HeadsUp, ICON_BOX, PAD_X, SHADOW, Timeline, place, window_size};

/// The window's animation timer id.
pub const NOTE_TIMER: usize = 7;
/// Timer period while fading (ms).
const FRAME_MS: u32 = 16;

const TITLE_PX: f32 = 14.0;
const DETAIL_PX: f32 = 12.0;
const RADIUS: f32 = 10.0;
/// Card, border, text and accent colours (straight alpha).
const CARD: [f32; 4] = [0.125, 0.129, 0.141, 0.97];
const BORDER: [f32; 4] = [1.0, 1.0, 1.0, 0.10];
const TITLE: [f32; 4] = [1.0, 1.0, 1.0, 0.94];
const DETAIL: [f32; 4] = [1.0, 1.0, 1.0, 0.66];
const ACCENT: [f32; 4] = [0.604, 0.565, 1.0, 1.0];
const ACCENT_SOFT: [f32; 4] = [0.518, 0.471, 1.0, 0.18];

fn color(c: [f32; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c[0],
        g: c[1],
        b: c[2],
        a: c[3],
    }
}

/// Is an exclusive full-screen game (Direct3D) or presentation mode
/// running? A topmost window could get in its way, so notes are held back.
/// Not "busy" (`QUNS_BUSY`): Windows also says that for any window covering
/// a whole monitor, such as Discord maximized on a monitor without a
/// taskbar, which is exactly when a streamer wants to know.
pub(super) fn quiet_time() -> bool {
    match unsafe { SHQueryUserNotificationState() } {
        Ok(s) => s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE,
        Err(_) => false,
    }
}

/// Text for one note, laid out.
pub struct NoteText {
    title: IDWriteTextLayout,
    detail: IDWriteTextLayout,
    title_h: f32,
    detail_h: f32,
    /// Width of the wider line.
    width: f32,
}

/// DirectWrite for notes.
pub struct NoteFonts {
    dwrite: IDWriteFactory,
    family: HSTRING,
}

impl NoteFonts {
    pub fn new() -> Option<Self> {
        let dwrite: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.ok()?;
        let family = find_family(
            &dwrite,
            &[w!("Segoe UI Variable Text"), w!("Segoe UI Variable")],
        )
        .unwrap_or_else(|| HSTRING::from("Segoe UI"));
        Some(Self { dwrite, family })
    }

    fn line(
        &self,
        text: &str,
        px: f32,
        weight: DWRITE_FONT_WEIGHT,
    ) -> Option<(IDWriteTextLayout, f32, f32)> {
        let format = unsafe {
            self.dwrite.CreateTextFormat(
                &self.family,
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
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let layout = unsafe {
            self.dwrite
                .CreateTextLayout(&wide, &format, 10_000.0, 1_000.0)
        }
        .ok()?;
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut m) }.ok()?;
        Some((layout, m.width, m.height))
    }

    /// Lay out a note's two lines at `scale`.
    pub fn layout(&self, note: &HeadsUp, scale: f32) -> Option<NoteText> {
        let (title, tw, th) =
            self.line(note.title, TITLE_PX * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let (detail, dw, dh) =
            self.line(note.detail, DETAIL_PX * scale, DWRITE_FONT_WEIGHT_NORMAL)?;
        Some(NoteText {
            title,
            detail,
            title_h: th,
            detail_h: dh,
            width: tw.max(dw),
        })
    }
}

impl NoteText {
    pub fn width(&self) -> f32 {
        self.width
    }
}

/// Paint the card (shadow, card, shield badge, two lines) filling a target
/// `size` px big (with shadow room), at `scale`. Between BeginDraw/EndDraw,
/// on a cleared transparent target.
pub fn paint_note(rt: &ID2D1RenderTarget, text: &NoteText, size: (i32, i32), scale: f32) {
    let s = scale.max(0.5);
    let shadow = SHADOW * s;
    let card = D2D_RECT_F {
        left: shadow,
        top: shadow,
        right: size.0 as f32 - shadow,
        bottom: size.1 as f32 - shadow,
    };
    let radius = RADIUS * s;
    let Ok(brush) = (unsafe { rt.CreateSolidColorBrush(&color(CARD), None) }) else {
        return;
    };
    unsafe {
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        // Soft shadow: rings fading out around the card.
        let rings = 6;
        for i in (1..=rings).rev() {
            let grow = shadow * i as f32 / rings as f32;
            let a = 0.05 * (1.0 - (i - 1) as f32 / rings as f32);
            brush.SetColor(&color([0.0, 0.0, 0.0, a]));
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: card.left - grow,
                        top: card.top - grow + 2.0 * s,
                        right: card.right + grow,
                        bottom: card.bottom + grow + 2.0 * s,
                    },
                    radiusX: radius + grow,
                    radiusY: radius + grow,
                },
                &brush,
            );
        }
        let rr = D2D1_ROUNDED_RECT {
            rect: card,
            radiusX: radius,
            radiusY: radius,
        };
        brush.SetColor(&color(CARD));
        rt.FillRoundedRectangle(&rr, &brush);
        brush.SetColor(&color(BORDER));
        let half = 0.5;
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: card.left + half,
                    top: card.top + half,
                    right: card.right - half,
                    bottom: card.bottom - half,
                },
                radiusX: radius - half,
                radiusY: radius - half,
            },
            &brush,
            1.0,
            None,
        );

        // Badge: a soft accent disc with a shield.
        let box_px = ICON_BOX * s;
        let cx = card.left + PAD_X * s + box_px / 2.0;
        let cy = (card.top + card.bottom) / 2.0;
        brush.SetColor(&color(ACCENT_SOFT));
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: Vector2 { x: cx, y: cy },
                radiusX: box_px / 2.0,
                radiusY: box_px / 2.0,
            },
            &brush,
        );
        // Geometry must come from the target's own factory.
        if let Ok(factory) = rt.GetFactory()
            && let Ok(path) = factory.CreatePathGeometry()
            && let Ok(sink) = path.Open()
        {
            // A 16x18 shield centred on the disc.
            let u = s;
            let p = |x: f32, y: f32| Vector2 {
                x: cx + (x - 8.0) * u,
                y: cy + (y - 9.0) * u,
            };
            sink.BeginFigure(p(8.0, 0.0), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(&[p(16.0, 3.0), p(16.0, 8.5)]);
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: p(16.0, 13.0),
                point2: p(12.5, 16.5),
                point3: p(8.0, 18.0),
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: p(3.5, 16.5),
                point2: p(0.0, 13.0),
                point3: p(0.0, 8.5),
            });
            sink.AddLines(&[p(0.0, 3.0)]);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                brush.SetColor(&color(ACCENT));
                rt.FillGeometry(&path, &brush, None);
            }
        }

        // Two lines, vertically centred together.
        let x = card.left + (PAD_X + ICON_BOX + GAP) * s;
        let gap = 2.0 * s;
        let total = text.title_h + gap + text.detail_h;
        let top = cy - total / 2.0;
        brush.SetColor(&color(TITLE));
        rt.DrawTextLayout(
            Vector2 { x, y: top },
            &text.title,
            &brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
        );
        brush.SetColor(&color(DETAIL));
        rt.DrawTextLayout(
            Vector2 {
                x,
                y: top + text.title_h + gap,
            },
            &text.detail,
            &brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
        );
    }
}

struct Showing {
    timeline: Timeline,
    /// Resting place (desktop pixels) and scale.
    rect: Rect,
    scale: f32,
}

/// The note window and what it shows.
pub struct NoteWindow {
    hwnd: HWND,
    fonts: Option<NoteFonts>,
    surface: Option<LayerSurface>,
    showing: Option<Showing>,
}

impl NoteWindow {
    /// Take over a freshly made window. `None` (and the window destroyed)
    /// when it can't be excluded from capture.
    pub fn new(hwnd: HWND, excluded: bool) -> Option<Self> {
        if !excluded {
            tracing::warn!("heads-up notes can't be excluded from capture; they stay off");
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return None;
        }
        Some(Self {
            hwnd,
            fonts: None,
            surface: None,
            showing: None,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Show `note` (replacing one that is up). Returns whether it's showing.
    pub fn show(&mut self, note: &HeadsUp, factory: &ID2D1Factory, reduce: bool, now: u64) -> bool {
        if quiet_time() {
            tracing::debug!("heads-up note held back: exclusive full-screen app or presentation");
            return false;
        }
        if self.fonts.is_none() {
            self.fonts = NoteFonts::new();
        }
        let Some(fonts) = &self.fonts else {
            return false;
        };
        let mon = note
            .near
            .and_then(|r| monitors::monitor_for_rect(&r))
            .or_else(monitors::primary);
        let Some(mon) = mon else {
            return false;
        };
        let scale = monitors::scale(mon.handle);
        let work = monitors::work_area(mon.handle).unwrap_or(mon.rect);
        let Some(text) = fonts.layout(note, scale) else {
            return false;
        };
        let size = window_size(text.width(), scale);
        let rect = place(&work, size, scale);
        if self
            .surface
            .as_ref()
            .is_none_or(|s| s.size() != (rect.w, rect.h))
        {
            self.surface = LayerSurface::new(factory, rect.w, rect.h);
        }
        let Some(surface) = &self.surface else {
            return false;
        };
        unsafe {
            surface.rt.BeginDraw();
            surface.rt.Clear(Some(&D2D1_COLOR_F::default()));
            paint_note(&surface.rt, &text, (rect.w, rect.h), scale);
            if surface.rt.EndDraw(None, None).is_err() {
                return false;
            }
        }
        let timeline = match &mut self.showing {
            Some(s) => {
                let mut t = s.timeline;
                t.renew(now);
                t
            }
            None => Timeline::new(now, reduce),
        };
        self.showing = Some(Showing {
            timeline,
            rect,
            scale,
        });
        self.present(now);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        self.arm(now);
        true
    }

    /// Timer tick: fade, or hide when done. Returns true when the note just
    /// went away.
    pub fn tick(&mut self, now: u64) -> bool {
        let Some(s) = &self.showing else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), NOTE_TIMER);
            }
            return false;
        };
        if s.timeline.done(now) {
            self.hide();
            return true;
        }
        self.present(now);
        self.arm(now);
        false
    }

    /// Take the note down at once.
    pub fn hide(&mut self) {
        self.showing = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), NOTE_TIMER);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn arm(&self, now: u64) {
        let Some(s) = &self.showing else { return };
        let ms = if s.timeline.animating(now) {
            FRAME_MS
        } else {
            (s.timeline.next_change(now).saturating_sub(now)).clamp(1, 60_000) as u32
        };
        unsafe {
            SetTimer(Some(self.hwnd), NOTE_TIMER, ms, None);
        }
    }

    /// Push the bitmap to the window at the current alpha and position.
    fn present(&self, now: u64) {
        let (Some(s), Some(surface)) = (&self.showing, &self.surface) else {
            return;
        };
        let alpha = (s.timeline.alpha(now) * 255.0).round().clamp(0.0, 255.0) as u8;
        let rise = (s.timeline.rise(now) * s.scale).round() as i32;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&POINT {
                    x: s.rect.x,
                    y: s.rect.y + rise,
                }),
                Some(&SIZE {
                    cx: s.rect.w,
                    cy: s.rect.h,
                }),
                Some(surface.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    pub fn destroy(&mut self) {
        self.hide();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
