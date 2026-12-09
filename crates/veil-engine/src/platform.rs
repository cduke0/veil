//! Desktop queries the engine makes directly (not through veil-sense):
//! enumerating shareable sources for `sources.list`, Discord's client origin
//! for mapping DOM regions, and monitor geometry. Plus the one thing the
//! engine does to other apps' windows: minimizing the ones a safe-start
//! check found, when the user says "Hide it".
//!
//! Window titles returned by `windows()` go to the local user's source picker
//! only; they are never logged.

use veil_core::Rect;
use veil_core::config::ColorScheme;
use veil_protocol::{MonitorSource, ProcessKind, SourceList, WindowSource};

use crate::perf::ProcSample;

pub trait Platform: Send + Sync {
    /// Monitors in `EnumDisplayMonitors` order ("screen:<index>:0").
    fn monitors(&self) -> Vec<MonitorSource>;
    /// Shareable top-level windows, topmost first, minus Veil's own and `exclude`.
    fn windows(&self, exclude: &[u64]) -> Vec<WindowSource>;
    /// Desktop position of a window's client area (0,0).
    fn client_origin(&self, hwnd: u64) -> Option<(i32, i32)>;
    /// Visible bounds of a window.
    fn window_rect(&self, hwnd: u64) -> Option<Rect>;
    /// Bounds of the monitor a window is (mostly) on.
    fn monitor_of_window(&self, hwnd: u64) -> Option<Rect>;
    /// Bounding rect of all monitors.
    fn virtual_desktop(&self) -> Rect;
    /// Windows' app mode (Settings > Personalization > Colors), if it can
    /// be read.
    fn windows_scheme(&self) -> Option<ColorScheme> {
        None
    }
    /// The process that owns a window; `None` when it isn't a window (any
    /// more).
    fn window_pid(&self, hwnd: u64) -> Option<u32> {
        let _ = hwnd;
        None
    }
    /// Minimize a window without activating anything and without waiting
    /// on its app. False when it isn't a window (any more).
    fn minimize_window(&self, hwnd: u64) -> bool {
        let _ = hwnd;
        false
    }
    /// Where a browser shows pages: for each visible top-level window of
    /// `pid`, its biggest visible page widget (Chromium's
    /// `Chrome_RenderWidgetHostHWND`) and that widget's client area on the
    /// desktop. Geometry only.
    fn browser_pages(&self, pid: u32) -> Vec<BrowserPageArea> {
        let _ = pid;
        Vec::new()
    }
    /// A window's client area on the desktop.
    fn client_rect(&self, hwnd: u64) -> Option<Rect> {
        let _ = hwnd;
        None
    }
    /// DPI of the monitor a window is on (96 is 100%).
    fn window_dpi(&self, hwnd: u64) -> Option<u32> {
        let _ = hwnd;
        None
    }
    /// Every visible top-level window above `hwnd` right now, topmost ones
    /// included (cloaked ones and ones kept out of captures left out): its
    /// bounds and process. `None` when that can't be told.
    fn windows_above(&self, hwnd: u64) -> Option<Vec<(Rect, u32)>> {
        let _ = hwnd;
        None
    }
    /// CPU time and working set of these processes and every process they
    /// started (a root's tree never includes another root's), for the
    /// performance meter. Processes that can't be read are left out.
    fn process_samples(&self, roots: &[(ProcessKind, u32)]) -> Vec<ProcSample> {
        let _ = roots;
        Vec::new()
    }
}

/// One browser window's page area (see [`Platform::browser_pages`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserPageArea {
    /// The top-level window.
    pub window: u64,
    /// The page widget inside it.
    pub widget: u64,
    /// The widget's client area, desktop pixels.
    pub rect: Rect,
    /// The top-level window's visible bounds.
    pub window_rect: Rect,
}

