//! The Windows side: the engine's named pipe (overlapped, so a pending read
//! never holds up a write on the same handle) and the process table.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::Duration;

use veil_protocol::EngineInfo;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE, HANDLE,
    WAIT_OBJECT_0, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, ReadFile, WriteFile,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::core::{HSTRING, PCWSTR};

use crate::host::{Connect, Connected, EngineLink, Input};
use crate::lines::LineSplitter;
use crate::parents::Process;

const READ_BUFFER: usize = 64 * 1024;
/// An engine that stops reading for this long is treated as gone.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

struct Handle(HANDLE);

// Kernel handles can be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            // SAFETY: we own the handle and close it once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// A manual-reset event.
struct Event(Handle);

impl Event {
    fn new() -> io::Result<Self> {
        // SAFETY: plain unnamed event.
        let h = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map_err(io_err)?;
        Ok(Self(Handle(h)))
    }

    fn raw(&self) -> HANDLE {
        self.0.0
    }

    fn set(&self) {
        // SAFETY: valid event handle.
        let _ = unsafe { SetEvent(self.raw()) };
    }
}

fn io_err(e: windows::core::Error) -> io::Error {
    match WIN32_ERROR::from_error(&e) {
        Some(code) => io::Error::from_raw_os_error(code.0 as i32),
        None => io::Error::other("windows error"),
    }
}

fn is(e: &windows::core::Error, code: WIN32_ERROR) -> bool {
    WIN32_ERROR::from_error(e) == Some(code)
}

/// Wait for one overlapped operation, or a stop, or the timeout. On a stop or
/// timeout the I/O is cancelled and waited out so `ov` and the buffer stay
/// valid until the kernel is done with them.
fn finish_io(
    pipe: HANDLE,
    ov: &OVERLAPPED,
    event: &Event,
    stop: Option<&Event>,
    timeout_ms: u32,
) -> io::Result<u32> {
    let mut handles = vec![event.raw()];
    handles.extend(stop.map(Event::raw));
    // SAFETY: valid handles for the duration of the call.
    let r = unsafe { WaitForMultipleObjects(&handles, false, timeout_ms) };
    let mut n = 0u32;
    if r == WAIT_OBJECT_0 {
        // SAFETY: the operation on `ov` has completed.
        unsafe { GetOverlappedResult(pipe, ov, &mut n, false) }.map_err(io_err)?;
        return Ok(n);
    }
    // SAFETY: cancel our own pending operation and wait for it to settle.
    unsafe {
        let _ = CancelIoEx(pipe, Some(ov));
        let _ = GetOverlappedResult(pipe, ov, &mut n, true);
    }
    Err(io::ErrorKind::TimedOut.into())
}

pub struct PipeLink {
    pipe: Arc<Handle>,
    write_event: Event,
    stop: Arc<Event>,
    reader: Option<JoinHandle<()>>,
}

