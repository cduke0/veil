//! Finding, closing and starting processes. Behind a trait so tests (and
//! sandboxed runs) never touch real processes.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::fsx::is_within;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    /// Full image path.
    pub exe: PathBuf,
}

pub trait Processes: Send + Sync {
    /// Every process whose image path we can read.
    fn list(&self) -> Vec<ProcessInfo>;
    /// Politely asks a process to close (WM_CLOSE to its top-level windows).
    /// Returns false when it has no window to ask.
    fn request_close(&self, pid: u32) -> bool;
    fn terminate(&self, pid: u32) -> io::Result<()>;
    /// Starts a program detached from us (no console, not waited on).
    fn spawn(&self, exe: &Path, args: &[OsString]) -> io::Result<()>;
    fn current_pid(&self) -> u32 {
        std::process::id()
    }
}

/// Processes whose image lives under `dir`, optionally only with one of `names`.
pub fn under(procs: &dyn Processes, dir: &Path, names: Option<&[&str]>) -> Vec<ProcessInfo> {
    procs
        .list()
        .into_iter()
        .filter(|p| is_within(&p.exe, dir))
        .filter(|p| {
            names.is_none_or(|names| {
                p.exe
                    .file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    .is_some_and(|n| names.iter().any(|w| w.eq_ignore_ascii_case(&n)))
            })
        })
        .collect()
}

/// Closes these processes: asks nicely, waits up to `grace`, then terminates
/// whatever is left and waits (briefly) for it to go away. Never touches the
/// current process.
pub fn close_all(
    procs: &dyn Processes,
    targets: &[ProcessInfo],
    grace: Duration,
) -> io::Result<()> {
    let me = procs.current_pid();
    let pids: Vec<u32> = targets.iter().map(|p| p.pid).filter(|&p| p != me).collect();
    if pids.is_empty() {
        return Ok(());
    }
    let alive = |pids: &[u32]| -> Vec<u32> {
        let now: Vec<u32> = procs.list().iter().map(|p| p.pid).collect();
        pids.iter().copied().filter(|p| now.contains(p)).collect()
    };

    let asked = pids.iter().filter(|&&p| procs.request_close(p)).count();
    if asked > 0 {
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            if alive(&pids).is_empty() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    let mut last_err = None;
    for pid in alive(&pids) {
        if let Err(e) = procs.terminate(pid) {
            last_err = Some(e);
        }
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let left = alive(&pids);
        if left.is_empty() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(last_err.unwrap_or_else(|| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{} process(es) did not exit", left.len()),
                )
            }));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Never lists, closes or starts anything. For sandboxed runs.
#[derive(Debug, Default)]
pub struct NoProcesses;

impl Processes for NoProcesses {
    fn list(&self) -> Vec<ProcessInfo> {
        Vec::new()
    }
    fn request_close(&self, _pid: u32) -> bool {
        false
    }
    fn terminate(&self, _pid: u32) -> io::Result<()> {
        Ok(())
    }
    fn spawn(&self, exe: &Path, _args: &[OsString]) -> io::Result<()> {
        tracing::info!(exe = %exe.display(), "sandbox: not starting");
        Ok(())
    }
}

/// In-memory process table for tests. Processes that are asked to close
/// either exit (if `obedient`) or stay until terminated.
#[derive(Debug, Default)]
pub struct FakeProcesses {
    pub table: std::sync::Mutex<Vec<ProcessInfo>>,
    pub obedient: std::sync::Mutex<Vec<u32>>,
    pub spawned: std::sync::Mutex<Vec<(PathBuf, Vec<OsString>)>>,
    pub terminated: std::sync::Mutex<Vec<u32>>,
}

impl FakeProcesses {
    pub fn with(procs: Vec<ProcessInfo>) -> Self {
        Self {
            table: std::sync::Mutex::new(procs),
            ..Default::default()
        }
    }
    fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub fn spawned(&self) -> Vec<(PathBuf, Vec<OsString>)> {
        Self::lock(&self.spawned).clone()
    }
    pub fn terminated(&self) -> Vec<u32> {
        Self::lock(&self.terminated).clone()
    }
}

impl Processes for FakeProcesses {
    fn list(&self) -> Vec<ProcessInfo> {
        Self::lock(&self.table).clone()
    }
    fn request_close(&self, pid: u32) -> bool {
        if Self::lock(&self.obedient).contains(&pid) {
            Self::lock(&self.table).retain(|p| p.pid != pid);
            true
        } else {
            false
        }
    }
    fn terminate(&self, pid: u32) -> io::Result<()> {
        Self::lock(&self.table).retain(|p| p.pid != pid);
        Self::lock(&self.terminated).push(pid);
        Ok(())
    }
    fn spawn(&self, exe: &Path, args: &[OsString]) -> io::Result<()> {
        Self::lock(&self.spawned).push((exe.to_path_buf(), args.to_vec()));
        Ok(())
    }
    fn current_pid(&self) -> u32 {
        u32::MAX
    }
}

#[cfg(windows)]
pub use win::SystemProcesses;

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::process::CommandExt;

    use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };
    use windows_core::{BOOL, PWSTR};

    /// The real process table.
    #[derive(Debug, Default)]
    pub struct SystemProcesses;

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: we own this handle and close it once.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn image_path(pid: u32) -> Option<PathBuf> {
        // SAFETY: plain Win32 calls with valid out-buffers; the handle is closed by `Handle`.
        unsafe {
            let h = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
            let mut buf = vec![0u16; 32768];
            let mut len = buf.len() as u32;
            QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
                .ok()?;
            buf.truncate(len as usize);
            Some(PathBuf::from(OsString::from_wide(&buf)))
        }
    }

    struct CloseCtx {
        pid: u32,
        posted: bool,
    }

    unsafe extern "system" fn post_close(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: lparam is the &mut CloseCtx passed to EnumWindows below, alive for the call.
        let ctx = unsafe { &mut *(lparam.0 as *mut CloseCtx) };
        let mut owner = 0u32;
        // SAFETY: valid window handle from EnumWindows and a valid out pointer.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
        if owner == ctx.pid {
            // SAFETY: posting a message to a window handle is always memory safe.
            if unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok() {
                ctx.posted = true;
            }
        }
        BOOL(1)
    }

    impl Processes for SystemProcesses {
        fn list(&self) -> Vec<ProcessInfo> {
            let mut out = Vec::new();
            // SAFETY: snapshot APIs with a correctly sized PROCESSENTRY32W.
            unsafe {
                let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                    return out;
                };
                let snap = Handle(snap);
                let mut entry = PROCESSENTRY32W {
                    dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                    ..Default::default()
                };
                let mut ok = Process32FirstW(snap.0, &mut entry).is_ok();
                while ok {
                    let pid = entry.th32ProcessID;
                    if pid != 0
                        && let Some(exe) = image_path(pid)
                    {
                        out.push(ProcessInfo { pid, exe });
                    }
                    ok = Process32NextW(snap.0, &mut entry).is_ok();
                }
            }
            out
        }

        fn request_close(&self, pid: u32) -> bool {
            let mut ctx = CloseCtx { pid, posted: false };
            // SAFETY: the callback only dereferences `ctx`, which outlives the call.
            unsafe {
                let _ = EnumWindows(Some(post_close), LPARAM(&mut ctx as *mut CloseCtx as isize));
            }
            ctx.posted
        }

        fn terminate(&self, pid: u32) -> io::Result<()> {
            // SAFETY: plain Win32 calls; the handle is closed by `Handle`.
            unsafe {
                let h = Handle(
                    OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid)
                        .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))?,
                );
                TerminateProcess(h.0, 1)
                    .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))?;
                let _ = WaitForSingleObject(h.0, 3000);
            }
            Ok(())
        }

        fn spawn(&self, exe: &Path, args: &[OsString]) -> io::Result<()> {
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            let mut cmd = std::process::Command::new(exe);
            cmd.args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
            if let Some(dir) = exe.parent() {
                cmd.current_dir(dir);
            }
            cmd.spawn().map(|_| ())
        }
    }
}

