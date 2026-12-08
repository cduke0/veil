//! The highlight overlay (F7): outlines on the user's own screen around what
//! the stream hides. Never captured (`WDA_EXCLUDEFROMCAPTURE`), click-through.
//!
//! The UI thread owns the windows (one per monitor, no redirection bitmap,
//! layered + transparent so clicks go through). The compose thread draws them
//! with DirectComposition on its own GPU device: each window shows a virtual
//! surface, and a redraw only touches the areas around old and new
//! highlights (one update per cluster of them), so following moving content
//! every display frame costs a few small GPU fills instead of a
//! monitor-sized `UpdateLayeredWindow` on the CPU. Surface memory outside
//! what's drawn is given back now and then, not every frame.
//!
//! What a highlight looks like is [`HighlightPainter::draw_highlights_sized`]
//! (`win::highlight_paint`), called once per surface per redraw. Where one of
//! Veil's own windows is what the user sees ([`OverlayRenderer::set_clip`],
//! see `overlay_clip`), the drawing is cleared again: boxes are clipped
//! there, the rest of them still shows.

use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{D2D1_ANTIALIAS_MODE_ALIASED, ID2D1DeviceContext};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice2, IDCompositionDesktopDevice, IDCompositionTarget,
    IDCompositionVirtualSurface, IDCompositionVisual2,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsWindowVisible};

use veil_core::Rect;

use super::device::{Gpu, dev_err};
use super::highlight_paint::{HighlightPainter, clear_areas};
use super::shared::Highlight;
use super::util::hwnd;
use crate::CaptureError;
use crate::highlight_style::OverlayLook;
use crate::overlay_clip::on_surface;

/// Separate updates per surface and redraw; more clusters than this are
/// drawn as one.
const MAX_UPDATES: usize = 8;

/// Give unused surface memory back at most this often (ms).
const TRIM_EVERY_MS: u64 = 1_000;

/// Merge overlapping rects into their unions; past `max` of them, one union.
fn clusters(mut rects: Vec<Rect>, max: usize) -> Vec<Rect> {
    let mut merged = true;
    while merged {
        merged = false;
        'outer: for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                if rects[i].intersects(&rects[j]) {
                    let b = rects.swap_remove(j);
                    rects[i] = rects[i].union(&b);
                    merged = true;
                    break 'outer;
                }
            }
        }
    }
    if rects.len() > max {
        rects = rects
            .into_iter()
            .reduce(|a, b| a.union(&b))
            .into_iter()
            .collect();
    }
    rects
}

/// Where a window is on screen right now (DWM's visible bounds, which are
/// physical pixels whatever the calling thread's DPI awareness), or `None`
/// when it's gone, hidden, minimized or cloaked (another virtual desktop).
/// A few cheap calls; used for the handful of windows in Veil's stack before
/// overlay redraws.
pub fn visible_bounds(h: u64) -> Option<Rect> {
    let w = hwnd(h);
    unsafe {
        // False for a window that's gone, too.
        if !IsWindowVisible(w).as_bool() || IsIconic(w).as_bool() {
            return None;
        }
        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            w,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return None;
        }
        let mut r = RECT::default();
        let dwm = DwmGetWindowAttribute(
            w,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        );
        // Without DWM's answer: the window rect (the compose thread is
        // per-monitor DPI aware, so it's physical pixels too).
        if dwm.is_err() && GetWindowRect(w, &mut r).is_err() {
            return None;
        }
        let rect = Rect::from_ltrb(r.left, r.top, r.right, r.bottom);
        (!rect.is_empty()).then_some(rect)
    }
}

/// One monitor's overlay window as the compositor sees it.
struct Surface {
    rect: Rect,
    scale: f32,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual2,
    surface: IDCompositionVirtualSurface,
    /// Areas (surface pixels) that hold something right now.
    drawn: Vec<Rect>,
    /// Surface memory outside `drawn` may still be allocated.
    untrimmed: bool,
}

