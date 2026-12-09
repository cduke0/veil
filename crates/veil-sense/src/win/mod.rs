//! Windows implementation: threads and OS calls. Pure logic lives in the
//! crate's platform-independent modules.

mod games;
pub(crate) mod ocr;
mod ocr_dispatch;
pub(crate) mod synthetic;
mod tracker;
pub(crate) use tracker::last_window_change_ms;
mod uia;
mod uia_text;
pub(crate) mod util;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use veil_core::Rect;
use veil_core::scene::WindowInfo;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

use crate::SenseError;
use crate::shared::{CHECK_OCR, CHECK_UIA, CHECK_UIA_TEXT, Shared, TrackerMsg};

pub(crate) struct Threads {
    tracker: JoinHandle<()>,
    tracker_tid: u32,
    ocr: Option<ocr_dispatch::OcrThread>,
    uia: Option<uia::UiaThreads>,
    text: Option<uia_text::TextReader>,
}

pub(crate) fn start(
    shared: Arc<Shared>,
    tracker_rx: Receiver<TrackerMsg>,
) -> Result<Threads, SenseError> {
    let (tracker, tracker_tid) =
        tracker::spawn(shared.clone(), tracker_rx).map_err(SenseError::Other)?;
    let ocr = match ocr_dispatch::OcrThread::spawn(shared.clone()) {
        Ok(t) => Some(t),
        Err(e) => {
            shared.set_health(CHECK_OCR, false, e);
            None
        }
    };
    let uia = match uia::UiaThreads::spawn(shared.clone()) {
        Ok(t) => Some(t),
        Err(e) => {
            shared.set_health(CHECK_UIA, false, e);
            None
        }
    };
    let text = match uia_text::TextReader::spawn(shared.clone()) {
        Ok(t) => Some(t),
        Err(e) => {
            shared.set_health(CHECK_UIA_TEXT, false, e);
            None
        }
    };
    Ok(Threads {
        tracker,
        tracker_tid,
        ocr,
        uia,
        text,
    })
}

impl Threads {
    pub fn element_rect_at(&self, x: i32, y: i32, window: &WindowInfo) -> Option<Rect> {
        self.uia.as_ref()?.element_rect_at(x, y, window)
    }

    /// Signal every thread and wait (bounded) for them to finish. A thread
    /// stuck in a hung OS call is left to exit on its own.
    pub fn stop(self, shared: &Shared) {
        shared.stop.store(true, Ordering::Release);
        unsafe {
            let _ = PostThreadMessageW(self.tracker_tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        if let Some(uia) = self.uia {
            uia.join_until(deadline);
        }
        if let Some(text) = self.text {
            text.join_until(deadline);
        }
        if let Some(ocr) = self.ocr {
            ocr.join_until(deadline);
        }
        while !self.tracker.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.tracker.is_finished() {
            let _ = self.tracker.join();
        }
    }
}
