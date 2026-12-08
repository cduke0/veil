//! Holdback scheduling: frames wait `holdback_ms` before they may be shown, so
//! sensing can catch up. Pure bookkeeping; the payload is whatever the GPU side
//! uses to find the frame (a ring slot index).
//!
//! Frames are presented in capture order, each when its time comes, so the
//! output keeps the source's cadence. If the presenter falls behind and several
//! frames are due at once, the newest due frame is shown and the older ones are
//! reported as skipped (dropped).

use std::collections::VecDeque;

use veil_core::scene::FrameId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldFrame<T> {
    pub id: FrameId,
    /// Engine clock (ms) when the frame was captured.
    pub captured_ms: u64,
    pub payload: T,
}

#[derive(Debug, Clone)]
pub struct Holdback<T> {
    queue: VecDeque<HeldFrame<T>>,
    capacity: usize,
}

/// What `take_due` hands back.
#[derive(Debug, PartialEq, Eq)]
pub struct Due<T> {
    pub frame: HeldFrame<T>,
    /// Older frames that were due too and will never be shown.
    pub skipped: Vec<HeldFrame<T>>,
}

impl<T> Holdback<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            queue: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity.max(1);
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn is_full(&self) -> bool {
        self.queue.len() >= self.capacity
    }

    /// Queue a newly captured frame. Frames must arrive in id order. Returns
    /// the frame back if the ring is full (the caller drops it).
    pub fn push(&mut self, frame: HeldFrame<T>) -> Result<(), HeldFrame<T>> {
        if self.is_full() {
            return Err(frame);
        }
        debug_assert!(self.queue.back().is_none_or(|b| b.id < frame.id));
        self.queue.push_back(frame);
        Ok(())
    }

    /// When the oldest queued frame becomes due.
    pub fn next_due_ms(&self, holdback_ms: u32) -> Option<u64> {
        self.queue
            .front()
            .map(|f| f.captured_ms.saturating_add(holdback_ms as u64))
    }

    /// The frame to show at `now_ms`: the newest frame whose holdback has
    /// expired. Older due frames are returned as skipped.
    pub fn take_due(&mut self, now_ms: u64, holdback_ms: u32) -> Option<Due<T>> {
        let due = |f: &HeldFrame<T>| f.captured_ms.saturating_add(holdback_ms as u64) <= now_ms;
        let n = self.queue.iter().take_while(|f| due(f)).count();
        if n == 0 {
            return None;
        }
        let mut skipped: Vec<HeldFrame<T>> = self.queue.drain(..n).collect();
        let frame = skipped.pop()?;
        Some(Due { frame, skipped })
    }

    /// Id of the oldest frame still waiting.
    pub fn oldest_id(&self) -> Option<FrameId> {
        self.queue.front().map(|f| f.id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &HeldFrame<T>> {
        self.queue.iter()
    }

    /// Remove everything (source switch / resize).
    pub fn clear(&mut self) -> Vec<HeldFrame<T>> {
        self.queue.drain(..).collect()
    }
}

/// How many ring slots a holdback needs at a given frame rate, plus headroom
/// for the frame being composed and the change-detection reference.
pub fn slots_needed(holdback_ms: u32, fps: f32) -> usize {
    let fps = if fps.is_finite() && fps > 0.0 {
        fps
    } else {
        60.0
    };
    ((holdback_ms as f32 * fps / 1000.0).ceil() as usize) + 3
}

/// How many full frames of `w x h` BGRA fit a VRAM budget, clamped to
/// [`MIN_SLOTS`, `MAX_SLOTS`].
pub fn slots_for_budget(w: u32, h: u32, budget_bytes: u64) -> usize {
    let frame = (w as u64 * h as u64 * 4).max(1);
    ((budget_bytes / frame) as usize).clamp(MIN_SLOTS, MAX_SLOTS)
}

pub const MIN_SLOTS: usize = 4;
pub const MAX_SLOTS: usize = 64;

#[cfg(test)]
mod tests {
    use super::*;

    fn f(id: FrameId, t: u64) -> HeldFrame<usize> {
        HeldFrame {
            id,
            captured_ms: t,
            payload: id as usize,
        }
    }

    #[test]
    fn frames_wait_for_their_holdback() {
        let mut h = Holdback::new(8);
        h.push(f(1, 1000)).unwrap();
        h.push(f(2, 1016)).unwrap();
        assert_eq!(h.next_due_ms(100), Some(1100));
        assert!(h.take_due(1099, 100).is_none());
        let d = h.take_due(1100, 100).unwrap();
        assert_eq!(d.frame.id, 1);
        assert!(d.skipped.is_empty());
        assert_eq!(h.next_due_ms(100), Some(1116));
        assert!(h.take_due(1110, 100).is_none());
        assert_eq!(h.take_due(1116, 100).unwrap().frame.id, 2);
        assert!(h.is_empty());
    }

    #[test]
    fn late_presenter_shows_newest_due_and_skips_older() {
        let mut h = Holdback::new(8);
        for (i, t) in [(1, 0), (2, 7), (3, 14), (4, 21)] {
            h.push(f(i, t)).unwrap();
        }
        let d = h.take_due(116, 100).unwrap();
        assert_eq!(d.frame.id, 3);
        assert_eq!(
            d.skipped.iter().map(|s| s.id).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(h.oldest_id(), Some(4));
    }

    #[test]
    fn zero_holdback_is_immediate() {
        let mut h = Holdback::new(2);
        h.push(f(1, 50)).unwrap();
        assert_eq!(h.take_due(50, 0).unwrap().frame.id, 1);
    }

    #[test]
    fn full_ring_rejects_new_frames() {
        let mut h = Holdback::new(2);
        h.push(f(1, 0)).unwrap();
        h.push(f(2, 1)).unwrap();
        assert_eq!(h.push(f(3, 2)).unwrap_err().id, 3);
        assert_eq!(h.clear().len(), 2);
        assert!(h.push(f(4, 3)).is_ok());
    }

    #[test]
    fn slot_math() {
        assert_eq!(slots_needed(100, 144.0), 15 + 3);
        assert_eq!(slots_needed(0, 60.0), 3);
        assert_eq!(slots_needed(100, f32::NAN), 6 + 3);
        // 4K BGRA is ~33 MB: a 768 MB budget holds 24 frames.
        assert_eq!(slots_for_budget(3840, 2160, 768 << 20), 24);
        assert_eq!(slots_for_budget(1920, 1080, 768 << 20), MAX_SLOTS);
        assert_eq!(slots_for_budget(7680, 4320, 64 << 20), MIN_SLOTS);
    }
}