impl PipeLink {
    /// Open the engine's pipe and check the server is the engine that wrote
    /// engine.json, so page text never goes to whoever took a stale name.
    fn open(name: &str, engine_pid: u32) -> io::Result<Handle> {
        let wname = HSTRING::from(name);
        for _ in 0..10 {
            // SAFETY: valid name; the handle is owned by `Handle` below.
            let opened = unsafe {
                CreateFileW(
                    &wname,
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    None,
                )
            };
            match opened {
                Ok(h) => {
                    let pipe = Handle(h);
                    let mut server = 0u32;
                    // SAFETY: valid pipe handle.
                    unsafe { GetNamedPipeServerProcessId(pipe.0, &mut server) }.map_err(io_err)?;
                    if server != engine_pid {
                        return Err(io::Error::other("the pipe isn't the engine's"));
                    }
                    return Ok(pipe);
                }
                // Every instance is busy for a moment; the engine makes more.
                Err(e) if is(&e, ERROR_PIPE_BUSY) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(io_err(e)),
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }

    pub fn connect(info: &EngineInfo, generation: u64, tx: Sender<Input>) -> io::Result<Self> {
        if !info.pipe.starts_with(r"\\.\pipe\") {
            return Err(io::Error::other("engine.json names no pipe"));
        }
        let pipe = Arc::new(Self::open(&info.pipe, info.pid)?);
        let stop = Arc::new(Event::new()?);
        let read_event = Event::new()?;
        let reader = {
            let (pipe, stop) = (pipe.clone(), stop.clone());
            std::thread::Builder::new()
                .name("veil-browser-host-pipe".into())
                .spawn(move || {
                    read_lines(&pipe, &read_event, &stop, |line| {
                        tx.send(Input::Engine(generation, line)).is_ok()
                    });
                    let _ = tx.send(Input::EngineClosed(generation));
                })?
        };
        Ok(Self {
            pipe,
            write_event: Event::new()?,
            stop,
            reader: Some(reader),
        })
    }
}

impl EngineLink for PipeLink {
    fn send(&mut self, line: &[u8]) -> io::Result<()> {
        let mut rest = line;
        while !rest.is_empty() {
            let mut ov = OVERLAPPED {
                hEvent: self.write_event.raw(),
                ..Default::default()
            };
            // SAFETY: `rest` and `ov` outlive the operation (finish_io waits it out).
            match unsafe { WriteFile(self.pipe.0, Some(rest), None, Some(&mut ov)) } {
                Ok(()) => {}
                Err(e) if is(&e, ERROR_IO_PENDING) => {}
                Err(e) => return Err(io_err(e)),
            }
            let n = finish_io(
                self.pipe.0,
                &ov,
                &self.write_event,
                None,
                WRITE_TIMEOUT.as_millis() as u32,
            )?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            rest = &rest[(n as usize).min(rest.len())..];
        }
        Ok(())
    }
}

impl Drop for PipeLink {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
    }
}

/// Read lines until the pipe ends, `stop` is set, or `on_line` says stop.
fn read_lines(
    pipe: &Handle,
    event: &Event,
    stop: &Event,
    mut on_line: impl FnMut(Vec<u8>) -> bool,
) {
    let mut splitter = LineSplitter::default();
    let mut buf = vec![0u8; READ_BUFFER];
    loop {
        let mut ov = OVERLAPPED {
            hEvent: event.raw(),
            ..Default::default()
        };
        // SAFETY: `buf` and `ov` outlive the operation (finish_io waits it out).
        match unsafe { ReadFile(pipe.0, Some(&mut buf), None, Some(&mut ov)) } {
            Ok(()) => {}
            Err(e) if is(&e, ERROR_IO_PENDING) => {}
            Err(_) => return,
        }
        let n = match finish_io(pipe.0, &ov, event, Some(stop), u32::MAX) {
            Ok(0) => continue,
            Ok(n) => n as usize,
            Err(_) => return,
        };
        let Ok(lines) = splitter.push(&buf[..n]) else {
            return;
        };
        for line in lines {
            if !on_line(line) {
                return;
            }
        }
    }
}

/// Connects to the engine named by engine.json, read afresh each time.
pub struct PipeConnector {
    pub engine_json: PathBuf,
}

impl Connect for PipeConnector {
    type Link = PipeLink;

    fn connect(&mut self, generation: u64, tx: Sender<Input>) -> io::Result<Connected<PipeLink>> {
        let raw = std::fs::read(&self.engine_json)?;
        let info: EngineInfo = serde_json::from_slice(&raw)
            .map_err(|_| io::Error::other("engine.json is unreadable"))?;
        let link = PipeLink::connect(&info, generation, tx)?;
        Ok(Connected {
            link,
            token: info.token,
        })
    }
}

/// Every running process: pid, parent pid and exe name.
pub fn process_table() -> Vec<Process> {
    // SAFETY: snapshot of the process list; the handle is closed by `Handle`.
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };
    let snap = Handle(snap);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut out = Vec::new();
    // SAFETY: valid snapshot handle and a correctly sized entry.
    if unsafe { Process32FirstW(snap.0, &mut entry) }.is_err() {
        return out;
    }
    loop {
        let name = &entry.szExeFile;
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        out.push(Process {
            pid: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            exe: String::from_utf16_lossy(&name[..end]),
        });
        // SAFETY: as above.
        if out.len() >= 65_536 || unsafe { Process32NextW(snap.0, &mut entry) }.is_err() {
            break;
        }
    }
    out
}
