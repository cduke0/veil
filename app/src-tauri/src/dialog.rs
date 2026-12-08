//! Windows' own save and open dialogs, for settings files.
//!
//! - Each dialog runs on a thread of its own (COM, single-threaded
//!   apartment) and is owned by the main window, so it's modal to it.
//! - Rule 8: the dialog shows folder and file names, so it's kept out of
//!   every capture like Veil's other windows. A CBT hook on the dialog's
//!   thread sets `WDA_EXCLUDEFROMCAPTURE` on its windows as they're created
//!   and activated, before they're first drawn.
//! - Paths are local-only: never logged.

use std::ffi::c_void;
use std::path::PathBuf;

use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_DONTADDTORECENT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
    FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FileOpenDialog, FileSaveDialog, IFileDialog,
    IFileOpenDialog, IFileSaveDialog, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HCBT_ACTIVATE, HCBT_CREATEWND, SetWindowDisplayAffinity, SetWindowsHookExW,
    UnhookWindowsHookEx, WDA_EXCLUDEFROMCAPTURE, WH_CBT,
};
use windows::core::{HSTRING, Interface, w};

/// Keep every window this thread creates out of captures.
unsafe extern "system" fn exclude_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && (code as u32 == HCBT_CREATEWND || code as u32 == HCBT_ACTIVATE) {
        // Child windows refuse it; only the top-level one matters.
        // SAFETY: for these codes `wparam` is the window being created or activated.
        let _ = unsafe {
            SetWindowDisplayAffinity(HWND(wparam.0 as *mut c_void), WDA_EXCLUDEFROMCAPTURE)
        };
    }
    // SAFETY: passes the hook on unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// COM for this thread, released on drop.
struct Com;

impl Com {
    fn init() -> Result<Self, String> {
        // SAFETY: called once on a fresh thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if hr.is_err() {
            return Err(format!("COM unavailable ({:#x})", hr.0));
        }
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: matches the successful CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
}

fn filters() -> [COMDLG_FILTERSPEC; 2] {
    [
        COMDLG_FILTERSPEC {
            pszName: w!("Veil settings (*.json)"),
            pszSpec: w!("*.json"),
        },
        COMDLG_FILTERSPEC {
            pszName: w!("All files (*.*)"),
            pszSpec: w!("*.*"),
        },
    ]
}

/// Show the dialog. `Ok(None)`: the user cancelled.
fn show(dialog: &IFileDialog, owner: Option<HWND>) -> Result<Option<PathBuf>, String> {
    // SAFETY: a hook on this thread only, removed before returning.
    let hook = unsafe { SetWindowsHookExW(WH_CBT, Some(exclude_hook), None, GetCurrentThreadId()) }
        .map_err(|e| {
            format!(
                "couldn't keep the dialog out of captures ({:#x})",
                e.code().0
            )
        })?;
    // SAFETY: `dialog` is a live COM object created on this thread.
    let shown = unsafe { dialog.Show(owner) };
    // SAFETY: the hook installed above.
    let _ = unsafe { UnhookWindowsHookEx(hook) };
    if let Err(e) = shown {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            return Ok(None);
        }
        return Err(format!("the dialog failed ({:#x})", e.code().0));
    }
    // SAFETY: Show succeeded, so there's a result.
    let item = unsafe { dialog.GetResult() }.map_err(|_| "no file was picked".to_string())?;
    // SAFETY: the returned string is ours to free.
    let path = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }
        .map_err(|_| "that isn't a file on this PC".to_string())?;
    // SAFETY: a valid NUL-terminated string from the shell.
    let text = unsafe { path.to_string() };
    // SAFETY: allocated by the shell with CoTaskMemAlloc.
    unsafe { CoTaskMemFree(Some(path.0 as *const c_void)) };
    text.map(|s| Some(PathBuf::from(s)))
        .map_err(|_| "that file name can't be read".to_string())
}

/// Ask where to save a settings file. `suggested` is a plain file name.
pub fn pick_save(owner: Option<isize>, suggested: &str) -> Result<Option<PathBuf>, String> {
    let _com = Com::init()?;
    // SAFETY: COM is initialised on this thread.
    let dialog: IFileSaveDialog =
        unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| format!("no save dialog ({:#x})", e.code().0))?;
    let dialog: IFileDialog = dialog.cast().map_err(|_| "no save dialog".to_string())?;
    // SAFETY: plain setters on a live dialog.
    unsafe {
        let options = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(
            options
                | FOS_FORCEFILESYSTEM
                | FOS_OVERWRITEPROMPT
                | FOS_NOCHANGEDIR
                | FOS_DONTADDTORECENT,
        );
        let _ = dialog.SetFileTypes(&filters());
        let _ = dialog.SetDefaultExtension(w!("json"));
        let _ = dialog.SetFileName(&HSTRING::from(suggested));
        let _ = dialog.SetTitle(w!("Export Veil settings"));
    }
    show(&dialog, owner.map(|h| HWND(h as *mut c_void)))
}

/// Ask which settings file to open.
pub fn pick_open(owner: Option<isize>) -> Result<Option<PathBuf>, String> {
    let _com = Com::init()?;
    // SAFETY: COM is initialised on this thread.
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| format!("no open dialog ({:#x})", e.code().0))?;
    let dialog: IFileDialog = dialog.cast().map_err(|_| "no open dialog".to_string())?;
    // SAFETY: plain setters on a live dialog.
    unsafe {
        let options = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(
            options
                | FOS_FORCEFILESYSTEM
                | FOS_FILEMUSTEXIST
                | FOS_PATHMUSTEXIST
                | FOS_NOCHANGEDIR
                | FOS_DONTADDTORECENT,
        );
        let _ = dialog.SetFileTypes(&filters());
        let _ = dialog.SetTitle(w!("Import Veil settings"));
    }
    show(&dialog, owner.map(|h| HWND(h as *mut c_void)))
}
