//! The engine's hidden message window, on its own thread:
//! - owns the global hotkey registrations (`RegisterHotKey` needs a message
//!   loop on the registering thread) and reports which ones failed;
//! - receives `WM_HOTKEY` and runs the action;
//! - receives `WM_ENDSESSION` at sign-out/shutdown so the engine can clean up.
//!
//! It's a hidden top-level window (message-only windows don't get the
//! end-session broadcast), never shown and owned by the engine process, so
//! it is never listed as a shareable source.

use std::cell::RefCell;
use std::io;
use std::sync::Arc;
use std::thread::JoinHandle;

use crossbeam_channel::bounded;
use parking_lot::Mutex;
use veil_protocol::{Check, HotkeyAction};
use windows::Win32::Foundation::{
    ERROR_HOTKEY_ALREADY_REGISTERED, HWND, LPARAM, LRESULT, WIN32_ERROR, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, TranslateMessage, WM_APP, WM_CLOSE,
    WM_DESTROY, WM_ENDSESSION, WM_HOTKEY, WM_QUERYENDSESSION, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::hotkeys::{ACTIONS, Hotkey, HotkeyControl, action_name, check_id};
use crate::winutil::{hwnd, hwnd_id};

const WM_APPLY_HOTKEYS: u32 = WM_APP + 1;

/// What the window thread calls back into.
pub struct Callbacks {
    pub on_hotkey: Box<dyn Fn(HotkeyAction) + Send>,
    pub on_registered: Box<dyn Fn(Vec<Check>) + Send>,
    pub on_end_session: Box<dyn Fn() + Send>,
}

type Pending = Arc<Mutex<Option<Vec<(HotkeyAction, Hotkey)>>>>;

struct WindowState {
    callbacks: Callbacks,
    pending: Pending,
    registered: Vec<i32>,
}

thread_local! {
    static STATE: RefCell<Option<WindowState>> = const { RefCell::new(None) };
}

/// Handle for re-registering hotkeys from any thread.
#[derive(Clone)]
pub struct HotkeyHandle {
    hwnd: u64,
    pending: Pending,
}

impl HotkeyControl for HotkeyHandle {
    fn apply(&self, bindings: Vec<(HotkeyAction, Hotkey)>) {
        *self.pending.lock() = Some(bindings);
        unsafe {
            let _ = PostMessageW(
                Some(hwnd(self.hwnd)),
                WM_APPLY_HOTKEYS,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

pub struct MessageWindow {
    hwnd: u64,
    pending: Pending,
    thread: Option<JoinHandle<()>>,
}

impl MessageWindow {
    pub fn spawn(callbacks: Callbacks) -> io::Result<Self> {
        let pending: Pending = Arc::new(Mutex::new(None));
        let (ready_tx, ready_rx) = bounded::<Result<u64, String>>(1);
        let p2 = pending.clone();
        let thread = std::thread::Builder::new()
            .name("veil-messages".into())
            .spawn(move || run(callbacks, p2, ready_tx))?;
        match ready_rx.recv() {
            Ok(Ok(h)) => Ok(Self {
                hwnd: h,
                pending,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(io::Error::other(e))
            }
            Err(_) => Err(io::Error::other("message thread died")),
        }
    }

    pub fn hotkeys(&self) -> HotkeyHandle {
        HotkeyHandle {
            hwnd: self.hwnd,
            pending: self.pending.clone(),
        }
    }

    pub fn hwnd(&self) -> u64 {
        self.hwnd
    }

    /// Unregister everything, destroy the window and join the thread.
    pub fn stop(mut self) {
        self.close();
    }

    fn close(&mut self) {
        unsafe {
            let _ = PostMessageW(Some(hwnd(self.hwnd)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for MessageWindow {
    fn drop(&mut self) {
        self.close();
    }
}

fn run(
    callbacks: Callbacks,
    pending: Pending,
    ready: crossbeam_channel::Sender<Result<u64, String>>,
) {
    let created = unsafe {
        let instance = match GetModuleHandleW(PCWSTR::null()) {
            Ok(m) => m.into(),
            Err(e) => {
                let _ = ready.send(Err(e.message()));
                return;
            }
        };
        let class = w!("VeilEngineMessageWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        };
        // Registering twice in one process fails harmlessly (tests).
        RegisterClassExW(&wc);
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("Veil Engine"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    };
    let window = match created {
        Ok(h) => h,
        Err(e) => {
            let _ = ready.send(Err(e.message()));
            return;
        }
    };
    STATE.with(|s| {
        *s.borrow_mut() = Some(WindowState {
            callbacks,
            pending,
            registered: Vec::new(),
        })
    });
    let _ = ready.send(Ok(hwnd_id(window)));
    let mut msg = MSG::default();
    unsafe {
        // 0 = WM_QUIT, -1 = error: both end the loop.
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    STATE.with(|s| s.borrow_mut().take());
}

fn hotkey_id(action: HotkeyAction) -> i32 {
    ACTIONS
        .iter()
        .position(|a| *a == action)
        .map_or(0, |i| i as i32 + 1)
}

fn unregister_all(window: HWND, state: &mut WindowState) {
    for id in state.registered.drain(..) {
        unsafe {
            let _ = UnregisterHotKey(Some(window), id);
        }
    }
}

fn apply(window: HWND, state: &mut WindowState) {
    let Some(bindings) = state.pending.lock().take() else {
        return;
    };
    unregister_all(window, state);
    let mut results = Vec::new();
    for (action, key) in bindings {
        let id = hotkey_id(action);
        let mods = HOT_KEY_MODIFIERS(key.modifiers()) | MOD_NOREPEAT;
        let r = unsafe { RegisterHotKey(Some(window), id, mods, u32::from(key.vk)) };
        let (ok, message) = match r {
            Ok(()) => {
                state.registered.push(id);
                (true, format!("{key} is ready"))
            }
            Err(e) if WIN32_ERROR::from_error(&e) == Some(ERROR_HOTKEY_ALREADY_REGISTERED) => {
                (false, format!("{key} is already used by another app"))
            }
            Err(_) => (false, format!("{key} couldn't be registered")),
        };
        if !ok {
            tracing::warn!(action = action_name(action), "hotkey not registered");
        }
        results.push(Check {
            id: check_id(action),
            ok,
            critical: false,
            message,
        });
    }
    (state.callbacks.on_registered)(results);
}

unsafe extern "system" fn wndproc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Callbacks may take the engine lock; they never re-enter this window
    // synchronously (re-registration is posted), so the RefCell borrow is safe.
    let handled = STATE.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else {
            return None;
        };
        let state = guard.as_mut()?;
        match msg {
            WM_APPLY_HOTKEYS => {
                apply(window, state);
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                let id = wparam.0 as i32;
                if id >= 1
                    && let Some(action) = ACTIONS.get(id as usize - 1)
                {
                    (state.callbacks.on_hotkey)(*action);
                }
                Some(LRESULT(0))
            }
            WM_QUERYENDSESSION => Some(LRESULT(1)),
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    (state.callbacks.on_end_session)();
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                unregister_all(window, state);
                None
            }
            _ => None,
        }
    });
    if let Some(r) = handled {
        return r;
    }
    match msg {
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(window);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkeys::parse_hotkey;
    use crossbeam_channel::unbounded;
    use std::time::Duration;

    fn spawn() -> (
        MessageWindow,
        crossbeam_channel::Receiver<HotkeyAction>,
        crossbeam_channel::Receiver<Vec<Check>>,
        crossbeam_channel::Receiver<()>,
    ) {
        let (htx, hrx) = unbounded();
        let (rtx, rrx) = unbounded();
        let (etx, erx) = unbounded();
        let w = MessageWindow::spawn(Callbacks {
            on_hotkey: Box::new(move |a| {
                let _ = htx.send(a);
            }),
            on_registered: Box::new(move |c| {
                let _ = rtx.send(c);
            }),
            on_end_session: Box::new(move || {
                let _ = etx.send(());
            }),
        })
        .unwrap();
        (w, hrx, rrx, erx)
    }

    #[test]
    fn registers_reports_conflicts_and_dispatches() {
        // An unusual combination nobody else is likely to own.
        let key = parse_hotkey("Ctrl+Alt+Shift+Win+F24").unwrap().unwrap();
        let (a, a_hot, a_reg, _a_end) = spawn();
        a.hotkeys().apply(vec![(HotkeyAction::Highlights, key)]);
        let first = a_reg.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(first.len(), 1);
        if !first[0].ok {
            // Something on this machine already owns it; nothing more to test.
            return;
        }
        assert_eq!(first[0].id, "hotkey.highlights");

        // A second window can't take the same combination.
        let (b, _b_hot, b_reg, _b_end) = spawn();
        b.hotkeys().apply(vec![(HotkeyAction::Panic, key)]);
        let second = b_reg.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!second[0].ok);
        assert!(second[0].message.contains("another app"));
        b.stop();

        // WM_HOTKEY runs the action.
        unsafe {
            PostMessageW(
                Some(hwnd(a.hwnd())),
                WM_HOTKEY,
                WPARAM(hotkey_id(HotkeyAction::Highlights) as usize),
                LPARAM(0),
            )
            .unwrap();
        }
        assert_eq!(
            a_hot.recv_timeout(Duration::from_secs(5)).unwrap(),
            HotkeyAction::Highlights
        );

        // Clearing releases the combination.
        a.hotkeys().apply(Vec::new());
        assert!(
            a_reg
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .is_empty()
        );
        a.stop();
    }

    #[test]
    fn end_session_is_reported() {
        let (w, _h, _r, end) = spawn();
        unsafe {
            PostMessageW(Some(hwnd(w.hwnd())), WM_ENDSESSION, WPARAM(1), LPARAM(0)).unwrap();
        }
        assert!(end.recv_timeout(Duration::from_secs(5)).is_ok());
        w.stop();
    }
}