/// Draws the overlay windows. Lives on the compose thread.
pub struct OverlayRenderer {
    device: IDCompositionDesktopDevice,
    surfaces: Vec<Surface>,
    windows: Vec<(u64, Rect, f32)>,
    painter: HighlightPainter,
    /// What was drawn last (desktop pixels); `None` forces a redraw.
    drawn: Option<Vec<Highlight>>,
    /// Where Veil's own windows are what the user sees (desktop pixels):
    /// nothing is drawn there. And what the last drawing used.
    clip: Vec<Rect>,
    clip_drawn: Vec<Rect>,
    animating_until: Option<u64>,
    trimmed_at: u64,
    /// Redraws so far (stats and tests).
    pub frames: u64,
}

fn win_rect(r: &Rect) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

impl OverlayRenderer {
    pub fn new(gpu: &Gpu) -> Result<Self, CaptureError> {
        let device: IDCompositionDesktopDevice =
            unsafe { DCompositionCreateDevice2(&gpu.d2d_device) }
                .map_err(|e| dev_err("DCompositionCreateDevice2", e))?;
        Ok(Self {
            device,
            surfaces: Vec::new(),
            windows: Vec::new(),
            painter: HighlightPainter::default(),
            drawn: None,
            clip: Vec::new(),
            clip_drawn: Vec::new(),
            animating_until: None,
            trimmed_at: 0,
            frames: 0,
        })
    }

    /// Use these overlay windows (hwnd, desktop rect, DPI scale), made by
    /// the UI thread.
    pub fn set_windows(&mut self, windows: &[(u64, Rect, f32)]) -> Result<(), CaptureError> {
        if windows == self.windows.as_slice() {
            return Ok(());
        }
        // Same windows, new scale: keep the surfaces.
        let same = windows.len() == self.windows.len()
            && windows
                .iter()
                .zip(&self.windows)
                .all(|(a, b)| (a.0, a.1) == (b.0, b.1));
        self.windows = windows.to_vec();
        self.drawn = None;
        if same {
            for (s, w) in self.surfaces.iter_mut().zip(windows) {
                s.scale = w.2;
            }
            return Ok(());
        }
        self.surfaces.clear();
        for &(h, rect, scale) in windows {
            if rect.is_empty() {
                continue;
            }
            let hwnd = HWND(h as usize as *mut _);
            let target = unsafe { self.device.CreateTargetForHwnd(hwnd, true) }
                .map_err(|e| dev_err("CreateTargetForHwnd", e))?;
            let visual =
                unsafe { self.device.CreateVisual() }.map_err(|e| dev_err("CreateVisual", e))?;
            let surface = unsafe {
                self.device.CreateVirtualSurface(
                    rect.w as u32,
                    rect.h as u32,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_ALPHA_MODE_PREMULTIPLIED,
                )
            }
            .map_err(|e| dev_err("CreateVirtualSurface", e))?;
            unsafe {
                visual
                    .SetContent(&surface)
                    .map_err(|e| dev_err("SetContent", e))?;
                target.SetRoot(&visual).map_err(|e| dev_err("SetRoot", e))?;
            }
            self.surfaces.push(Surface {
                rect,
                scale,
                _target: target,
                _visual: visual,
                surface,
                drawn: Vec::new(),
                untrimmed: false,
            });
        }
        unsafe { self.device.Commit() }.map_err(|e| dev_err("Commit", e))?;
        Ok(())
    }

    /// Switch looks; the next [`Self::render`] repaints everything.
    pub fn set_look(&mut self, look: OverlayLook) {
        if self.painter.set_look(look) {
            self.drawn = None;
        }
    }

    /// The overlay was hidden: whatever shows next is new (entrance
    /// animations play again).
    pub fn reset_animations(&mut self) {
        self.painter.reset_animations();
    }

    /// Keep the overlay off these areas (desktop pixels): where one of
    /// Veil's own windows is what the user sees. Applies at the next
    /// [`Self::render`].
    pub fn set_clip(&mut self, areas: &[Rect]) {
        if self.clip != areas {
            self.clip = areas.to_vec();
        }
    }

