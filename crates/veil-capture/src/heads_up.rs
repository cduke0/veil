//! Heads-up notes: a small card on the user's own screen when Veil starts
//! hiding something notable ("Your password manager is open. It's hidden.").
//!
//! The engine decides when (veil-engine `heads_up`); capture shows them in a
//! window of its UI thread that is excluded from capture (never on any
//! stream; not shown at all if exclusion fails), click-through, topmost and
//! never activated, so it can't take focus or a click. Like every Veil
//! window, the highlight overlay keeps its boxes off it.
//!
//! The text is fixed copy (`&'static str`): a note can't carry screen text,
//! titles, URLs or names. This module is the pure part: where the card
//! goes, how big it is and how it fades.

use veil_core::Rect;

/// One note. Both lines are fixed, generic copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadsUp {
    /// "Your password manager is open. It's hidden."
    pub title: &'static str,
    /// The quieter second line.
    pub detail: &'static str,
    /// Desktop rect of what was hidden: the note shows on that monitor.
    /// `None`: the primary monitor.
    pub near: Option<Rect>,
}

/// Fade-in, time fully shown, fade-out (ms).
pub const FADE_IN_MS: u64 = 160;
pub const HOLD_MS: u64 = 4_500;
pub const FADE_OUT_MS: u64 = 260;
/// How far the card rises while it fades in, px at 100%.
pub const RISE_PX: f32 = 8.0;

/// Card metrics, px at 100% (multiplied by the monitor's scale).
pub const CARD_MIN_W: f32 = 300.0;
pub const CARD_MAX_W: f32 = 520.0;
pub const CARD_H: f32 = 64.0;
pub const PAD_X: f32 = 16.0;
pub const ICON_BOX: f32 = 32.0;
pub const GAP: f32 = 12.0;
/// Room for the soft shadow around the card.
pub const SHADOW: f32 = 12.0;
/// Space between the card and the bottom of the work area.
pub const MARGIN_BOTTOM: f32 = 24.0;

/// Window size (with shadow room) for text lines `text_w` px wide (already
/// scaled), at `scale`.
pub fn window_size(text_w: f32, scale: f32) -> (i32, i32) {
    let s = scale.max(0.5);
    let card_w = (PAD_X * 2.0 + ICON_BOX + GAP) * s + text_w;
    let card_w = card_w.clamp(CARD_MIN_W * s, CARD_MAX_W * s);
    let shadow = SHADOW * s;
    (
        (card_w + shadow * 2.0).ceil() as i32,
        (CARD_H * s + shadow * 2.0).ceil() as i32,
    )
}

/// Where the window goes: centred near the bottom of `work_area` (above the
/// taskbar, clear of Windows' own notifications in the corner), inside it.
pub fn place(work_area: &Rect, size: (i32, i32), scale: f32) -> Rect {
    let s = scale.max(0.5);
    let (w, h) = (size.0.min(work_area.w), size.1.min(work_area.h));
    let x = work_area.x + (work_area.w - w) / 2;
    let below = ((MARGIN_BOTTOM - SHADOW).max(0.0) * s).round() as i32;
    let y = (work_area.bottom() - h - below).max(work_area.y);
    Rect::new(x, y, w, h)
}

/// One note's life on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timeline {
    shown_at: u64,
    reduce_motion: bool,
}

impl Timeline {
    pub fn new(now: u64, reduce_motion: bool) -> Self {
        Self {
            shown_at: now,
            reduce_motion,
        }
    }

    /// A newer note replaced this one while it was up: keep it up, restart
    /// the hold, no second fade-in.
    pub fn renew(&mut self, now: u64) {
        let faded_in = self.shown_at + if self.reduce_motion { 0 } else { FADE_IN_MS };
        self.shown_at = if now >= faded_in {
            now.saturating_sub(if self.reduce_motion { 0 } else { FADE_IN_MS })
        } else {
            self.shown_at
        };
    }

    fn fade_in(&self) -> u64 {
        if self.reduce_motion { 0 } else { FADE_IN_MS }
    }

    fn fade_out(&self) -> u64 {
        if self.reduce_motion { 0 } else { FADE_OUT_MS }
    }

    /// When it's gone.
    pub fn ends_at(&self) -> u64 {
        self.shown_at + self.fade_in() + HOLD_MS + self.fade_out()
    }

    pub fn done(&self, now: u64) -> bool {
        now >= self.ends_at()
    }

    /// Opacity 0..=1 at `now` (ease-out in, ease-in out).
    pub fn alpha(&self, now: u64) -> f32 {
        let t = now.saturating_sub(self.shown_at);
        let fin = self.fade_in();
        let hold_end = fin + HOLD_MS;
        let fout = self.fade_out();
        if t < fin {
            let p = t as f32 / fin as f32;
            1.0 - (1.0 - p) * (1.0 - p)
        } else if t < hold_end {
            1.0
        } else if t < hold_end + fout {
            let p = (t - hold_end) as f32 / fout as f32;
            1.0 - p * p
        } else {
            0.0
        }
    }

