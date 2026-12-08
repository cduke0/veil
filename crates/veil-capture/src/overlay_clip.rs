//! Keeping the private highlight overlay off Veil's own windows.
//!
//! Veil's windows (the app, the viewer preview, heads-up notes) are excluded
//! from capture: viewers never see them, so nothing on them is hidden, and a
//! highlight drawn over one only gets in the user's way. Wherever a Veil
//! window is what the user sees, it sits above whatever a highlight marks
//! (the hidden thing is in the capture, Veil's window isn't), so the overlay
//! leaves those pixels alone. Highlights are clipped, not dropped: the rest
//! of a box still shows. Only the user's own overlay changes; the stream is
//! covered exactly as before.
//!
//! Where a Veil window is what the user sees = the Veil window minus the
//! ordinary windows above it. Sensing reports that stack in z-order
//! (`SenseUpdate::VeilWindows`, through the engine); the compose thread asks
//! Windows where those few windows are right now before each overlay redraw
//! ([`VeilClip::refresh`]), so a dragged or resized window is followed every
//! display frame. Capture's own windows (preview, notes) are known first-hand
//! and go on top when sensing hasn't listed them yet.
//!
//! Everything is desktop physical pixels. Overlay surfaces are per monitor;
//! [`on_surface`] only moves areas into a surface's pixels, so a monitor's
//! DPI scale never changes where the clip falls.

use veil_core::Rect;
use veil_core::scene::ScreenLayer;

use crate::motion::subtract;

/// More separate areas than this are not expected (a handful of windows);
/// past it the smallest are left out (a highlight may then show over a sliver
/// of a Veil window, which is harmless).
pub const MAX_AREAS: usize = 64;

/// While Veil's windows keep moving, the overlay is redrawn every display
/// frame; this long after the last change it goes back to its normal pace.
pub const MOVING_MS: u64 = 300;

/// How often the live positions are asked for while nothing moves (each
/// redraw asks anyway).
pub const POLL_MS: u64 = 16;

/// Where one of Veil's windows is what the user sees: each Veil window minus
/// the other (non-Veil) windows above it. `layers` topmost first. A Veil
/// window above another needs no subtracting: it is shielded itself.
pub fn veil_areas(layers: &[ScreenLayer]) -> Vec<Rect> {
    let mut out = Vec::new();
    for (i, l) in layers.iter().enumerate() {
        if !l.veil || l.rect.is_empty() {
            continue;
        }
        let mut pieces = vec![l.rect];
        for above in layers[..i].iter().filter(|a| !a.veil) {
            pieces = pieces
                .iter()
                .flat_map(|p| subtract(p, &above.rect))
                .collect();
            if pieces.is_empty() {
                break;
            }
        }
        out.extend(pieces.into_iter().filter(|p| !p.is_empty()));
    }
    if out.len() > MAX_AREAS {
        out.sort_by_key(|r| std::cmp::Reverse(r.area()));
        out.truncate(MAX_AREAS);
    }
    out
}

/// The parts of `areas` on an overlay surface covering `surface` (desktop
/// rect), in that surface's pixels.
pub fn on_surface(areas: &[Rect], surface: &Rect) -> Vec<Rect> {
    areas
        .iter()
        .map(|a| a.intersect(surface))
        .filter(|a| !a.is_empty())
        .map(|a| a.offset(-surface.x, -surface.y))
        .collect()
}

/// The overlay's view of Veil's windows: what sensing listed, capture's own
/// windows, and where they all were at the last refresh.
#[derive(Debug, Default)]
pub struct VeilClip {
    /// From sensing, topmost first, positions as of its last snapshot.
    layers: Vec<ScreenLayer>,
    /// Capture's own Veil windows (preview, heads-up notes).
    own: Vec<u64>,
    areas: Vec<Rect>,
    polled_at: Option<u64>,
    changed_at: Option<u64>,
    /// New layers or own windows: refresh at the next chance.
    stale: bool,
}

impl VeilClip {
    /// Sensing's latest stack (`SenseUpdate::VeilWindows`).
    pub fn set_layers(&mut self, layers: Vec<ScreenLayer>) {
        if layers != self.layers {
            self.layers = layers;
            self.stale = true;
        }
    }

    /// Capture's own windows that shield highlights (hidden ones are fine:
    /// the refresh finds them hidden).
    pub fn set_own(&mut self, own: Vec<u64>) {
        if own != self.own {
            self.own = own;
            self.stale = true;
        }
    }

    /// Something says a Veil window just moved, showed or hid.
    pub fn poke(&mut self) {
        self.stale = true;
    }

    /// Is a refresh due? Always while windows move (every redraw follows
    /// them), after a poke or new layers, and otherwise every [`POLL_MS`].
    pub fn due(&self, now: u64) -> bool {
        if self.layers.is_empty() && self.own.is_empty() {
            return false;
        }
        self.stale
            || self.moving(now)
            || self
                .polled_at
                .is_none_or(|t| now.saturating_sub(t) >= POLL_MS)
    }