    /// Does `highlights` need drawing (changed, an animation runs, or Veil's
    /// windows moved while something is drawn)?
    pub fn needs(&self, highlights: &[Highlight], now_ms: u64) -> bool {
        self.drawn.as_deref() != Some(highlights)
            || self.animating_until.is_some_and(|t| now_ms <= t)
            || (self.clip != self.clip_drawn && !highlights.is_empty())
    }

    /// Is any highlight on screen right now?
    pub fn has_drawn(&self) -> bool {
        self.drawn.as_ref().is_some_and(|d| !d.is_empty())
    }

    /// Until when an entrance animation wants a redraw every frame.
    pub fn animating_until(&self) -> Option<u64> {
        self.animating_until
    }

    /// Draw `highlights` (desktop pixels) on every overlay window.
    pub fn render(&mut self, highlights: &[Highlight], now_ms: u64) -> Result<(), CaptureError> {
        let mut until: Option<u64> = None;
        let full = self.drawn.is_none();
        let trim = now_ms.saturating_sub(self.trimmed_at) >= TRIM_EVERY_MS;
        let reach_px = self.painter.reach_px();
        for s in &mut self.surfaces {
            let bounds = Rect::new(0, 0, s.rect.w, s.rect.h);
            let keep_off = on_surface(&self.clip, &s.rect);
            let reach = (reach_px * s.scale.max(0.5)).ceil() as i32;
            let now: Vec<Rect> = highlights
                .iter()
                .map(|h| {
                    h.rect
                        .inflate(reach)
                        .offset(-s.rect.x, -s.rect.y)
                        .intersect(&bounds)
                })
                .filter(|r| !r.is_empty())
                .collect();
            let updates = if full && !now.is_empty() {
                vec![bounds]
            } else {
                clusters(now.iter().chain(&s.drawn).copied().collect(), MAX_UPDATES)
            };
            for dirty in updates {
                let mut offset = POINT::default();
                let dc: ID2D1DeviceContext =
                    unsafe { s.surface.BeginDraw(Some(&win_rect(&dirty)), &mut offset) }
                        .map_err(|e| dev_err("overlay BeginDraw", e))?;
                unsafe {
                    // Draw in surface pixels; the update area sits at `offset`.
                    dc.SetTransform(&Matrix3x2::translation(
                        (offset.x - dirty.x) as f32,
                        (offset.y - dirty.y) as f32,
                    ));
                    let clip = D2D_RECT_F {
                        left: dirty.x as f32,
                        top: dirty.y as f32,
                        right: dirty.right() as f32,
                        bottom: dirty.bottom() as f32,
                    };
                    dc.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
                    dc.Clear(Some(&D2D1_COLOR_F::default()));
                }
                let t = self.painter.draw_highlights_sized(
                    &dc,
                    highlights,
                    (s.rect.x, s.rect.y),
                    (s.rect.w as f32, s.rect.h as f32),
                    s.scale,
                    now_ms,
                );
                until = until.max(t);
                clear_areas(&dc, &keep_off, &dirty);
                unsafe {
                    dc.PopAxisAlignedClip();
                    dc.SetTransform(&Matrix3x2::identity());
                    s.surface
                        .EndDraw()
                        .map_err(|e| dev_err("overlay EndDraw", e))?;
                }
                s.untrimmed = true;
            }
            // Release memory outside what's drawn now: when nothing is left,
            // and otherwise once in a while (allocating it again every frame
            // while things move costs more than keeping it).
            if s.untrimmed && (now.is_empty() || trim) {
                let keep: Vec<RECT> = now.iter().map(win_rect).collect();
                let _ = unsafe { s.surface.Trim(Some(&keep)) };
                s.untrimmed = false;
            }
            s.drawn = now;
        }
        if trim {
            self.trimmed_at = now_ms;
        }
        unsafe { self.device.Commit() }.map_err(|e| dev_err("overlay Commit", e))?;
        self.drawn = Some(highlights.to_vec());
        self.clip_drawn.clone_from(&self.clip);
        self.animating_until = until;
        self.frames += 1;
        Ok(())
    }
}

