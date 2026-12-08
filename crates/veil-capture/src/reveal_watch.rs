//! Click to reveal, kept honest by capture itself.
//!
//! The engine lifts the cover of one thing the user revealed and hands
//! capture a [`RevealWatch`] for it: its rect and the frame whose pixels were
//! read (`since`). Whenever tiles change, capture looks at each watch: once
//! new, unchecked content shows up under one ([`TemporalModel::new_content_in`]),
//! the watch trips. A tripped watch is covered in every frame composed from
//! then on and reported once (`PipelineEvent::RevealsChanged`), so a revealed
//! email that changes in place is covered again at once, even while sensing
//! is busy and the analysis frame that would tell the engine is held back.
//! It stays tripped until the engine stops sending it. Pure logic; geometry
//! and ids only.

use veil_core::Rect;
use veil_core::category::Category;
use veil_core::scene::FrameId;

use crate::temporal::{Cover, TemporalModel};

/// One thing the user revealed: the engine lifted its cover as of `since`,
/// the frame whose pixels were read. If new content shows up under `rect`
/// after that, capture covers it again (as `category`) without waiting for
/// the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevealWatch {
    /// The engine's id for the revealed find.
    pub id: u64,
    /// Desktop pixels.
    pub rect: Rect,
    pub category: Category,
    pub since: FrameId,
}

#[derive(Debug, Clone, Default)]
pub struct RevealWatches {
    /// Each watch, and whether it tripped.
    list: Vec<(RevealWatch, bool)>,
}

impl RevealWatches {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The engine's current list. A watch that already tripped stays tripped
    /// when it comes again unchanged (same id and `since`).
    pub fn set(&mut self, list: Vec<RevealWatch>) {
        let old = std::mem::take(&mut self.list);
        self.list = list
            .into_iter()
            .map(|w| {
                let tripped = old.iter().any(|(o, t)| *t && o.id == w.id);
                (w, tripped)
            })
            .collect();
    }

    /// Look at every watch that hasn't tripped: `changed` says whether new
    /// content showed up under one. Returns the ids that tripped now.
    pub fn check(&mut self, mut changed: impl FnMut(&RevealWatch) -> bool) -> Vec<u64> {
        let mut fresh = Vec::new();
        for (w, tripped) in &mut self.list {
            if !*tripped && changed(w) {
                *tripped = true;
                fresh.push(w.id);
            }
        }
        fresh
    }

    /// Ids of the watches that tripped.
    pub fn tripped(&self) -> Vec<u64> {
        self.list
            .iter()
            .filter(|(_, t)| *t)
            .map(|(w, _)| w.id)
            .collect()
    }

    pub fn untripped(&self) -> usize {
        self.list.iter().filter(|(_, t)| !*t).count()
    }

    /// Covers for the tripped watches, in local pixels (`to_local` maps a
    /// desktop rect; `None`: outside the picture).
    pub fn covers(&self, to_local: impl Fn(&Rect) -> Option<Rect>) -> Vec<Cover> {
        self.list
            .iter()
            .filter(|(_, t)| *t)
            .filter_map(|(w, _)| {
                to_local(&w.rect).map(|rect| Cover {
                    rect,
                    category: w.category,
                })
            })
            .collect()
    }
}

/// Did new content show up under `w` by frame `at`? `local` is its rect in
/// local pixels at `at`.
pub fn tripped(temporal: &TemporalModel, w: &RevealWatch, local: &Rect, at: FrameId) -> bool {
    temporal.new_content_in(local, w.since, at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiles::TileGrid;

    fn watch(id: u64, rect: Rect, since: FrameId) -> RevealWatch {
        RevealWatch {
            id,
            rect,
            category: Category::Email,
            since,
        }
    }

    fn checked_model() -> TemporalModel {
        let mut t = TemporalModel::new();
        t.reset_grid(TileGrid::new(256, 256, 64), 1);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        t
    }

    #[test]
    fn new_content_under_a_watch_trips_it() {
        let mut t = checked_model();
        let w = watch(7, Rect::new(10, 10, 40, 16), 1);
        assert!(!tripped(&t, &w, &w.rect, 1));
        // A change elsewhere doesn't.
        t.record_changes(3, [15]);
        assert!(!tripped(&t, &w, &w.rect, 3));
        // A change under it, not yet checked, does.
        t.record_changes(4, [0]);
        assert!(tripped(&t, &w, &w.rect, 4));
        // Not for a watch whose pixels were read after that change and
        // checked.
        t.mark_verified(5, &[Rect::new(0, 0, 64, 64)]);
        let later = watch(8, w.rect, 5);
        assert!(!tripped(&t, &later, &later.rect, 5));
    }

    #[test]
    fn content_from_before_known_history_counts_as_new() {
        let mut t = checked_model();
        // The capture restarted at frame 10: nothing is known before it.
        t.reset_grid(TileGrid::new(256, 256, 64), 10);
        let w = watch(7, Rect::new(10, 10, 40, 16), 5);
        assert!(tripped(&t, &w, &w.rect, 10));
        // Even once checked: the pixels it was read from are gone.
        t.mark_verified(10, &[Rect::new(0, 0, 256, 256)]);
        assert!(t.new_content_in(&w.rect, 5, 10));
        // Without a grid nothing can be told: tripped.
        let empty = TemporalModel::new();
        assert!(tripped(&empty, &w, &w.rect, 10));
    }

    #[test]
    fn a_watch_stays_tripped_until_the_engine_drops_it() {
        let mut ws = RevealWatches::default();
        let a = watch(1, Rect::new(0, 0, 40, 16), 1);
        let b = watch(2, Rect::new(100, 0, 40, 16), 1);
        ws.set(vec![a, b]);
        assert_eq!(ws.untripped(), 2);
        assert_eq!(ws.check(|w| w.id == 2), vec![2]);
        // Reported once.
        assert!(ws.check(|w| w.id == 2).is_empty());
        assert_eq!(ws.tripped(), vec![2]);
        let covers = ws.covers(|r| Some(*r));
        assert_eq!(covers.len(), 1);
        assert_eq!(covers[0].rect, b.rect);
        assert_eq!(covers[0].category, Category::Email);
        // Sent again (the engine hasn't heard yet): still tripped.
        ws.set(vec![a, b]);
        assert_eq!(ws.tripped(), vec![2]);
        // Handed over to a re-read find with the same `since`: a new id is
        // looked at afresh.
        ws.set(vec![a, watch(3, b.rect, 1)]);
        assert!(ws.tripped().is_empty());
        // Dropped: gone.
        ws.set(vec![a]);
        assert!(ws.covers(|r| Some(*r)).is_empty());
        // Outside the picture: nothing to cover.
        ws.set(vec![a]);
        ws.check(|_| true);
        assert!(ws.covers(|_| None).is_empty());
    }
}
