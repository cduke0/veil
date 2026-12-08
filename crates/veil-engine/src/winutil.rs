//! Small Win32 helpers shared by the pipe server, the message window, the
//! repair watcher and `main`.

use std::ffi::c_void;
use std::io;
use std::sync::OnceLock;

use crossbeam_channel::Sender;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, WAIT_OBJECT_0, WIN32_ERROR,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForSingleObject,
};
use windows::core::{BOOL, PCWSTR};

/// NUL-terminated UTF-16.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// UTF-16 buffer up to the first NUL.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn hwnd(v: u64) -> HWND {
    HWND(v as usize as *mut c_void)
}

pub fn hwnd_id(h: HWND) -> u64 {
    h.0 as usize as u64
}

/// Convert a `windows` error to `io::Error`, keeping the Win32 code.
pub fn io_err(e: windows::core::Error) -> io::Error {
    match WIN32_ERROR::from_error(&e) {
        Some(code) => io::Error::from_raw_os_error(code.0 as i32),
        None => io::Error::other(e.message()),
    }
}

/// A kernel handle closed on drop.
#[derive(Debug)]
pub struct OwnedHandle(HANDLE);

// Kernel handles can be used from any thread.
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    pub fn new(h: HANDLE) -> Self {
        Self(h)
    }

    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// A Win32 event object.
#[derive(Debug)]
pub struct Event(OwnedHandle);

impl Event {
    /// Unnamed event.
    pub fn new(manual_reset: bool) -> io::Result<Self> {
        let h =
            unsafe { CreateEventW(None, manual_reset, false, PCWSTR::null()) }.map_err(io_err)?;
        Ok(Self(OwnedHandle::new(h)))
    }

    /// Named manual-reset event (created if it doesn't exist).
    pub fn named(name: &str) -> io::Result<Self> {
        let w = wide(name);
        let h = unsafe { CreateEventW(None, true, false, PCWSTR(w.as_ptr())) }.map_err(io_err)?;
        Ok(Self(OwnedHandle::new(h)))
    }

    /// Signal an existing named event (used to ask an engine to shut down).
    pub fn signal_named(name: &str) -> io::Result<()> {
        let w = wide(name);
        let h =
            unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(w.as_ptr())) }.map_err(io_err)?;
        let h = OwnedHandle::new(h);
        unsafe { SetEvent(h.raw()) }.map_err(io_err)
    }

    pub fn raw(&self) -> HANDLE {
        self.0.raw()
    }

    pub fn set(&self) {
        unsafe {
            let _ = SetEvent(self.raw());
        }
    }

    /// Wait up to `ms`; true if signalled.
    pub fn wait(&self, ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.raw(), ms) == WAIT_OBJECT_0 }
    }
}

/// Holds the per-session single-instance mutex.
#[derive(Debug)]
pub struct SingleInstance(#[allow(dead_code)] OwnedHandle);

impl SingleInstance {
    /// `Ok(None)` if another engine already holds `name`.
    pub fn acquire(name: &str) -> io::Result<Option<Self>> {
        let w = wide(name);
        let h = unsafe { CreateMutexW(None, true, PCWSTR(w.as_ptr())) }.map_err(io_err)?;
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let h = OwnedHandle::new(h);
        if existed { Ok(None) } else { Ok(Some(Self(h))) }
    }
}

/// Per-monitor DPI awareness v2 for the whole process (before any window).
pub fn set_dpi_awareness() {
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    if unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.is_err()
    {
        // Already set (e.g. by the manifest) or unsupported: nothing to do.
        tracing::debug!("DPI awareness was already set");
    }
}

/// Let `--help` / `--version` print when started from a terminal even though
/// release builds use the Windows subsystem.
pub fn attach_parent_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

static CTRL_TX: OnceLock<Sender<()>> = OnceLock::new();

unsafe extern "system" fn on_console_ctrl(_kind: u32) -> BOOL {
    if let Some(tx) = CTRL_TX.get() {
        let _ = tx.try_send(());
    }
    BOOL(1)
}

/// Ctrl+C / console close → `tx`.
pub fn on_console_close(tx: Sender<()>) {
    use windows::Win32::System::Console::SetConsoleCtrlHandler;
    if CTRL_TX.set(tx).is_ok() {
        unsafe {
            let _ = SetConsoleCtrlHandler(Some(on_console_ctrl), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_round_trip() {
        let w = wide("veil");
        assert_eq!(w.last(), Some(&0));
        assert_eq!(from_wide(&w), "veil");
        assert_eq!(from_wide(&[0x61, 0, 0x62]), "a");
    }

    #[test]
    fn events_signal() {
        let e = Event::new(true).unwrap();
        assert!(!e.wait(0));
        e.set();
        assert!(e.wait(0));
    }

    #[test]
    fn named_events_and_single_instance() {
        let tag = crate::random_hex(8);
        let ev_name = format!("Local\\VeilEngineTest.Ev.{tag}");
        let ev = Event::named(&ev_name).unwrap();
        Event::signal_named(&ev_name).unwrap();
        assert!(ev.wait(1000));

        let m = format!("Local\\VeilEngineTest.Mutex.{tag}");
        let first = SingleInstance::acquire(&m).unwrap();
        assert!(first.is_some());
        assert!(SingleInstance::acquire(&m).unwrap().is_none());
        drop(first);
        assert!(SingleInstance::acquire(&m).unwrap().is_some());
    }
}