impl Drop for OverlayRenderer {
    fn drop(&mut self) {
        // Leave nothing behind on the windows.
        for s in &self.surfaces {
            unsafe {
                let _ = s.surface.Trim(Some(&[]));
            }
        }
        let _ = unsafe { self.device.Commit() };
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{COLORREF, POINT, SIZE};
    use windows::Win32::Graphics::Direct2D::{
        D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory,
    };
    use windows::Win32::Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, GetDC, GetPixel, ReleaseDC,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, LWA_ALPHA, MSG, PM_REMOVE, PeekMessageW,
        SW_SHOWNOACTIVATE, SetLayeredWindowAttributes, SetWindowDisplayAffinity, ShowWindow,
        TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WINDOW_EX_STYLE,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WindowFromPoint,
    };
    use windows::core::w;

    use super::super::monitors::{self, set_thread_per_monitor_v2};
    use super::super::ui::LayerSurface;
    use super::super::util::hwnd_u64;
    use super::*;
    use veil_core::Category;

    fn pump(ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn window(r: Rect, ex: WINDOW_EX_STYLE) -> HWND {
        let h = unsafe {
            CreateWindowExW(
                ex | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("Veil overlay test"),
                WS_POPUP,
                r.x,
                r.y,
                r.w,
                r.h,
                None,
                None,
                None,
                None,
            )
        }
        .expect("window");
        unsafe {
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        h
    }

    fn screen(x: i32, y: i32) -> [i32; 3] {
        unsafe {
            let dc = GetDC(None);
            let c = GetPixel(dc, x, y).0;
            ReleaseDC(None, dc);
            [
                (c & 0xFF) as i32,
                ((c >> 8) & 0xFF) as i32,
                ((c >> 16) & 0xFF) as i32,
            ]
        }
    }

    /// A column of screen pixels across a highlight's top edge.
    fn column(x: i32, y: i32) -> Vec<[i32; 3]> {
        (y - 12..y + 6).map(|y| screen(x, y)).collect()
    }

    fn differs(a: &[[i32; 3]], b: &[[i32; 3]]) -> bool {
        a.iter()
            .zip(b)
            .any(|(p, q)| p.iter().zip(q).any(|(u, v)| (u - v).abs() > 30))
    }

    fn highlights(mon: Rect, n: i32, step: i32) -> Vec<Highlight> {
        (0..n)
            .map(|i| Highlight {
                rect: Rect::new(
                    mon.x + 100 + (i % 4) * 300,
                    mon.y + 120 + (i / 4) * 90 + step,
                    220,
                    28,
                ),
                unverified: i % 5 == 0,
                category: if i % 5 == 0 {
                    Category::Unverified
                } else {
                    Category::Email
                },
            })
            .collect()
    }

    #[test]
    fn updates_cover_each_cluster_once() {
        let a = Rect::new(0, 0, 100, 100);
        let b = Rect::new(50, 50, 100, 100);
        let c = Rect::new(1000, 1000, 10, 10);
        let mut got = clusters(vec![a, c, b], MAX_UPDATES);
        got.sort_by_key(|r| (r.x, r.y));
        assert_eq!(got, vec![Rect::new(0, 0, 150, 150), c]);
        // Too many: one union.
        let many: Vec<Rect> = (0..12).map(|i| Rect::new(i * 100, 0, 10, 10)).collect();
        assert_eq!(clusters(many, MAX_UPDATES), vec![Rect::new(0, 0, 1110, 10)]);
        assert!(clusters(Vec::new(), MAX_UPDATES).is_empty());
    }

    #[test]
    #[ignore = "manual Windows integration test (shows outlines on screen for a few seconds)"]
    fn gpu_overlay_draws_lets_clicks_through_hides_from_capture_and_is_cheap() {
        set_thread_per_monitor_v2();
        let gpu = Gpu::new().expect("gpu");
        let m = monitors::primary().expect("monitor");
        let mon = m.rect;
        // A plain backdrop under the spot the screen is read at, so whatever
        // the desktop shows there (video, a scrolling window) can't change
        // between two reads.
        let backdrop = window(
            Rect::new(mon.x + 250, mon.y + 250, 400, 120),
            WINDOW_EX_STYLE(0),
        );
        // The same styles as the real highlight windows (ui.rs).
        let h = window(
            mon,
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT,
        );
        let mut r = OverlayRenderer::new(&gpu).expect("renderer");
        r.set_windows(&[(hwnd_u64(h), mon, monitors::scale(m.handle))])
            .expect("windows");
        pump(150);
        let one = Highlight {
            rect: Rect::new(mon.x + 300, mon.y + 300, 260, 30),
            unverified: false,
            category: Category::Email,
        };
        let (cx, cy) = (one.rect.x + 130, one.rect.y);
        let before = column(cx, cy);
        // Appears with an entrance animation; draw it once that's over.
        r.render(&[one], 10_000).expect("render");
        assert!(r.animating_until().is_some_and(|t| t > 10_000));
        assert!(r.needs(&[one], 10_016));
        r.render(&[one], 12_000).expect("render");
        assert!(!r.needs(&[one], 12_016));
        pump(250);
        let after = column(cx, cy);
        assert!(differs(&before, &after), "the outline isn't on screen");
        // Clicks go through to whatever is below.
        let below = unsafe {
            WindowFromPoint(POINT {
                x: one.rect.x + 20,
                y: one.rect.y + 15,
            })
        };
        assert_ne!(below, h, "the overlay takes clicks");
        // Excluded from capture: screen reads no longer see it.
        unsafe { SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE) }.expect("affinity");
        pump(250);
        assert!(
            !differs(&before, &column(cx, cy)),
            "excluded overlay still captured"
        );

        // Cost per redraw while 20 highlights move every frame.
        const FRAMES: i32 = 240;
        let t = Instant::now();
        for f in 0..FRAMES {
            r.render(&highlights(mon, 20, f % 60), 20_000 + f as u64 * 16)
                .expect("render");
        }
        let gpu_ms = t.elapsed().as_secs_f64() * 1000.0 / FRAMES as f64;
        r.render(&[], 30_000).expect("clear");
        drop(r);
        unsafe {
            let _ = DestroyWindow(h);
            let _ = DestroyWindow(backdrop);
        }

        // The old way: a monitor-sized layered bitmap per redraw.
        let old = window(mon, WS_EX_LAYERED | WS_EX_TRANSPARENT);
        unsafe {
            let _ = SetWindowDisplayAffinity(old, WDA_EXCLUDEFROMCAPTURE);
        }
        let factory: windows::Win32::Graphics::Direct2D::ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }.expect("d2d");
        let s = LayerSurface::new(&factory, mon.w, mon.h).expect("layer");
        let mut painter = HighlightPainter::default();
        let t = Instant::now();
        for f in 0..FRAMES / 4 {
            let hl = highlights(mon, 20, f % 60);
            unsafe {
                s.rt.BeginDraw();
                s.rt.Clear(Some(&D2D1_COLOR_F::default()));
                painter.draw_highlights(&s.rt, &hl, (mon.x, mon.y), 1.0, 20_000 + f as u64 * 16);
                let _ = s.rt.EndDraw(None, None);
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let _ = UpdateLayeredWindow(
                    old,
                    None,
                    Some(&POINT { x: mon.x, y: mon.y }),
                    Some(&SIZE {
                        cx: mon.w,
                        cy: mon.h,
                    }),
                    Some(s.dc),
                    Some(&POINT::default()),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
            }
        }
        let layered_ms = t.elapsed().as_secs_f64() * 1000.0 / (FRAMES / 4) as f64;
        drop(s);
        unsafe {
            let _ = DestroyWindow(old);
        }
        println!(
            "overlay redraw on a {}x{} monitor, 20 moving highlights: DirectComposition {gpu_ms:.2} ms/frame, layered window {layered_ms:.2} ms/frame",
            mon.w, mon.h
        );
        assert!(gpu_ms < layered_ms, "the GPU overlay should be cheaper");
    }

    #[test]
    #[ignore = "manual Windows integration test (shows a test window and outlines on screen for a few seconds)"]
    fn gpu_overlay_stays_off_a_veil_window_and_follows_it() {
        use windows::Win32::UI::WindowsAndMessaging::{
            HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        };

        use crate::overlay_clip::VeilClip;

        set_thread_per_monitor_v2();
        let gpu = Gpu::new().expect("gpu");
        let m = monitors::primary().expect("monitor");
        let mon = m.rect;
        // A stand-in for one of Veil's windows (opaque, topmost), then the
        // overlay above it, like the real overlay above Veil's app.
        let veil_at = Rect::new(mon.x + 420, mon.y + 250, 300, 200);
        let veil = window(veil_at, WINDOW_EX_STYLE(0));
        let h = window(
            mon,
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT,
        );
        let mut r = OverlayRenderer::new(&gpu).expect("renderer");
        r.set_windows(&[(hwnd_u64(h), mon, monitors::scale(m.handle))])
            .expect("windows");
        pump(200);
        // A box whose top edge runs from outside the Veil window into it.
        let one = Highlight {
            rect: Rect::new(mon.x + 300, mon.y + 300, 260, 30),
            unverified: false,
            category: Category::Email,
        };
        let top = one.rect.y;
        let (outside_x, inside_x) = (mon.x + 340, mon.x + 500);
        let before_out = column(outside_x, top);

        let mut clip = VeilClip::default();
        clip.set_own(vec![hwnd_u64(veil)]);
        assert!(clip.refresh(0, visible_bounds));
        assert_eq!(clip.areas(), &[veil_at], "live bounds of the window");
        // What asking costs, once warm (it runs every frame while a Veil
        // window is near drawn highlights).
        const POLLS: u32 = 200;
        let t = Instant::now();
        for i in 0..POLLS {
            clip.poke();
            clip.refresh(1 + i as u64, visible_bounds);
        }
        let poll_us = t.elapsed().as_secs_f64() * 1e6 / POLLS as f64;
        assert!(poll_us < 500.0, "a poll costs {poll_us:.1} us");
        r.set_clip(clip.areas());
        r.render(&[one], 10_000).expect("render");
        r.render(&[one], 12_000).expect("render");
        pump(250);
        assert!(
            differs(&before_out, &column(outside_x, top)),
            "the rest of the box still shows"
        );
        // Inside the Veil window the box leaves nothing: the column looks
        // like plain window further right, away from the box.
        assert!(
            !differs(&column(inside_x, top), &column(mon.x + 680, top)),
            "nothing drawn on the Veil window"
        );

        // The window moves left over the box's start: the clip follows.
        let moved = Rect::new(mon.x + 200, mon.y + 250, 300, 200);
        unsafe {
            let _ = SetWindowPos(
                veil,
                Some(HWND_TOPMOST),
                moved.x,
                moved.y,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE,
            );
            let _ = SetWindowPos(
                h,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE,
            );
        }
        pump(150);
        // Freshly uncovered, still drawn with the old clip: no outline yet.
        let now_out = mon.x + 540;
        let uncovered = column(now_out, top);
        assert!(clip.refresh(100, visible_bounds), "the move is seen");
        assert_eq!(clip.areas(), &[moved]);
        r.set_clip(clip.areas());
        assert!(r.needs(&[one], 12_100), "a clip change redraws");
        r.render(&[one], 12_100).expect("render");
        pump(250);
        assert!(
            !differs(&column(outside_x, top), &column(mon.x + 250, top)),
            "now under the Veil window: plain window, no outline"
        );
        assert!(
            differs(&uncovered, &column(now_out, top)),
            "the uncovered part of the box shows again"
        );

        // Hidden: the whole box comes back.
        unsafe {
            let _ = ShowWindow(veil, SW_HIDE);
        }
        pump(100);
        assert!(clip.refresh(200, visible_bounds));
        assert!(clip.areas().is_empty());
        println!("live poll of one window: {poll_us:.1} us (mean of {POLLS})");
        r.render(&[], 30_000).expect("clear");
        drop(r);
        unsafe {
            let _ = DestroyWindow(h);
            let _ = DestroyWindow(veil);
        }
    }
}