    /// How far below its resting place the card is (px at 100%).
    pub fn rise(&self, now: u64) -> f32 {
        let fin = self.fade_in();
        let t = now.saturating_sub(self.shown_at);
        if fin == 0 || t >= fin {
            0.0
        } else {
            let p = t as f32 / fin as f32;
            RISE_PX * (1.0 - p) * (1.0 - p)
        }
    }

    /// Does the window need redrawing every frame right now (fading)?
    pub fn animating(&self, now: u64) -> bool {
        let t = now.saturating_sub(self.shown_at);
        let fin = self.fade_in();
        let hold_end = fin + HOLD_MS;
        t < fin || (t >= hold_end && t < hold_end + self.fade_out())
    }

    /// Next time something changes when not animating (the fade-out start).
    pub fn next_change(&self, now: u64) -> u64 {
        let hold_end = self.shown_at + self.fade_in() + HOLD_MS;
        if now < hold_end {
            hold_end
        } else {
            self.ends_at()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_is_sized_by_text_within_limits_and_scaled() {
        let (w, h) = window_size(100.0, 1.0);
        assert_eq!(w, (CARD_MIN_W + SHADOW * 2.0) as i32);
        assert_eq!(h, (CARD_H + SHADOW * 2.0) as i32);
        let (w, _) = window_size(300.0, 1.0);
        assert_eq!(
            w as f32,
            PAD_X * 2.0 + ICON_BOX + GAP + 300.0 + SHADOW * 2.0
        );
        let (w, _) = window_size(5_000.0, 1.0);
        assert_eq!(w as f32, CARD_MAX_W + SHADOW * 2.0);
        let (w15, h15) = window_size(150.0, 1.5);
        assert_eq!(h15, ((CARD_H + SHADOW * 2.0) * 1.5).ceil() as i32);
        assert_eq!(w15, ((CARD_MIN_W + SHADOW * 2.0) * 1.5).ceil() as i32);
    }

    #[test]
    fn placed_bottom_centre_inside_the_work_area() {
        let wa = Rect::new(0, 0, 1920, 1032); // taskbar below
        let r = place(&wa, (400, 100), 1.0);
        assert_eq!(r.x, 760);
        assert_eq!(r.bottom(), 1032 - (MARGIN_BOTTOM - SHADOW) as i32);
        assert!(wa.contains(&r));
        // A second monitor at 150%, left of the primary.
        let wa = Rect::new(-2560, 100, 2560, 1380);
        let r = place(&wa, (600, 150), 1.5);
        assert!(wa.contains(&r));
        assert_eq!(r.x + r.w / 2, -1280);
        // Bigger than the work area: clamped inside it.
        let tiny = Rect::new(10, 10, 200, 50);
        assert!(tiny.contains(&place(&tiny, (400, 100), 1.0)));
    }

    #[test]
    fn fades_in_holds_and_fades_out() {
        let t = Timeline::new(1_000, false);
        assert_eq!(t.alpha(1_000), 0.0);
        assert!(t.alpha(1_080) > 0.5 && t.alpha(1_080) < 1.0);
        assert_eq!(t.alpha(1_000 + FADE_IN_MS), 1.0);
        assert_eq!(t.alpha(1_000 + FADE_IN_MS + HOLD_MS - 1), 1.0);
        assert!(t.alpha(1_000 + FADE_IN_MS + HOLD_MS + FADE_OUT_MS / 2) < 1.0);
        assert_eq!(t.alpha(t.ends_at()), 0.0);
        assert!(t.done(t.ends_at()) && !t.done(t.ends_at() - 1));
        assert!(t.rise(1_000) > 7.9 && t.rise(1_000 + FADE_IN_MS) == 0.0);
        assert!(t.animating(1_010) && !t.animating(2_000));
        assert!(t.animating(1_000 + FADE_IN_MS + HOLD_MS + 10));
        assert_eq!(t.next_change(2_000), 1_000 + FADE_IN_MS + HOLD_MS);
    }

    #[test]
    fn reduce_motion_shows_and_hides_at_once() {
        let t = Timeline::new(0, true);
        assert_eq!(t.alpha(0), 1.0);
        assert_eq!(t.rise(0), 0.0);
        assert!(!t.animating(0));
        assert_eq!(t.ends_at(), HOLD_MS);
        assert_eq!(t.alpha(HOLD_MS), 0.0);
    }

    #[test]
    fn a_new_note_restarts_the_hold_without_fading_in_again() {
        let mut t = Timeline::new(0, false);
        t.renew(3_000);
        assert_eq!(t.alpha(3_000), 1.0, "stays fully shown");
        assert_eq!(t.ends_at(), 3_000 + HOLD_MS + FADE_OUT_MS);
        // Renewed while still fading in: the fade-in just carries on.
        let mut t = Timeline::new(0, false);
        t.renew(50);
        assert_eq!(t.ends_at(), FADE_IN_MS + HOLD_MS + FADE_OUT_MS);
    }
}
