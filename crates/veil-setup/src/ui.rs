//! Renders the wizard as a native task dialog (Common Controls v6): command
//! links, a progress page, page-to-page navigation in one window. Falls back
//! to message boxes if task dialogs aren't available (no manifest).

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, S_FALSE, S_OK, WPARAM};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_COMMON_BUTTON_FLAGS, TASKDIALOG_FLAGS, TASKDIALOGCONFIG,
    TD_ERROR_ICON, TD_WARNING_ICON, TDCBF_CANCEL_BUTTON, TDCBF_CLOSE_BUTTON, TDE_CONTENT,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER, TDF_SHOW_PROGRESS_BAR,
    TDF_USE_COMMAND_LINKS, TDF_VERIFICATION_FLAG_CHECKED, TDM_ENABLE_BUTTON, TDM_NAVIGATE_PAGE,
    TDM_SET_ELEMENT_TEXT, TDM_SET_PROGRESS_BAR_POS, TDN_BUTTON_CLICKED, TDN_CREATED, TDN_NAVIGATED,
    TDN_TIMER, TDN_VERIFICATION_CLICKED,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ICON_BIG, ICON_SMALL, IDYES, LoadIconW, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION,
    MB_OK, MB_YESNO, MESSAGEBOX_STYLE, MessageBoxW, SendMessageW, WM_SETICON,
};
use windows_core::{BOOL, HRESULT, HSTRING, PCWSTR, s, w};

use crate::flow::SetupEnv;
use crate::wizard::{Action, Common, ID_CANCEL, Icon, Mode, PageSpec, Stage, Wizard};

const TITLE: &str = "Veil Setup";
/// Dialog width in dialog units, so pages don't jump around.
const WIDTH: u32 = 270;

type TaskDialogIndirectFn =
    unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut BOOL) -> HRESULT;

