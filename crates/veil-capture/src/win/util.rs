//! Small Win32 helpers: owned event/timer handles, QPC time, HWND conversion.

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, INFINITE,
    SetEvent, SetWaitableTimer, TIMER_ALL_ACCESS, WaitForMultipleObjects,
};

use crate::CaptureError;

/// An auto-reset Win32 event, shareable across threads.
#[derive(Debug)]
pub struct Event(HANDLE);

// SAFETY: event handles are process-wide kernel objects; SetEvent/Wait are thread-safe.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    pub fn new() -> Result<Self, CaptureError> {
        unsafe { CreateEventW(None, false, false, None) }
            .map(Self)
            .map_err(|e| CaptureError::Other(format!("CreateEvent: {e}")))
    }

    pub fn set(&self) {
        unsafe {
            let _ = SetEvent(self.0);
        }
    }

    pub fn handle(&self) -> HANDLE {
        self.0
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// A high-resolution waitable timer (sub-millisecond on Windows 10 1803+;
/// falls back to a normal timer elsewhere).
pub struct Timer(HANDLE);

unsafe impl Send for Timer {}

impl Timer {
    pub fn new() -> Result<Self, CaptureError> {
        let h = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .or_else(|_| unsafe { CreateWaitableTimerExW(None, None, 0, TIMER_ALL_ACCESS.0) })
        .map_err(|e| CaptureError::Other(format!("CreateWaitableTimer: {e}")))?;
        Ok(Self(h))
    }

    /// Fire once after `micros` microseconds.
    pub fn arm_in_us(&self, micros: u64) {
        // Relative due times are negative, in 100 ns units.
        let due: i64 = -((micros.max(1) as i64) * 10);
        unsafe {
            let _ = SetWaitableTimer(self.0, &due, 0, None, None, false);
        }
    }

    pub fn handle(&self) -> HANDLE {
        self.0
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Wait for any of `handles`; returns its index, or `None` on timeout.
pub fn wait_any(handles: &[HANDLE], timeout_ms: Option<u32>) -> Option<usize> {
    let r = unsafe { WaitForMultipleObjects(handles, false, timeout_ms.unwrap_or(INFINITE)) };
    if r == WAIT_TIMEOUT {
        return None;
    }
    let i = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
    (i < handles.len()).then_some(i)
}

/// QPC time in 100 ns units (the unit of `SystemRelativeTime`).
pub fn qpc_100ns() -> i64 {
    let mut now = 0i64;
    let mut freq = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut now);
        let _ = QueryPerformanceFrequency(&mut freq);
    }
    if freq <= 0 {
        return 0;
    }
    ((now as i128 * 10_000_000) / freq as i128) as i64
}

/// Engine clock (ms) of a capture timestamp given in QPC 100 ns units.
pub fn capture_time_to_engine_ms(frame_100ns: i64) -> u64 {
    let now_ms = veil_core::clock::now_ms();
    let age_100ns = qpc_100ns().saturating_sub(frame_100ns).max(0);
    now_ms.saturating_sub((age_100ns / 10_000) as u64)
}

pub fn hwnd(v: u64) -> HWND {
    HWND(v as usize as *mut core::ffi::c_void)
}

pub fn hwnd_u64(h: HWND) -> u64 {
    h.0 as usize as u64
}

/// Desktop rect (physical pixels) of the mouse cursor as it is drawn now, or
/// `None` when it's hidden. Capture draws it into frames, where it stays put
/// while content scrolls under it (see `motion::Cursors`).
pub fn cursor_rect() -> Option<veil_core::Rect> {
    use std::cell::Cell;
    use windows::Win32::Graphics::Gdi::{BITMAP, DeleteObject, GetObjectW, HGDIOBJ};
    use windows::Win32::UI::WindowsAndMessaging::{
        CURSOR_SHOWING, CURSORINFO, GetCursorInfo, GetIconInfo, HICON, ICONINFO,
    };

    thread_local! {
        /// (cursor handle, hot spot x, y, width, height)
        static SHAPE: Cell<(usize, i32, i32, i32, i32)> = const { Cell::new((0, 0, 0, 0, 0)) };
    }
    let mut ci = CURSORINFO {
        cbSize: std::mem::size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetCursorInfo(&mut ci) }.ok()?;
    if ci.flags.0 & CURSOR_SHOWING.0 == 0 || ci.hCursor.is_invalid() {
        return None;
    }
    let key = ci.hCursor.0 as usize;
    let mut shape = SHAPE.with(|s| s.get());
    if shape.0 != key {
        let mut ii = ICONINFO::default();
        unsafe { GetIconInfo(HICON(ci.hCursor.0), &mut ii) }.ok()?;
        let size = |h: HGDIOBJ| {
            let mut bm = BITMAP::default();
            let n = unsafe {
                GetObjectW(
                    h,
                    std::mem::size_of::<BITMAP>() as i32,
                    Some(&mut bm as *mut BITMAP as *mut _),
                )
            };
            (n != 0).then_some((bm.bmWidth, bm.bmHeight))
        };
        let (w, h) = if !ii.hbmColor.is_invalid() {
            size(ii.hbmColor.into()).unwrap_or((32, 32))
        } else {
            // Monochrome: AND mask above XOR mask.
            size(ii.hbmMask.into()).map_or((32, 32), |(w, h)| (w, h / 2))
        };
        unsafe {
            if !ii.hbmColor.is_invalid() {
                let _ = DeleteObject(ii.hbmColor.into());
            }
            if !ii.hbmMask.is_invalid() {
                let _ = DeleteObject(ii.hbmMask.into());
            }
        }
        shape = (key, ii.xHotspot as i32, ii.yHotspot as i32, w, h);
        SHAPE.with(|s| s.set(shape));
    }
    let (_, hx, hy, w, h) = shape;
    // A little margin: the drawn cursor may be scaled or shadowed.
    Some(veil_core::Rect::new(
        ci.ptScreenPos.x - hx - 2,
        ci.ptScreenPos.y - hy - 2,
        w + 4,
        h + 4,
    ))
}
