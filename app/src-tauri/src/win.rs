//! Small Win32 helpers: capture exclusion, Windows build number, the HKCU Run
//! value for launch at login, and opening fixed folders/URLs in the shell.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW,
    RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    SW_SHOWNORMAL, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
};
use windows::core::PCWSTR;

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Shared with veil-inject so uninstall removes exactly this value.
pub const RUN_VALUE: &str = veil_inject::registry::APP_RUN_VALUE;

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// Keep a window out of every screen capture (WGC, Discord, OBS, Zoom...).
/// Returns the Win32 error code on failure.
pub fn exclude_from_capture(hwnd: isize) -> Result<(), i32> {
    // SAFETY: `hwnd` is a live top-level window owned by this process.
    unsafe { SetWindowDisplayAffinity(HWND(hwnd as _), WDA_EXCLUDEFROMCAPTURE) }
        .map_err(|e| e.code().0)
}

fn read_string(root: HKEY, subkey: &str, value: &str) -> Result<Option<String>, u32> {
    let subkey = wide(subkey);
    let value = wide(value);
    let mut len: u32 = 0;
    // SAFETY: valid NUL-terminated strings; first call only queries the size.
    let rc = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&raw mut len),
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if rc != ERROR_SUCCESS {
        return Err(rc.0);
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: `buf` holds `len` bytes.
    let rc = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&raw mut len),
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if rc != ERROR_SUCCESS {
        return Err(rc.0);
    }
    let chars = (len as usize / 2).min(buf.len());
    let end = buf[..chars].iter().position(|&c| c == 0).unwrap_or(chars);
    Ok(Some(String::from_utf16_lossy(&buf[..end])))
}

/// Windows build number (22000+ is Windows 11).
pub fn windows_build() -> Option<u32> {
    read_string(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        "CurrentBuildNumber",
    )
    .ok()
    .flatten()
    .and_then(|s| s.trim().parse().ok())
}

/// The current launch-at-login command, if any.
pub fn run_value() -> Result<Option<String>, u32> {
    read_string(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE)
}

pub fn set_run_value(command: &str) -> Result<(), u32> {
    let subkey = wide(RUN_KEY);
    let name = wide(RUN_VALUE);
    let data = wide(command);
    // SAFETY: valid NUL-terminated strings; `data` length in bytes includes the NUL.
    let rc = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        )
    };
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(rc.0)
    }
}

pub fn delete_run_value() -> Result<(), u32> {
    let subkey = wide(RUN_KEY);
    let name = wide(RUN_VALUE);
    // SAFETY: valid NUL-terminated strings.
    let rc = unsafe {
        RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
        )
    };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(rc.0)
    }
}

/// Open a folder or URL with the user's default handler.
pub fn shell_open(target: &OsStr) -> Result<(), String> {
    shell_execute(target, None)
}

/// Start `program` (a path, or a name Windows' App Paths knows, like
/// `chrome.exe`) with `args`.
pub fn shell_run(program: &OsStr, args: &OsStr) -> Result<(), String> {
    shell_execute(program, Some(args))
}

/// Show `path` selected in its folder in Explorer.
pub fn reveal(path: &OsStr) -> Result<(), String> {
    let mut args = std::ffi::OsString::from("/select,\"");
    args.push(path);
    args.push("\"");
    shell_run(OsStr::new("explorer.exe"), &args)
}

fn shell_execute(file: &OsStr, args: Option<&OsStr>) -> Result<(), String> {
    let op = wide("open");
    let file = wide(file);
    let args = args.map(wide);
    let params = args.as_ref().map_or(PCWSTR::null(), |a| PCWSTR(a.as_ptr()));
    // SAFETY: valid NUL-terminated strings that outlive the call.
    let rc = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(file.as_ptr()),
            params,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute returns a value > 32 on success.
    let code = rc.0 as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecute failed ({code})"))
    }
}