fn task_dialog_indirect() -> Option<TaskDialogIndirectFn> {
    // SAFETY: loading a system DLL and looking up a documented export. With
    // our manifest this resolves to Common Controls v6.
    unsafe {
        let lib = LoadLibraryW(w!("comctl32.dll")).ok()?;
        let f = GetProcAddress(lib, s!("TaskDialogIndirect"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            TaskDialogIndirectFn,
        >(f))
    }
}

fn instance() -> HINSTANCE {
    // SAFETY: the current module's handle.
    unsafe {
        GetModuleHandleW(PCWSTR::null())
            .map(Into::into)
            .unwrap_or_default()
    }
}

/// Our icon resource (ID 1), if the build embedded one.
fn has_app_icon() -> bool {
    // SAFETY: loading a resource by ordinal from our own module.
    unsafe { LoadIconW(Some(instance()), PCWSTR(1 as _)).is_ok() }
}

/// A page's config plus every buffer it points into. Boxed and kept alive
/// for the life of the dialog, so the pointers stay valid.
struct Page {
    _strings: Vec<HSTRING>,
    _buttons: Vec<TASKDIALOG_BUTTON>,
    config: TASKDIALOGCONFIG,
}

impl Page {
    fn build(spec: &PageSpec, data: isize, app_icon: bool) -> Box<Self> {
        let mut strings: Vec<HSTRING> = Vec::new();
        let mut keep = |s: &str| -> PCWSTR {
            let h = HSTRING::from(s);
            let p = PCWSTR(h.as_ptr());
            strings.push(h);
            p
        };
        let title = keep(TITLE);
        let instruction = keep(&spec.instruction);
        let content = keep(&spec.content);
        let buttons: Vec<TASKDIALOG_BUTTON> = spec
            .buttons
            .iter()
            .map(|(id, text)| TASKDIALOG_BUTTON {
                nButtonID: *id,
                pszButtonText: keep(text),
            })
            .collect();
        let verification = spec.verification.as_ref().map(|(t, _)| keep(t));
        let expanded = spec.expanded.as_deref().map(&mut keep);
        let footer = spec.footer.as_deref().map(&mut keep);
        let (show, hide) = (keep("Show details"), keep("Hide details"));

        let mut flags: TASKDIALOG_FLAGS = TDF_ALLOW_DIALOG_CANCELLATION | TDF_CALLBACK_TIMER;
        if spec.command_links {
            flags |= TDF_USE_COMMAND_LINKS;
        }
        if spec.progress {
            flags |= TDF_SHOW_PROGRESS_BAR;
        }
        if spec.verification.as_ref().is_some_and(|(_, on)| *on) {
            flags |= TDF_VERIFICATION_FLAG_CHECKED;
        }
        let mut common = TASKDIALOG_COMMON_BUTTON_FLAGS(0);
        for c in &spec.common {
            common |= match c {
                Common::Cancel => TDCBF_CANCEL_BUTTON,
                Common::Close => TDCBF_CLOSE_BUTTON,
            };
        }
        if spec.buttons.is_empty() && spec.common.is_empty() {
            common = TDCBF_CLOSE_BUTTON;
        }
        let main_icon = match spec.icon {
            Icon::App if app_icon => PCWSTR(1 as _),
            Icon::App => PCWSTR::null(),
            Icon::Error => TD_ERROR_ICON,
            Icon::Warning => TD_WARNING_ICON,
        };

        let mut config = TASKDIALOGCONFIG {
            cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
            hInstance: instance(),
            dwFlags: flags,
            dwCommonButtons: common,
            pszWindowTitle: title,
            pszMainInstruction: instruction,
            pszContent: content,
            cButtons: buttons.len() as u32,
            pButtons: buttons.as_ptr(),
            nDefaultButton: spec.default_button,
            pszVerificationText: verification.unwrap_or(PCWSTR::null()),
            pszExpandedInformation: expanded.unwrap_or(PCWSTR::null()),
            pszExpandedControlText: hide,
            pszCollapsedControlText: show,
            pszFooter: footer.unwrap_or(PCWSTR::null()),
            pfCallback: Some(callback),
            lpCallbackData: data,
            cxWidth: WIDTH,
            ..Default::default()
        };
        config.Anonymous1.pszMainIcon = main_icon;
        Box::new(Self {
            _strings: strings,
            _buttons: buttons,
            config,
        })
    }
}

/// Everything the callback needs. Wizard logic is borrowed only briefly, and
/// never while a message is being sent (the callback re-enters).
struct Ui {
    wizard: RefCell<Wizard>,
    /// Boxed so each config keeps its address while the dialog uses it.
    #[allow(clippy::vec_box)]
    pages: RefCell<Vec<Box<Page>>>,
    status_text: RefCell<HSTRING>,
    hwnd: Cell<HWND>,
    app_icon: bool,
}

impl Ui {
    fn data(&self) -> isize {
        self as *const Ui as isize
    }

    fn send(&self, msg: u32, wparam: usize, lparam: isize) {
        // SAFETY: messages to our own dialog window with valid arguments.
        unsafe {
            SendMessageW(
                self.hwnd.get(),
                msg,
                Some(WPARAM(wparam)),
                Some(LPARAM(lparam)),
            );
        }
    }

    fn apply(&self, action: Action) -> HRESULT {
        match action {
            Action::Nothing => S_OK,
            Action::Block => S_FALSE,
            Action::Close => S_OK,
            Action::Navigate(spec) => {
                let page = Page::build(&spec, self.data(), self.app_icon);
                let ptr = &page.config as *const TASKDIALOGCONFIG as isize;
                self.pages.borrow_mut().push(page);
                self.send(TDM_NAVIGATE_PAGE.0 as u32, 0, ptr);
                S_FALSE
            }
            Action::Progress(percent, message) => {
                self.send(TDM_SET_PROGRESS_BAR_POS.0 as u32, percent as usize, 0);
                let text = HSTRING::from(message.as_str());
                let ptr = text.as_ptr() as isize;
                *self.status_text.borrow_mut() = text;
                self.send(TDM_SET_ELEMENT_TEXT.0 as u32, TDE_CONTENT.0 as usize, ptr);
                S_OK
            }
        }
    }

    fn on_navigated(&self) {
        let working = self.wizard.borrow().stage == Stage::Working;
        if working {
            // No cancelling halfway through: the button is there but greyed out.
            self.send(TDM_ENABLE_BUTTON.0 as u32, ID_CANCEL as usize, 0);
        }
    }

    fn set_window_icon(&self) {
        if !self.app_icon {
            return;
        }
        // SAFETY: loading our own icon resource and handing it to our window.
        unsafe {
            if let Ok(icon) = LoadIconW(Some(instance()), PCWSTR(1 as _)) {
                for kind in [ICON_BIG, ICON_SMALL] {
                    SendMessageW(
                        self.hwnd.get(),
                        WM_SETICON,
                        Some(WPARAM(kind as usize)),
                        Some(LPARAM(icon.0 as isize)),
                    );
                }
            }
        }
    }

    fn handle(&self, msg: i32, wparam: WPARAM) -> HRESULT {
        if msg == TDN_CREATED.0 {
            self.set_window_icon();
            self.on_navigated();
        } else if msg == TDN_NAVIGATED.0 {
            self.on_navigated();
        } else if msg == TDN_BUTTON_CLICKED.0 {
            let action = self.wizard.borrow_mut().button(wparam.0 as i32);
            return self.apply(action);
        } else if msg == TDN_VERIFICATION_CLICKED.0 {
            self.wizard.borrow_mut().verification(wparam.0 != 0);
        } else if msg == TDN_TIMER.0 {
            let action = self.wizard.borrow_mut().tick();
            return self.apply(action);
        }
        S_OK
    }
}

unsafe extern "system" fn callback(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    _lparam: LPARAM,
    data: isize,
) -> HRESULT {
    if data == 0 {
        return S_OK;
    }
    // SAFETY: `data` is the &Ui passed in every page's config; it outlives the dialog.
    let ui = unsafe { &*(data as *const Ui) };
    ui.hwnd.set(hwnd);
    // A panic must never unwind into comctl32.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ui.handle(msg as i32, wparam)
    }))
    .unwrap_or(S_OK)
}

