//! Small Win32 helpers shared by the sensing threads.

use std::collections::HashMap;

use veil_core::Rect;
use veil_core::scene::WindowId;
use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, InternalGetWindowText, IsWindow};
use windows::core::PWSTR;

pub fn hwnd(id: WindowId) -> HWND {
    HWND(id as usize as *mut core::ffi::c_void)
}

pub fn window_id(h: HWND) -> WindowId {
    h.0 as usize as WindowId
}

pub fn rect_from(r: RECT) -> Rect {
    Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

pub fn window_alive(id: WindowId) -> bool {
    unsafe { IsWindow(Some(hwnd(id))).as_bool() }
}

/// Physical-pixel coordinates for every Win32/UIA call made on this thread,
/// whatever the process default is (the engine itself is per-monitor v2).
pub fn per_monitor_dpi_for_thread() {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Window title without sending WM_GETTEXT (never blocks on hung windows).
/// The title may be private: never log it.
pub fn window_text(h: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { InternalGetWindowText(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// The AppUserModelID set on a window (its taskbar group), if any. Read
/// from the window's own properties: never blocks on the window's process.
/// Needs COM on the calling thread.
pub fn window_aumid(h: HWND) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(h).ok()?;
        let mut value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let text = PropVariantToStringAlloc(&value).ok().map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
            s
        });
        let _ = PropVariantClear(&mut value);
        text.filter(|s| !s.trim().is_empty())
    }
}

/// Lowercase executable file name of a process ("chrome.exe").
pub fn process_exe(pid: u32) -> Option<String> {
    let path = process_path(pid)?;
    let name = path.rsplit(['\\', '/']).next().unwrap_or(&path);
    Some(name.to_lowercase())
}

/// Full path of a process's executable. The user's own and possibly
/// private: compare it, never log it.
pub fn process_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let res = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        res.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Exe names by pid, refreshed when a pid leaves the window list (so a
/// reused pid is looked up again).
#[derive(Default)]
pub struct ProcessNames {
    names: HashMap<u32, String>,
}

impl ProcessNames {
    pub fn get(&mut self, pid: u32) -> String {
        self.names
            .entry(pid)
            .or_insert_with(|| process_exe(pid).unwrap_or_default())
            .clone()
    }

    /// Forget pids that no longer own any listed window.
    pub fn retain_pids(&mut self, live: &std::collections::HashSet<u32>) {
        self.names.retain(|pid, _| live.contains(pid));
    }
}

/// COM initialised for the multithreaded apartment on this thread.
pub struct ComGuard;

impl ComGuard {
    pub fn mta() -> Result<Self, String> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(ComGuard)
        } else {
            Err(format!("COM init failed ({:#010x})", hr.0 as u32))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}