/// The real process table on Windows; nothing elsewhere.
#[cfg(not(windows))]
pub use self::NoProcesses as SystemProcesses;

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, exe: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            exe: PathBuf::from(exe),
        }
    }

    #[test]
    fn under_filters_by_root_and_name() {
        let fake = FakeProcesses::with(vec![
            p(1, r"C:\U\Local\Discord\app-1.0.1\Discord.exe"),
            p(2, r"C:\U\Local\Discord\Update.exe"),
            p(3, r"C:\U\Local\DiscordPTB\app-1.0.1\DiscordPTB.exe"),
            p(4, r"C:\U\Local\discord\APP-1.0.1\discord.exe"),
        ]);
        let root = Path::new(r"C:\U\Local\Discord");
        let all: Vec<u32> = under(&fake, root, None).iter().map(|p| p.pid).collect();
        assert_eq!(all, vec![1, 2, 4]);
        let named: Vec<u32> = under(&fake, root, Some(&["Discord.exe"]))
            .iter()
            .map(|p| p.pid)
            .collect();
        assert_eq!(named, vec![1, 4]);
    }

    #[test]
    fn close_all_asks_then_terminates() {
        let fake = FakeProcesses::with(vec![p(10, r"C:\a\x.exe"), p(11, r"C:\a\x.exe")]);
        fake.obedient.lock().unwrap().push(10);
        let targets = fake.list();
        close_all(&fake, &targets, Duration::from_millis(200)).unwrap();
        assert!(fake.list().is_empty());
        assert_eq!(fake.terminated(), vec![11]);
    }

    #[test]
    fn close_all_never_kills_itself() {
        let fake = FakeProcesses::with(vec![p(u32::MAX, r"C:\a\me.exe")]);
        close_all(&fake, &fake.list(), Duration::from_millis(10)).unwrap();
        assert_eq!(fake.list().len(), 1);
        assert!(fake.terminated().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn system_list_sees_this_process() {
        let me = std::process::id();
        let exe = std::env::current_exe().unwrap();
        let found = SystemProcesses
            .list()
            .into_iter()
            .find(|p| p.pid == me)
            .expect("own process listed");
        assert!(crate::fsx::same_path(&found.exe, &exe));
    }
}