/// Shows a message box (also used before the wizard exists).
pub fn message(text: &str, error: bool) {
    let style: MESSAGEBOX_STYLE = MB_OK
        | if error {
            MB_ICONERROR
        } else {
            MB_ICONINFORMATION
        };
    // SAFETY: plain message box with owned strings.
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(TITLE), style);
    }
}

fn ask(text: &str) -> bool {
    // SAFETY: plain message box with owned strings.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from(TITLE),
            MB_YESNO | MB_ICONQUESTION,
        ) == IDYES
    }
}

/// Runs the setup window. Returns the process exit code.
pub fn run(env: Arc<SetupEnv>, mode: Mode) -> i32 {
    let Some(task_dialog) = task_dialog_indirect() else {
        return run_fallback(env, mode);
    };
    let ui = Ui {
        wizard: RefCell::new(Wizard::new(env, mode)),
        pages: RefCell::new(Vec::new()),
        status_text: RefCell::new(HSTRING::new()),
        hwnd: Cell::new(HWND::default()),
        app_icon: has_app_icon(),
    };
    let first = ui.wizard.borrow().first_page();
    let page = Page::build(&first, ui.data(), ui.app_icon);
    let cfg = &page.config as *const TASKDIALOGCONFIG;
    ui.pages.borrow_mut().push(page);
    let mut button = 0i32;
    // SAFETY: `cfg` points into a boxed page kept alive in `ui.pages`, and
    // `ui` outlives this call.
    let hr = unsafe { task_dialog(cfg, &mut button, std::ptr::null_mut(), std::ptr::null_mut()) };
    if hr.is_err() {
        crate::flow::log(&format!("task dialog failed: 0x{:08x}", hr.0));
        let env = ui.wizard.borrow().env_arc();
        return run_fallback(env, mode);
    }
    ui.wizard.borrow().exit_code
}

/// Minimal flow with message boxes, for systems where task dialogs fail.
fn run_fallback(env: Arc<SetupEnv>, mode: Mode) -> i32 {
    let mut w = Wizard::new(env, mode);
    let first = w.first_page();
    if !ask(&format!(
        "{}\n\n{}\n\nContinue?",
        first.instruction, first.content
    )) {
        return w.exit_code;
    }
    let mut action = w.button(match mode {
        Mode::Install => crate::wizard::ID_INSTALL,
        Mode::Uninstall => crate::wizard::ID_UNINSTALL,
    });
    loop {
        match action {
            Action::Navigate(p) if w.stage == Stage::Working => {
                let _ = p;
                std::thread::sleep(std::time::Duration::from_millis(100));
                action = w.tick();
            }
            Action::Navigate(p) if w.stage == Stage::AskRestart => {
                let yes = ask(&format!("{}\n\n{}", p.instruction, p.content));
                action = w.button(if yes {
                    crate::wizard::ID_RESTART
                } else {
                    crate::wizard::ID_LATER
                });
            }
            Action::Navigate(p) => {
                message(
                    &format!("{}\n\n{}", p.instruction, p.content),
                    w.stage == Stage::Failed,
                );
                return w.exit_code;
            }
            _ => {
                std::thread::sleep(std::time::Duration::from_millis(100));
                action = w.tick();
            }
        }
    }
}