/// The processes under `roots` in a process list of `(pid, parent pid)`:
/// each root first, then its descendants, never stepping into another root
/// (the engine can be the Veil app's child). `alive_since` gives a process's
/// creation time, `None` when it can't be read; a child created before its
/// "parent" has a reused parent pid and isn't one. At most `limit` in all.
pub fn process_tree(
    roots: &[(ProcessKind, u32)],
    list: &[(u32, u32)],
    mut alive_since: impl FnMut(u32) -> Option<u64>,
    limit: usize,
) -> Vec<(ProcessKind, u32, u64)> {
    let mut out: Vec<(ProcessKind, u32, u64)> = Vec::new();
    for &(kind, root) in roots {
        if out.iter().any(|(_, p, _)| *p == root) {
            continue;
        }
        let Some(created) = alive_since(root) else {
            continue;
        };
        out.push((kind, root, created));
        let mut stack = vec![(root, created)];
        while let Some((parent, parent_created)) = stack.pop() {
            for &(pid, ppid) in list {
                if ppid != parent
                    || pid == parent
                    || pid == 0
                    || roots.iter().any(|(_, r)| *r == pid)
                    || out.iter().any(|(_, p, _)| *p == pid)
                {
                    continue;
                }
                if out.len() >= limit {
                    return out;
                }
                let Some(c) = alive_since(pid) else { continue };
                if c < parent_created {
                    continue;
                }
                out.push((kind, pid, c));
                stack.push((pid, c));
            }
        }
    }
    out
}

pub fn source_list(p: &dyn Platform, exclude: &[u64]) -> SourceList {
    SourceList {
        monitors: p.monitors(),
        windows: p.windows(exclude),
    }
}

/// "screen:<n>:0" → n.
pub fn screen_index(source_id: &str) -> Option<usize> {
    let mut parts = source_id.split(':');
    match (parts.next(), parts.next()) {
        (Some("screen"), Some(n)) => n.parse().ok(),
        _ => None,
    }
}

/// "window:<hwnd>:0" → hwnd.
pub fn window_handle(source_id: &str) -> Option<u64> {
    let mut parts = source_id.split(':');
    match (parts.next(), parts.next()) {
        (Some("window"), Some(n)) => n.parse().ok(),
        _ => None,
    }
}

/// Monitors a stub platform reports when nothing real is available.
pub fn fallback_desktop() -> Rect {
    Rect::new(0, 0, 1920, 1080)
}

#[cfg(windows)]
pub use win::WinPlatform;

