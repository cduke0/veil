//! CPU-side image types passed from capture to sensing (OCR) and used by the
//! reference compositor and tests.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::geometry::Rect;
use crate::scene::FrameId;

/// A BGRA8 image (premultiplied alpha is not assumed; alpha is usually 255).
#[derive(Clone, PartialEq, Eq)]
pub struct CpuImage {
    pub width: u32,
    pub height: u32,
    /// Bytes per row (>= width * 4).
    pub stride: u32,
    pub data: Vec<u8>,
}

impl CpuImage {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            stride: width * 4,
            data: vec![0; (width * height * 4) as usize],
        }
    }

    pub fn filled(width: u32, height: u32, bgra: [u8; 4]) -> Self {
        let mut img = Self::new(width, height);
        img.data.as_chunks_mut::<4>().0.fill(bgra);
        img
    }

    #[inline]
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y * self.stride + x * 4) as usize;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }

    #[inline]
    pub fn set_pixel(&mut self, x: u32, y: u32, bgra: [u8; 4]) {
        let i = (y * self.stride + x * 4) as usize;
        self.data[i..i + 4].copy_from_slice(&bgra);
    }
}

impl std::fmt::Debug for CpuImage {
    // Never dump pixel data into logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CpuImage({}x{})", self.width, self.height)
    }
}

/// Why capture asks for an area to be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AnalysisKind {
    /// The content changed.
    #[default]
    Changed,
    /// Content that changed earlier is still unchecked and has been quiet for
    /// a moment (settle re-read). As urgent as `Changed`.
    Recheck,
    /// Periodic re-read of content that is already checked. Lowest priority:
    /// it must never delay `Changed` or `Recheck` work.
    Refresh,
}

impl AnalysisKind {
    /// Higher is read first.
    pub fn priority(self) -> u8 {
        match self {
            AnalysisKind::Changed | AnalysisKind::Recheck => 1,
            AnalysisKind::Refresh => 0,
        }
    }
}

/// Pixels handed to sensing for text recognition.
#[derive(Debug, Clone)]
pub struct AnalysisFrame {
    pub frame: FrameId,
    /// Engine clock (ms) when the frame was captured.
    pub captured_ms: u64,
    /// Desktop rect covered by `image` (its top-left maps to image (0,0)).
    pub area: Rect,
    /// Desktop rects inside `area` that changed since the previous analysis
    /// frame. Sensing should OCR these first; empty means "all of `area`".
    pub dirty: Vec<Rect>,
    /// Desktop rects of moving pictures capture holds back by their own
    /// pace at this frame (game mode, skipping videos and gameplay). They
    /// are never in `dirty`; reading around a dirty rect for context stops
    /// at them, so a held picture isn't read through its edges. Empty for
    /// most frames. Only ever narrows the context: every dirty rect is
    /// still read.
    pub paced: Vec<Rect>,
    pub image: Arc<CpuImage>,
    pub kind: AnalysisKind,
}

/// Lets capture ask, before it reads pixels back from the GPU, whether
/// sensing could start on them now.
///
/// Capture can produce analysis frames far faster than OCR reads them.
/// Frames that arrive while OCR is busy only wait in its queue, where newer
/// pixels replace them: every one of those was a GPU readback, a copy of a
/// few megabytes and queue work for nothing. With a gate, capture keeps the
/// changed tiles on its side (they keep accumulating) and reads back once,
/// the newest pixels, when sensing is ready for them.
///
/// Sensing owns the state; capture only reads it and may leave a waker to be
/// called when sensing runs out of work.
#[derive(Default)]
pub struct AnalysisGate {
    /// Frames sensing was handed, ever.
    received: AtomicU64,
    /// Changed or recheck work is queued or being read.
    urgent: AtomicBool,
    /// Any work (refreshes too) is queued or being read.
    busy: AtomicBool,
    waker: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl AnalysisGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sensing: a frame arrived.
    pub fn note_received(&self) {
        self.received.fetch_add(1, Ordering::AcqRel);
    }

    /// Sensing: what is queued or being read right now.
    pub fn set_state(&self, urgent: bool, busy: bool) {
        let was_urgent = self.urgent.swap(urgent, Ordering::AcqRel);
        let was_busy = self.busy.swap(busy, Ordering::AcqRel);
        if (was_urgent && !urgent) || (was_busy && !busy) {
            self.wake();
        }
    }

    /// Frames sensing was handed so far.
    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Acquire)
    }

    /// Would a frame of this kind be read right away?
    pub fn accepts(&self, kind: AnalysisKind) -> bool {
        match kind {
            AnalysisKind::Changed | AnalysisKind::Recheck => !self.urgent.load(Ordering::Acquire),
            AnalysisKind::Refresh => !self.busy.load(Ordering::Acquire),
        }
    }

    /// Capture: call `f` whenever sensing becomes free for more work.
    pub fn set_waker(&self, f: Option<Box<dyn Fn() + Send + Sync>>) {
        if let Ok(mut w) = self.waker.lock() {
            *w = f;
        }
    }

    fn wake(&self) {
        if let Ok(w) = self.waker.lock()
            && let Some(f) = w.as_ref()
        {
            f();
        }
    }
}

impl std::fmt::Debug for AnalysisGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnalysisGate")
            .field("received", &self.received())
            .field("urgent", &self.urgent.load(Ordering::Acquire))
            .field("busy", &self.busy.load(Ordering::Acquire))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn gate_accepts_by_kind_and_wakes_when_work_runs_out() {
        let gate = AnalysisGate::new();
        assert!(gate.accepts(AnalysisKind::Changed));
        assert!(gate.accepts(AnalysisKind::Refresh));
        let woken = Arc::new(AtomicUsize::new(0));
        let w = woken.clone();
        gate.set_waker(Some(Box::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        })));

        // A refresh is being read: changed content may still come.
        gate.note_received();
        gate.set_state(false, true);
        assert_eq!(gate.received(), 1);
        assert!(gate.accepts(AnalysisKind::Changed));
        assert!(gate.accepts(AnalysisKind::Recheck));
        assert!(!gate.accepts(AnalysisKind::Refresh));
        assert_eq!(woken.load(Ordering::SeqCst), 0);

        // Changed content is being read: nothing else is wanted.
        gate.set_state(true, true);
        assert!(!gate.accepts(AnalysisKind::Changed));
        assert!(!gate.accepts(AnalysisKind::Refresh));

        // Done: capture is woken once per edge.
        gate.set_state(false, false);
        assert_eq!(woken.load(Ordering::SeqCst), 1);
        gate.set_state(false, false);
        assert_eq!(woken.load(Ordering::SeqCst), 1);
        gate.set_waker(None);
        gate.set_state(true, true);
        gate.set_state(false, false);
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }
}
