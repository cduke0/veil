//! Monitor enumeration and DPI helpers.

use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor,
    MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, MONITORINFOF_PRIMARY, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};
use windows::core::BOOL;

use veil_core::Rect;

use crate::source::{MonitorDesc, best_monitor_for_rect};

/// Switches the calling thread to per-monitor-DPI-aware v2 for its lifetime
/// so every coordinate is physical pixels, whatever the process default is.
pub struct DpiScope {
    previous: DPI_AWARENESS_CONTEXT,
}

impl DpiScope {
    pub fn per_monitor_v2() -> Self {
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        Self { previous }
    }
}

impl Drop for DpiScope {
    fn drop(&mut self) {
        if !self.previous.is_invalid() {
            unsafe {
                SetThreadDpiAwarenessContext(self.previous);
            }
        }
    }
}

/// Make the calling thread per-monitor-DPI-aware v2 for good (worker threads).
pub fn set_thread_per_monitor_v2() {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn rect_from_win(r: &RECT) -> Rect {
    Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

unsafe extern "system" fn enum_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    let out = unsafe { &mut *(data.0 as *mut Vec<MonitorDesc>) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
        out.push(MonitorDesc {
            rect: rect_from_win(&info.rcMonitor),
            handle: hmon.0 as usize as u64,
            primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
    }
    BOOL::from(true)
}

/// Monitors in EnumDisplayMonitors order, physical pixels.
pub fn enumerate() -> Vec<MonitorDesc> {
    let _dpi = DpiScope::per_monitor_v2();
    let mut out: Vec<MonitorDesc> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(&mut out as *mut Vec<MonitorDesc> as isize),
        );
    }
    out
}

pub fn hmonitor(handle: u64) -> HMONITOR {
    HMONITOR(handle as usize as *mut core::ffi::c_void)
}

/// A monitor's display scale (1.0 = 96 dpi, 1.5 = 150%), 1.0 if unknown.
pub fn scale(handle: u64) -> f32 {
    let (mut x, mut y) = (0u32, 0u32);
    match unsafe { GetDpiForMonitor(hmonitor(handle), MDT_EFFECTIVE_DPI, &mut x, &mut y) } {
        Ok(()) if x > 0 => x as f32 / 96.0,
        _ => 1.0,
    }
}

/// The monitor for a desktop rect (exact match, else biggest overlap).
pub fn monitor_for_rect(rect: &Rect) -> Option<MonitorDesc> {
    best_monitor_for_rect(rect, &enumerate())
}

/// Current desktop rect of a monitor, `None` if it's gone.
pub fn monitor_rect(handle: u64) -> Option<Rect> {
    let _dpi = DpiScope::per_monitor_v2();
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(hmonitor(handle), &mut info) }
        .as_bool()
        .then(|| rect_from_win(&info.rcMonitor))
}

/// A monitor's work area (without the taskbar), `None` if it's gone.
pub fn work_area(handle: u64) -> Option<Rect> {
    let _dpi = DpiScope::per_monitor_v2();
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(hmonitor(handle), &mut info) }
        .as_bool()
        .then(|| rect_from_win(&info.rcWork))
}

pub fn primary() -> Option<MonitorDesc> {
    let all = enumerate();
    all.iter()
        .copied()
        .find(|m| m.primary)
        .or(all.first().copied())
}

/// Bounding rect of every monitor.
pub fn virtual_desktop() -> Rect {
    let _dpi = DpiScope::per_monitor_v2();
    unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}