#[cfg(windows)]
mod win {
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};

    use veil_core::Rect;
    use veil_protocol::{MonitorSource, WindowSource};
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
        DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes,
        QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        ClientToScreen, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
        MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromWindow,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, GW_HWNDPREV, GW_OWNER, GWL_EXSTYLE, GetClassNameW,
        GetClientRect, GetSystemMetrics, GetWindow, GetWindowDisplayAffinity, GetWindowLongPtrW,
        GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
        MONITORINFOF_PRIMARY, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, SW_SHOWMINNOACTIVE, ShowWindowAsync, WDA_EXCLUDEFROMCAPTURE,
        WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };
    use windows::core::{BOOL, PWSTR};

    use super::{BrowserPageArea, Platform};
    use crate::perf::ProcSample;
    use crate::winutil::{OwnedHandle, from_wide, hwnd, hwnd_id};
    use veil_protocol::ProcessKind;

    /// Most processes the performance meter reads per sample.
    const MAX_PROCESSES: usize = 64;
    /// Most windows `windows_above` walks past before giving up.
    const MAX_ABOVE: usize = 2048;

    /// Shell surfaces that are never worth sharing on their own.
    const SHELL_CLASSES: &[&str] = &[
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
    ];

    /// Veil's own executables (the app, the engine).
    const OWN_EXES: &[&str] = &["veil.exe", "veil-engine.exe"];

    #[derive(Debug, Default, Clone, Copy)]
    pub struct WinPlatform;

    fn rect_of(r: RECT) -> Rect {
        Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
    }

    unsafe extern "system" fn collect_monitor(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let list = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
        list.push(hmon);
        BOOL(1)
    }

    unsafe extern "system" fn collect_window(h: HWND, data: LPARAM) -> BOOL {
        let list = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
        list.push(h);
        BOOL(1)
    }

    /// A window's client area on the desktop.
    fn client_rect_of(h: HWND) -> Option<Rect> {
        let mut r = RECT::default();
        unsafe { GetClientRect(h, &mut r) }.ok()?;
        let mut pt = POINT { x: 0, y: 0 };
        if !unsafe { ClientToScreen(h, &mut pt) }.as_bool() {
            return None;
        }
        Some(Rect::new(pt.x, pt.y, r.right - r.left, r.bottom - r.top))
    }

    fn monitor_info(hmon: HMONITOR) -> Option<MONITORINFOEXW> {
        let mut info: MONITORINFOEXW = unsafe { zeroed() };
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let ok =
            unsafe { GetMonitorInfoW(hmon, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) };
        ok.as_bool().then_some(info)
    }

    /// GDI device name ("\\.\DISPLAY1") → monitor model ("DELL U2720Q").
    fn friendly_names() -> HashMap<String, String> {
        let mut out = HashMap::new();
        let (mut npaths, mut nmodes) = (0u32, 0u32);
        unsafe {
            if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut npaths, &mut nmodes).is_err()
            {
                return out;
            }
            let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![zeroed(); npaths as usize];
            let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![zeroed(); nmodes as usize];
            if QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut npaths,
                paths.as_mut_ptr(),
                &mut nmodes,
                modes.as_mut_ptr(),
                None,
            )
            .is_err()
            {
                return out;
            }
            paths.truncate(npaths as usize);
            for p in paths {
                let mut src: DISPLAYCONFIG_SOURCE_DEVICE_NAME = zeroed();
                src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
                src.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
                src.header.adapterId = p.sourceInfo.adapterId;
                src.header.id = p.sourceInfo.id;
                if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                    continue;
                }
                let mut tgt: DISPLAYCONFIG_TARGET_DEVICE_NAME = zeroed();
                tgt.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
                tgt.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
                tgt.header.adapterId = p.targetInfo.adapterId;
                tgt.header.id = p.targetInfo.id;
                if DisplayConfigGetDeviceInfo(&mut tgt.header) != 0 {
                    continue;
                }
                let name = from_wide(&tgt.monitorFriendlyDeviceName);
                if !name.trim().is_empty() {
                    out.insert(from_wide(&src.viewGdiDeviceName), name.trim().to_string());
                }
            }
        }
        out
    }

    fn frame_bounds(h: HWND) -> Option<Rect> {
        let mut r = RECT::default();
        let dwm = unsafe {
            DwmGetWindowAttribute(
                h,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut r as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
        };
        if dwm.is_err() && unsafe { GetWindowRect(h, &mut r) }.is_err() {
            return None;
        }
        Some(rect_of(r))
    }

    fn cloaked(h: HWND) -> bool {
        let mut v: u32 = 0;
        unsafe {
            DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut v as *mut u32 as *mut c_void, 4).is_ok()
                && v != 0
        }
    }

    fn window_text(h: HWND) -> String {
        let mut buf = [0u16; 512];
        let n = unsafe { GetWindowTextW(h, &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    fn class_name(h: HWND) -> String {
        let mut buf = [0u16; 256];
        let n = unsafe { GetClassNameW(h, &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    fn filetime(t: FILETIME) -> u64 {
        (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
    }

    /// (pid, parent pid) of every process.
    fn process_list() -> Vec<(u32, u32)> {
        let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            return Vec::new();
        };
        let snap = OwnedHandle::new(snap);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut out = Vec::new();
        if unsafe { Process32FirstW(snap.raw(), &mut entry) }.is_ok() {
            loop {
                out.push((entry.th32ProcessID, entry.th32ParentProcessID));
                if out.len() >= 65_536 || unsafe { Process32NextW(snap.raw(), &mut entry) }.is_err()
                {
                    break;
                }
            }
        }
        out
    }

    /// Creation time (FILETIME units), CPU time (µs) and working set of a
    /// process, if it can be opened.
    fn read_process(pid: u32) -> Option<(u64, u64, u64)> {
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let h = OwnedHandle::new(h);
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        unsafe { GetProcessTimes(h.raw(), &mut created, &mut exited, &mut kernel, &mut user) }
            .ok()?;
        let mut mem = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        let working_set = if unsafe { K32GetProcessMemoryInfo(h.raw(), &mut mem, mem.cb) }.as_bool()
        {
            mem.WorkingSetSize as u64
        } else {
            0
        };
        let cpu_us = filetime(kernel).saturating_add(filetime(user)) / 10;
        Some((filetime(created), cpu_us, working_set))
    }

    /// Lowercase exe file name of a process.
    pub fn process_exe(pid: u32) -> Option<String> {
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let h = OwnedHandle::new(h);
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                h.raw(),
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut size,
            )
        }
        .ok()?;
        let path = String::from_utf16_lossy(&buf[..size as usize]);
        path.rsplit(['\\', '/'])
            .next()
            .map(|s| s.to_ascii_lowercase())
    }

    impl Platform for WinPlatform {
        fn process_samples(&self, roots: &[(ProcessKind, u32)]) -> Vec<ProcSample> {
            let list = process_list();
            let mut read: HashMap<u32, (u64, u64, u64)> = HashMap::new();
            let tree = super::process_tree(
                roots,
                &list,
                |pid| {
                    let p = read_process(pid)?;
                    read.insert(pid, p);
                    Some(p.0)
                },
                MAX_PROCESSES,
            );
            tree.into_iter()
                .filter_map(|(kind, pid, created)| {
                    let (_, cpu_us, working_set) = *read.get(&pid)?;
                    Some(ProcSample {
                        kind,
                        pid,
                        created,
                        cpu_us,
                        working_set,
                    })
                })
                .collect()
        }

        fn windows_scheme(&self) -> Option<veil_core::config::ColorScheme> {
            use veil_core::config::ColorScheme;
            use veil_inject::registry::{Registry, WinRegistry};
            let light = WinRegistry::current_user().get_dword(
                r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                "AppsUseLightTheme",
            )?;
            Some(if light == 0 {
                ColorScheme::Dark
            } else {
                ColorScheme::Light
            })
        }

        fn monitors(&self) -> Vec<MonitorSource> {
            let mut list: Vec<HMONITOR> = Vec::new();
            unsafe {
                let _ = EnumDisplayMonitors(
                    None,
                    None,
                    Some(collect_monitor),
                    LPARAM(&mut list as *mut Vec<HMONITOR> as isize),
                );
            }
            let names = friendly_names();
            list.into_iter()
                .enumerate()
                .filter_map(|(i, hmon)| {
                    let info = monitor_info(hmon)?;
                    let device = from_wide(&info.szDevice);
                    let name = match names.get(&device) {
                        Some(model) => format!("Display {} ({model})", i + 1),
                        None => format!("Display {}", i + 1),
                    };
                    Some(MonitorSource {
                        source_id: format!("screen:{i}:0"),
                        name,
                        rect: rect_of(info.monitorInfo.rcMonitor),
                        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                    })
                })
                .collect()
        }

        fn windows(&self, exclude: &[u64]) -> Vec<WindowSource> {
            let mut list: Vec<HWND> = Vec::new();
            unsafe {
                let _ = EnumWindows(
                    Some(collect_window),
                    LPARAM(&mut list as *mut Vec<HWND> as isize),
                );
            }
            let own_pid = std::process::id();
            let mut out = Vec::new();
            for h in list {
                let id = hwnd_id(h);
                if exclude.contains(&id) || !unsafe { IsWindowVisible(h) }.as_bool() {
                    continue;
                }
                let mut pid = 0u32;
                unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
                if pid == own_pid {
                    continue;
                }
                let ex = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32;
                let app_window = ex & WS_EX_APPWINDOW.0 != 0;
                if ex & WS_EX_TOOLWINDOW.0 != 0 && !app_window {
                    continue;
                }
                let owned = unsafe { GetWindow(h, GW_OWNER) }
                    .map(|o| !o.0.is_null())
                    .unwrap_or(false);
                if owned && !app_window {
                    continue;
                }
                if cloaked(h) {
                    continue;
                }
                let mut affinity = 0u32;
                if unsafe { GetWindowDisplayAffinity(h, &mut affinity) }.is_ok()
                    && affinity == WDA_EXCLUDEFROMCAPTURE.0
                {
                    continue;
                }
                let class = class_name(h);
                if SHELL_CLASSES.contains(&class.as_str()) {
                    continue;
                }
                let title = window_text(h);
                if title.trim().is_empty() {
                    continue;
                }
                let exe = process_exe(pid).unwrap_or_default();
                if OWN_EXES.contains(&exe.as_str()) {
                    continue;
                }
                let Some(rect) = frame_bounds(h) else {
                    continue;
                };
                out.push(WindowSource {
                    source_id: format!("window:{id}:0"),
                    title,
                    exe,
                    rect,
                });
            }
            out
        }

        fn client_origin(&self, id: u64) -> Option<(i32, i32)> {
            let h = hwnd(id);
            if id == 0 || !unsafe { IsWindow(Some(h)) }.as_bool() {
                return None;
            }
            let mut pt = POINT { x: 0, y: 0 };
            unsafe { ClientToScreen(h, &mut pt) }
                .as_bool()
                .then_some((pt.x, pt.y))
        }

        fn window_rect(&self, id: u64) -> Option<Rect> {
            let h = hwnd(id);
            if id == 0 || !unsafe { IsWindow(Some(h)) }.as_bool() {
                return None;
            }
            frame_bounds(h)
        }

        fn monitor_of_window(&self, id: u64) -> Option<Rect> {
            let h = hwnd(id);
            if id == 0 || !unsafe { IsWindow(Some(h)) }.as_bool() {
                return None;
            }
            let hmon = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
            monitor_info(hmon).map(|i| rect_of(i.monitorInfo.rcMonitor))
        }

        fn browser_pages(&self, pid: u32) -> Vec<BrowserPageArea> {
            let mut tops: Vec<HWND> = Vec::new();
            unsafe {
                let _ = EnumWindows(
                    Some(collect_window),
                    LPARAM(&mut tops as *mut Vec<HWND> as isize),
                );
            }
            let mut out = Vec::new();
            for top in tops {
                let mut owner = 0u32;
                unsafe { GetWindowThreadProcessId(top, Some(&mut owner)) };
                if owner != pid || !unsafe { IsWindowVisible(top) }.as_bool() {
                    continue;
                }
                let Some(window_rect) = frame_bounds(top) else {
                    continue;
                };
                let mut children: Vec<HWND> = Vec::new();
                unsafe {
                    let _ = EnumChildWindows(
                        Some(top),
                        Some(collect_window),
                        LPARAM(&mut children as *mut Vec<HWND> as isize),
                    );
                }
                let best = children
                    .into_iter()
                    .filter(|&c| {
                        unsafe { IsWindowVisible(c) }.as_bool()
                            && class_name(c) == "Chrome_RenderWidgetHostHWND"
                    })
                    .filter_map(|c| client_rect_of(c).map(|r| (c, r)))
                    .filter(|(_, r)| !r.is_empty())
                    .max_by_key(|(_, r)| r.area());
                if let Some((widget, rect)) = best {
                    out.push(BrowserPageArea {
                        window: hwnd_id(top),
                        widget: hwnd_id(widget),
                        rect,
                        window_rect,
                    });
                }
            }
            out
        }

        fn client_rect(&self, id: u64) -> Option<Rect> {
            let h = hwnd(id);
            if id == 0 || !unsafe { IsWindow(Some(h)) }.as_bool() {
                return None;
            }
            client_rect_of(h)
        }

        fn window_dpi(&self, id: u64) -> Option<u32> {
            let h = hwnd(id);
            if id == 0 || !unsafe { IsWindow(Some(h)) }.as_bool() {
                return None;
            }
            let dpi = unsafe { GetDpiForWindow(h) };
            (dpi != 0).then_some(dpi)
        }

        fn windows_above(&self, id: u64) -> Option<Vec<(Rect, u32)>> {
            let mut cur = hwnd(id);
            if id == 0 || !unsafe { IsWindow(Some(cur)) }.as_bool() {
                return None;
            }
            let mut out = Vec::new();
            for _ in 0..MAX_ABOVE {
                let prev = match unsafe { GetWindow(cur, GW_HWNDPREV) } {
                    Ok(p) if !p.0.is_null() => p,
                    // The top of the z-order (no error set), else unknown.
                    Ok(_) => return Some(out),
                    Err(e) => return e.code().is_ok().then_some(out),
                };
                cur = prev;
                if !unsafe { IsWindowVisible(cur) }.as_bool() || cloaked(cur) {
                    continue;
                }
                let mut affinity = 0u32;
                if unsafe { GetWindowDisplayAffinity(cur, &mut affinity) }.is_ok()
                    && affinity == WDA_EXCLUDEFROMCAPTURE.0
                {
                    continue;
                }
                // The whole window rect, shadow and invisible borders too.
                let mut r = RECT::default();
                unsafe { GetWindowRect(cur, &mut r) }.ok()?;
                let rect = rect_of(r);
                if rect.is_empty() {
                    continue;
                }
                let mut pid = 0u32;
                unsafe { GetWindowThreadProcessId(cur, Some(&mut pid)) };
                out.push((rect, pid));
            }
            None
        }

        fn window_pid(&self, id: u64) -> Option<u32> {
            let h = hwnd(id);
            if id == 0 || !unsafe { IsWindow(Some(h)) }.as_bool() {
                return None;
            }
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
            (pid != 0).then_some(pid)
        }

        fn minimize_window(&self, id: u64) -> bool {
            let h = hwnd(id);
            if id == 0 || !unsafe { IsWindow(Some(h)) }.as_bool() {
                return false;
            }
            // Posted, so an app that doesn't answer can't hold the engine
            // up; "no activate" keeps the user's focus where it is.
            unsafe { ShowWindowAsync(h, SW_SHOWMINNOACTIVE) }.as_bool()
        }

        fn virtual_desktop(&self) -> Rect {
            let r = unsafe {
                Rect::new(
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                    GetSystemMetrics(SM_CXVIRTUALSCREEN),
                    GetSystemMetrics(SM_CYVIRTUALSCREEN),
                )
            };
            if r.is_empty() {
                super::fallback_desktop()
            } else {
                r
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
        };
        use windows::core::w;

        #[test]
        fn monitors_are_listed_with_one_primary() {
            let m = WinPlatform.monitors();
            if m.is_empty() {
                return; // headless session
            }
            assert_eq!(m.iter().filter(|m| m.primary).count(), 1);
            for (i, mon) in m.iter().enumerate() {
                assert_eq!(mon.source_id, format!("screen:{i}:0"));
                assert!(mon.name.starts_with("Display "));
                assert!(!mon.rect.is_empty());
            }
            let vd = WinPlatform.virtual_desktop();
            assert!(m.iter().all(|mon| vd.contains(&mon.rect)));
        }

        #[test]
        fn windows_exclude_our_own_process() {
            // A titled popup owned by this process must never be listed.
            let h = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("veil engine test window"),
                    WS_POPUP,
                    123,
                    45,
                    10,
                    10,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .unwrap();
            let listed = WinPlatform.windows(&[]);
            assert!(
                listed
                    .iter()
                    .all(|w| w.source_id != format!("window:{}:0", hwnd_id(h)))
            );
            assert!(listed.iter().all(|w| w.source_id.starts_with("window:")));
            // Client origin of a borderless popup is its position.
            assert_eq!(WinPlatform.client_origin(hwnd_id(h)), Some((123, 45)));
            assert_eq!(WinPlatform.window_pid(hwnd_id(h)), Some(std::process::id()));
            assert!(WinPlatform.window_rect(hwnd_id(h)).is_some());
            assert!(WinPlatform.monitor_of_window(hwnd_id(h)).is_some());
            unsafe { DestroyWindow(h).unwrap() };
            assert_eq!(WinPlatform.client_origin(hwnd_id(h)), None);
            assert_eq!(WinPlatform.client_origin(0), None);
            // A window that's gone is never minimized (nor is handle 0).
            assert_eq!(WinPlatform.window_pid(hwnd_id(h)), None);
            assert!(!WinPlatform.minimize_window(hwnd_id(h)));
            assert!(!WinPlatform.minimize_window(0));
        }

        #[test]
        fn own_exe_name_is_found() {
            let exe = process_exe(std::process::id()).unwrap();
            assert!(exe.ends_with(".exe"));
        }

        #[test]
        fn this_process_can_be_measured() {
            let me = std::process::id();
            let samples = WinPlatform.process_samples(&[(ProcessKind::Engine, me)]);
            let own = samples.iter().find(|s| s.pid == me).unwrap();
            assert_eq!(own.kind, ProcessKind::Engine);
            assert!(own.working_set > 0);
            assert!(own.created > 0);
            // Burn a little CPU: the reading goes up.
            let mut x = 0u64;
            for i in 0..5_000_000u64 {
                x = x.wrapping_mul(31).wrapping_add(i);
            }
            std::hint::black_box(x);
            let again = WinPlatform.process_samples(&[(ProcessKind::Engine, me)]);
            let later = again.iter().find(|s| s.pid == me).unwrap();
            assert!(later.cpu_us >= own.cpu_us);
            assert_eq!(later.created, own.created);
            // A pid that isn't there is left out.
            assert!(
                WinPlatform
                    .process_samples(&[(ProcessKind::App, 0)])
                    .is_empty()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_trees_follow_children_but_not_other_roots_or_reused_pids() {
        use ProcessKind::{App, Engine};
        // 100 = Veil.exe, which started 200 (WebView2) and the engine 300;
        // 200 started 201 and 202; 400 is unrelated; 500 claims 100 as its
        // parent but is older than it (a reused pid).
        let list = [
            (100, 1),
            (200, 100),
            (201, 200),
            (202, 200),
            (300, 100),
            (301, 300),
            (400, 1),
            (500, 100),
        ];
        let created = |pid: u32| match pid {
            500 => Some(5),
            999 => None,
            p => Some(1_000 + u64::from(p)),
        };
        let tree = process_tree(&[(Engine, 300), (App, 100)], &list, created, 64);
        let pids: Vec<(ProcessKind, u32)> = tree.iter().map(|(k, p, _)| (*k, *p)).collect();
        assert_eq!(
            pids,
            vec![
                (Engine, 300),
                (Engine, 301),
                (App, 100),
                (App, 200),
                (App, 201),
                (App, 202)
            ]
        );
        assert_eq!(tree[0].2, 1_300);
        // A root that can't be read is skipped; the limit holds.
        assert!(process_tree(&[(App, 999)], &list, created, 64).is_empty());
        assert_eq!(process_tree(&[(App, 100)], &list, created, 2).len(), 2);
        // The same root twice counts once.
        assert_eq!(
            process_tree(&[(App, 400), (App, 400)], &list, created, 64).len(),
            1
        );
    }

    #[test]
    fn source_id_parsing() {
        assert_eq!(screen_index("screen:2:0"), Some(2));
        assert_eq!(screen_index("screen:x:0"), None);
        assert_eq!(screen_index("window:2:0"), None);
        assert_eq!(window_handle("window:123456:0"), Some(123_456));
        assert_eq!(window_handle("screen:1:0"), None);
        assert_eq!(window_handle("garbage"), None);
    }
}