    /// Ask where every listed window is now (`live`: its visible bounds, or
    /// `None` when it's gone, hidden, minimized or cloaked) and work the
    /// areas out again. Returns true when they changed.
    pub fn refresh(&mut self, now: u64, mut live: impl FnMut(u64) -> Option<Rect>) -> bool {
        self.polled_at = Some(now);
        self.stale = false;
        let mut stack: Vec<ScreenLayer> = Vec::with_capacity(self.own.len() + self.layers.len());
        // Capture's own windows are topmost; sensing may not have seen
        // them yet (it skips Veil's own events and resyncs once a second).
        for &id in &self.own {
            if !self.layers.iter().any(|l| l.id == id) {
                stack.push(ScreenLayer {
                    id,
                    rect: Rect::default(),
                    veil: true,
                });
            }
        }
        stack.extend(self.layers.iter().copied());
        stack.retain_mut(|l| match live(l.id) {
            Some(r) if !r.is_empty() => {
                l.rect = r;
                true
            }
            _ => false,
        });
        let areas = veil_areas(&stack);
        if areas == self.areas {
            return false;
        }
        self.areas = areas;
        self.changed_at = Some(now);
        true
    }

    /// Where Veil's windows are what the user sees (desktop pixels), as of
    /// the last refresh.
    pub fn areas(&self) -> &[Rect] {
        &self.areas
    }

    /// Is there anything to follow (sensing lists Veil windows, or one of
    /// them is on screen)? Then the overlay asks every [`POLL_MS`] while it
    /// draws, so a window that starts moving is caught within a frame.
    pub fn watching(&self) -> bool {
        !self.layers.is_empty() || !self.areas.is_empty()
    }

    /// How long until the next refresh is due, when watching.
    pub fn next_poll_in(&self, now: u64) -> Option<u64> {
        if !self.watching() {
            return None;
        }
        Some(match self.polled_at {
            Some(t) => POLL_MS.saturating_sub(now.saturating_sub(t)),
            None => 0,
        })
    }

    /// Did they change in the last [`MOVING_MS`]?
    pub fn moving(&self, now: u64) -> bool {
        self.changed_at
            .is_some_and(|t| now.saturating_sub(t) < MOVING_MS)
    }

    /// Forget everything (the pipeline stopped).
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn layer(id: u64, rect: Rect, veil: bool) -> ScreenLayer {
        ScreenLayer { id, rect, veil }
    }

    fn area(rects: &[Rect]) -> i64 {
        rects.iter().map(Rect::area).sum()
    }

    fn covers(rects: &[Rect], x: i32, y: i32) -> bool {
        rects.iter().any(|r| r.contains_point(x, y))
    }

    #[test]
    fn a_veil_window_on_top_is_shielded_whole() {
        let app = Rect::new(100, 100, 800, 600);
        assert_eq!(veil_areas(&[layer(1, app, true)]), vec![app]);
        // Windows below it change nothing.
        let below = layer(2, Rect::new(0, 0, 1920, 1080), false);
        assert_eq!(veil_areas(&[layer(1, app, true), below]), vec![app]);
        assert!(veil_areas(&[]).is_empty());
        assert!(veil_areas(&[below]).is_empty());
    }

    #[test]
    fn windows_above_a_veil_window_cut_it() {
        let app = Rect::new(100, 100, 800, 600);
        // A browser over the app's left half: the user sees the browser there,
        // so its highlights must keep showing.
        let browser = layer(2, Rect::new(0, 0, 500, 1080), false);
        let got = veil_areas(&[browser, layer(1, app, true)]);
        assert_eq!(got, vec![Rect::new(500, 100, 400, 600)]);
        assert!(!covers(&got, 300, 300), "browser pixels stay drawable");
        assert!(covers(&got, 600, 300));
        // Fully under another window: nothing to shield.
        let over = layer(3, Rect::new(0, 0, 1920, 1080), false);
        assert!(veil_areas(&[over, layer(1, app, true)]).is_empty());
    }

    #[test]
    fn partial_overlap_leaves_an_l_shape() {
        let app = Rect::new(0, 0, 400, 300);
        let corner = layer(2, Rect::new(300, 200, 400, 400), false);
        let got = veil_areas(&[corner, layer(1, app, true)]);
        assert_eq!(area(&got), 400 * 300 - 100 * 100);
        assert!(covers(&got, 10, 10));
        assert!(covers(&got, 350, 100));
        assert!(covers(&got, 100, 250));
        assert!(
            !covers(&got, 350, 250),
            "the overlapping corner is the other window's"
        );
    }

    #[test]
    fn several_veil_windows_in_z_order() {
        // Preview (topmost), then a browser, then the app.
        let preview = layer(10, Rect::new(1400, 800, 400, 240), true);
        let browser = layer(2, Rect::new(1000, 0, 920, 1080), false);
        let app = layer(11, Rect::new(200, 200, 1000, 700), true);
        let got = veil_areas(&[preview, browser, app]);
        // The preview sits over the browser: shielded whole.
        assert!(covers(&got, 1500, 900));
        // The app is cut where the browser covers it.
        assert!(covers(&got, 500, 500));
        assert!(!covers(&got, 1100, 500));
        assert_eq!(area(&got), 400 * 240 + 800 * 700);
        // A Veil window over another doesn't cut it (both are Veil's).
        let notes = layer(12, Rect::new(600, 600, 300, 80), true);
        let got = veil_areas(&[notes, app]);
        assert!(covers(&got, 700, 620));
        assert!(covers(&got, 300, 300));
    }

    #[test]
    fn surfaces_get_their_part_in_their_own_pixels_whatever_the_scale() {
        // Two monitors: 1920x1080 at 100% and 2560x1440 at 150% to its right
        // (desktop pixels are physical, so scale doesn't enter the maths).
        let left = Rect::new(0, 0, 1920, 1080);
        let right = Rect::new(1920, -200, 2560, 1440);
        // The app straddles both.
        let app = Rect::new(1500, 100, 1000, 600);
        let areas = veil_areas(&[layer(1, app, true)]);
        assert_eq!(
            on_surface(&areas, &left),
            vec![Rect::new(1500, 100, 420, 600)]
        );
        assert_eq!(
            on_surface(&areas, &right),
            vec![Rect::new(0, 300, 580, 600)]
        );
        // A monitor left of the primary (negative desktop coordinates).
        let neg = Rect::new(-1280, 0, 1280, 1024);
        let app = Rect::new(-300, 50, 600, 400);
        let areas = veil_areas(&[layer(1, app, true)]);
        assert_eq!(on_surface(&areas, &neg), vec![Rect::new(980, 50, 300, 400)]);
        assert_eq!(on_surface(&areas, &left), vec![Rect::new(0, 50, 300, 400)]);
        assert!(on_surface(&areas, &right).is_empty());
    }

    #[test]
    fn too_many_pieces_keep_the_biggest() {
        let app = layer(1, Rect::new(0, 0, 10_000, 100), true);
        let mut stack: Vec<ScreenLayer> = (0..100)
            .map(|i| layer(100 + i, Rect::new(i as i32 * 100, 40, 50, 20), false))
            .collect();
        stack.push(app);
        let got = veil_areas(&stack);
        assert!(got.len() <= MAX_AREAS);
        assert!(
            got.iter().any(|r| r.area() >= 10_000 * 40),
            "big strips stay"
        );
    }

    #[test]
    fn refresh_follows_live_positions_and_own_windows() {
        let mut clip = VeilClip::default();
        assert!(!clip.due(0), "nothing to follow");
        let app_at = Rect::new(100, 100, 800, 600);
        clip.set_layers(vec![
            layer(2, Rect::new(0, 0, 500, 500), false),
            layer(1, app_at, true),
        ]);
        let mut live: HashMap<u64, Rect> =
            HashMap::from([(1, app_at), (2, Rect::new(0, 0, 500, 500))]);
        assert!(clip.due(0));
        assert!(clip.refresh(0, |id| live.get(&id).copied()));
        assert!(!covers(clip.areas(), 200, 200));
        assert!(covers(clip.areas(), 700, 600));
        // It only just appeared: followed every frame for a moment.
        assert!(!clip.refresh(5, |id| live.get(&id).copied()));
        assert!(clip.moving(5) && clip.due(6));
        // Settled: asked again every POLL_MS only.
        assert!(!clip.refresh(MOVING_MS, |id| live.get(&id).copied()));
        assert!(!clip.moving(MOVING_MS));
        assert!(!clip.due(MOVING_MS + POLL_MS - 1));
        assert!(clip.due(MOVING_MS + POLL_MS));

        // The user drags the app: the live position wins over sensing's.
        live.insert(1, Rect::new(900, 300, 800, 600));
        assert!(clip.refresh(400, |id| live.get(&id).copied()));
        assert!(covers(clip.areas(), 1000, 400));
        assert!(!covers(clip.areas(), 150, 650));
        assert!(
            clip.moving(400) && clip.due(401),
            "every frame while moving"
        );
        assert!(!clip.moving(400 + MOVING_MS));

        // Capture's preview: not listed by sensing yet, goes on top.
        clip.set_own(vec![7]);
        assert!(clip.due(410));
        live.insert(7, Rect::new(50, 50, 300, 200));
        assert!(clip.refresh(410, |id| live.get(&id).copied()));
        assert!(
            covers(clip.areas(), 100, 100),
            "the preview is above the browser"
        );

        assert!(clip.watching());
        assert_eq!(clip.next_poll_in(410), Some(POLL_MS));
        assert_eq!(clip.next_poll_in(410 + POLL_MS + 5), Some(0));

        // Hidden or closed windows drop out.
        live.remove(&7);
        live.remove(&1);
        assert!(clip.refresh(420, |id| live.get(&id).copied()));
        assert!(clip.areas().is_empty());

        clip.poke();
        assert!(clip.due(421));
        clip.clear();
        assert!(!clip.due(422) && clip.areas().is_empty());
        assert!(!clip.watching() && clip.next_poll_in(422).is_none());
    }
}
