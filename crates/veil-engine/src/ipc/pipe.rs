//! Named-pipe transport (Windows).
//!
//! - The pipe's DACL grants access to the current user's SID only (owner is
//!   that SID too); `PIPE_REJECT_REMOTE_CLIENTS` refuses network clients;
//!   the first instance uses `FILE_FLAG_FIRST_PIPE_INSTANCE` so nobody can
//!   squat the name before us.
//! - Every connection has a reader thread (framing + [`Connection`]) and a
//!   writer thread (drains the outbound queue). Both use overlapped I/O on
//!   the same handle; synchronous handles would serialize a pending read
//!   against writes.
//! - Stopping the server cancels pending I/O and joins nothing that could
//!   hang: client threads exit on the stop event.

use std::ffi::c_void;
use std::io;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError, bounded};
use parking_lot::Mutex;
use windows::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL, LocalFree,
    WAIT_OBJECT_0, WIN32_ERROR,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcessToken, WaitForMultipleObjects,
};
use windows::core::{PCWSTR, PWSTR};
use zeroize::Zeroize;

use super::conn::{Connection, Flow};
use super::framing::LineBuffer;
use crate::engine::Engine;
use crate::events::Outbound;
use crate::winutil::{Event, OwnedHandle, io_err, wide};

const BUFFER_SIZE: u32 = 64 * 1024;
/// Outbound queue per client (events are dropped beyond this; responses wait).
const OUT_QUEUE: usize = 1024;

/// The current user's SID as a string ("S-1-5-21-...").
pub fn current_user_sid() -> io::Result<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).map_err(io_err)?;
        let token = OwnedHandle::new(token);
        let mut len = 0u32;
        let _ = GetTokenInformation(token.raw(), TokenUser, None, 0, &mut len);
        if len == 0 {
            return Err(io::Error::other("couldn't size the token information"));
        }
        // u64 storage keeps TOKEN_USER suitably aligned.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        GetTokenInformation(
            token.raw(),
            TokenUser,
            Some(buf.as_mut_ptr() as *mut c_void),
            len,
            &mut len,
        )
        .map_err(io_err)?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut s).map_err(io_err)?;
        let out = s
            .to_string()
            .map_err(|_| io::Error::other("SID isn't valid UTF-16"));
        let _ = LocalFree(Some(HLOCAL(s.0 as *mut c_void)));
        out
    }
}

/// SDDL for the pipe: owned by and accessible to `sid` only, no inheritance.
pub fn pipe_sddl(sid: &str) -> String {
    format!("O:{sid}D:P(A;;GA;;;{sid})")
}

/// A security descriptor built from SDDL, freed on drop.
struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

unsafe impl Send for SecurityDescriptor {}
unsafe impl Sync for SecurityDescriptor {}

impl SecurityDescriptor {
    fn current_user_only() -> io::Result<Self> {
        let sddl = wide(&pipe_sddl(&current_user_sid()?));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        }
        .map_err(io_err)?;
        Ok(Self(sd))
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        }
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

fn create_instance(name: &[u16], sd: &SecurityDescriptor, first: bool) -> io::Result<OwnedHandle> {
    let sa = sd.attributes();
    let mut mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let h = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER_SIZE,
            BUFFER_SIZE,
            0,
            Some(&sa),
        )
    };
    if h.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    Ok(OwnedHandle::new(h))
}

/// Wait for one overlapped operation on `handle`, or for any of `stops`.
/// `Ok(None)` = stopped (the I/O was cancelled and has completed).
fn wait_io(
    handle: HANDLE,
    ov: &OVERLAPPED,
    event: &Event,
    stops: &[HANDLE],
) -> io::Result<Option<u32>> {
    let mut handles = vec![event.raw()];
    handles.extend_from_slice(stops);
    let r = unsafe { WaitForMultipleObjects(&handles, false, u32::MAX) };
    let mut n = 0u32;
    if r == WAIT_OBJECT_0 {
        unsafe { GetOverlappedResult(handle, ov, &mut n, false) }.map_err(io_err)?;
        return Ok(Some(n));
    }
    unsafe {
        let _ = CancelIoEx(handle, Some(ov));
        // Wait for the cancellation so `ov` and the buffer outlive the I/O.
        let _ = GetOverlappedResult(handle, ov, &mut n, true);
    }
    Ok(None)
}

fn is(e: &windows::core::Error, code: WIN32_ERROR) -> bool {
    WIN32_ERROR::from_error(e) == Some(code)
}

/// Read some bytes. `Ok(None)` when stopped.
pub fn read_some(
    handle: HANDLE,
    buf: &mut [u8],
    event: &Event,
    stops: &[HANDLE],
) -> io::Result<Option<usize>> {
    let mut ov = OVERLAPPED {
        hEvent: event.raw(),
        ..Default::default()
    };
    match unsafe { ReadFile(handle, Some(buf), None, Some(&mut ov)) } {
        Ok(()) => {}
        Err(e) if is(&e, ERROR_IO_PENDING) => {}
        Err(e) => return Err(io_err(e)),
    }
    Ok(wait_io(handle, &ov, event, stops)?.map(|n| n as usize))
}

/// Write all of `data`. `Ok(false)` when stopped.
pub fn write_all(handle: HANDLE, data: &[u8], event: &Event, stops: &[HANDLE]) -> io::Result<bool> {
    let mut rest = data;
    while !rest.is_empty() {
        let mut ov = OVERLAPPED {
            hEvent: event.raw(),
            ..Default::default()
        };
        match unsafe { WriteFile(handle, Some(rest), None, Some(&mut ov)) } {
            Ok(()) => {}
            Err(e) if is(&e, ERROR_IO_PENDING) => {}
            Err(e) => return Err(io_err(e)),
        }
        match wait_io(handle, &ov, event, stops)? {
            None => return Ok(false),
            Some(0) => return Err(io::Error::from(io::ErrorKind::WriteZero)),
            Some(n) => rest = &rest[(n as usize).min(rest.len())..],
        }
    }
    Ok(true)
}

/// Wait for a client on `pipe`. `Ok(false)` when stopped.
fn accept(pipe: &OwnedHandle, stop: &Event) -> io::Result<bool> {
    let event = Event::new(true)?;
    let mut ov = OVERLAPPED {
        hEvent: event.raw(),
        ..Default::default()
    };
    match unsafe { ConnectNamedPipe(pipe.raw(), Some(&mut ov)) } {
        Ok(()) => return Ok(true),
        Err(e) if is(&e, ERROR_PIPE_CONNECTED) => return Ok(true),
        Err(e) if is(&e, ERROR_IO_PENDING) => {}
        Err(e) => return Err(io_err(e)),
    }
    Ok(wait_io(pipe.raw(), &ov, &event, &[stop.raw()])?.is_some())
}

pub struct PipeServer {
    stop: Arc<Event>,
    accept: Option<JoinHandle<()>>,
    clients: Arc<Mutex<Vec<JoinHandle<()>>>>,
    name: String,
}

impl PipeServer {
    /// Create the pipe (fails if the name is taken) and start accepting.
    pub fn start(name: &str, engine: Arc<Engine>) -> io::Result<Self> {
        let sd = Arc::new(SecurityDescriptor::current_user_only()?);
        let wname = wide(name);
        let first = create_instance(&wname, &sd, true)?;
        let stop = Arc::new(Event::new(true)?);
        let clients: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));
        let accept = {
            let stop = stop.clone();
            let clients = clients.clone();
            std::thread::Builder::new()
                .name("veil-ipc-accept".into())
                .spawn(move || accept_loop(wname, sd, first, engine, stop, clients))?
        };
        tracing::info!("IPC server listening");
        Ok(Self {
            stop,
            accept: Some(accept),
            clients,
            name: name.to_string(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Stop accepting, close every connection, wait for the threads.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.set();
        if let Some(t) = self.accept.take() {
            let _ = t.join();
        }
        let handles: Vec<_> = self.clients.lock().drain(..).collect();
        for h in handles {
            let _ = h.join();
        }
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn accept_loop(
    name: Vec<u16>,
    sd: Arc<SecurityDescriptor>,
    first: OwnedHandle,
    engine: Arc<Engine>,
    stop: Arc<Event>,
    clients: Arc<Mutex<Vec<JoinHandle<()>>>>,
) {
    let mut next = Some(first);
    loop {
        if stop.wait(0) {
            return;
        }
        let pipe = match next.take() {
            Some(p) => p,
            None => match create_instance(&name, &sd, false) {
                Ok(p) => p,
                Err(e) => {
                    tracing::error!(kind = ?e.kind(), "couldn't create a pipe instance");
                    if stop.wait(500) {
                        return;
                    }
                    continue;
                }
            },
        };
        match accept(&pipe, &stop) {
            Ok(true) => {
                let mut list = clients.lock();
                list.retain(|h| !h.is_finished());
                match spawn_client(pipe, engine.clone(), stop.clone()) {
                    Ok(h) => list.push(h),
                    Err(e) => tracing::error!(kind = ?e.kind(), "couldn't start a client thread"),
                }
            }
            Ok(false) => return,
            Err(e) => tracing::debug!(kind = ?e.kind(), "a client connect failed"),
        }
    }
}

fn client_pid(pipe: &OwnedHandle) -> Option<u32> {
    let mut pid = 0u32;
    unsafe { GetNamedPipeClientProcessId(pipe.raw(), &mut pid) }
        .ok()
        .map(|_| pid)
}

fn spawn_client(
    pipe: OwnedHandle,
    engine: Arc<Engine>,
    stop: Arc<Event>,
) -> io::Result<JoinHandle<()>> {
    let pid = client_pid(&pipe);
    std::thread::Builder::new()
        .name("veil-ipc-client".into())
        .spawn(move || run_client(pipe, pid, engine, stop))
}

fn run_client(pipe: OwnedHandle, pid: Option<u32>, engine: Arc<Engine>, server_stop: Arc<Event>) {
    let pipe = Arc::new(pipe);
    let (tx, rx) = bounded::<Outbound>(OUT_QUEUE);
    // Set by the writer when it exits (wakes the reader).
    let Ok(writer_exited) = Event::new(true).map(Arc::new) else {
        return;
    };
    // Set by the reader to cancel a write the client isn't reading.
    let Ok(reader_gone) = Event::new(true).map(Arc::new) else {
        return;
    };
    let writer = {
        let pipe = pipe.clone();
        let writer_exited = writer_exited.clone();
        let server_stop = server_stop.clone();
        let reader_gone = reader_gone.clone();
        std::thread::Builder::new()
            .name("veil-ipc-writer".into())
            .spawn(move || {
                write_loop(&pipe, rx, &[server_stop.raw(), reader_gone.raw()]);
                writer_exited.set();
            })
    };
    let Ok(writer) = writer else { return };
    let conn_stop = writer_exited;

    let mut conn = Connection::new(engine, pid, tx.clone());
    let read_event = match Event::new(true) {
        Ok(e) => e,
        Err(_) => return,
    };
    let mut framer = LineBuffer::default();
    let mut buf = vec![0u8; BUFFER_SIZE as usize];
    let stops = [conn_stop.raw(), server_stop.raw()];
    'read: loop {
        match read_some(pipe.raw(), &mut buf, &read_event, &stops) {
            Ok(Some(0)) => continue,
            Ok(Some(n)) => match framer.push(&buf[..n]) {
                Ok(lines) => {
                    // Lines can carry a paste, a vault value or a PIN
                    // (`lock.*`): wipe each once handled.
                    let mut flow = Flow::Continue;
                    for mut line in lines {
                        if flow == Flow::Continue {
                            flow = conn.on_line(&line);
                        }
                        line.zeroize();
                    }
                    buf[..n].zeroize();
                    if flow == Flow::Close {
                        break 'read;
                    }
                }
                Err(_) => {
                    tracing::warn!(
                        conn = conn.ctx().conn,
                        "message over the size limit; closing"
                    );
                    break 'read;
                }
            },
            Ok(None) | Err(_) => break 'read,
        }
    }
    conn.closed();
    // Let the writer flush what's queued (e.g. an auth error), then finish.
    let _ = tx.send_timeout(Outbound::Close, Duration::from_secs(1));
    drop(tx);
    drop(conn);
    // A client that stopped reading can't hold the writer forever.
    if !conn_stop.wait(2000) {
        reader_gone.set();
    }
    let _ = writer.join();
    tracing::debug!("client connection closed");
}

/// Drain the outbound queue into the pipe until Close, an error, or a stop.
fn write_loop(pipe: &OwnedHandle, rx: Receiver<Outbound>, stops: &[HANDLE]) {
    let Ok(event) = Event::new(true) else { return };
    let stopped = || {
        let r = unsafe { WaitForMultipleObjects(stops, false, 0) };
        (r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize) < stops.len()
    };
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Outbound::Line(line)) => match write_all(pipe.raw(), line.as_bytes(), &event, stops)
            {
                Ok(true) => {}
                Ok(false) | Err(_) => return,
            },
            Ok(Outbound::Close) => return,
            Err(RecvTimeoutError::Timeout) => {
                if stopped() {
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// A minimal client for tests and tooling: connect, send lines, receive lines.
pub struct PipeClient {
    pipe: Arc<OwnedHandle>,
    lines: Receiver<String>,
    stop: Arc<Event>,
    write_event: Event,
    reader: Option<JoinHandle<()>>,
}

impl PipeClient {
    pub fn connect(name: &str) -> io::Result<Self> {
        let w = wide(name);
        let h = unsafe {
            CreateFileW(
                PCWSTR(w.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .map_err(io_err)?;
        let pipe = Arc::new(OwnedHandle::new(h));
        let stop = Arc::new(Event::new(true)?);
        let (tx, rx) = crossbeam_channel::unbounded();
        let reader = {
            let pipe = pipe.clone();
            let stop = stop.clone();
            std::thread::spawn(move || {
                let Ok(event) = Event::new(true) else { return };
                let mut framer = LineBuffer::new(usize::MAX / 2);
                let mut buf = vec![0u8; BUFFER_SIZE as usize];
                while let Ok(Some(n)) = read_some(pipe.raw(), &mut buf, &event, &[stop.raw()]) {
                    let Ok(lines) = framer.push(&buf[..n]) else {
                        return;
                    };
                    for l in lines {
                        if tx.send(String::from_utf8_lossy(&l).into_owned()).is_err() {
                            return;
                        }
                    }
                }
            })
        };
        Ok(Self {
            pipe,
            lines: rx,
            stop,
            write_event: Event::new(true)?,
            reader: Some(reader),
        })
    }

    pub fn send_raw(&self, data: &[u8]) -> io::Result<()> {
        match write_all(self.pipe.raw(), data, &self.write_event, &[self.stop.raw()])? {
            true => Ok(()),
            false => Err(io::Error::from(io::ErrorKind::Interrupted)),
        }
    }

    pub fn send_line(&self, line: &str) -> io::Result<()> {
        let mut s = line.to_string();
        s.push('\n');
        self.send_raw(s.as_bytes())
    }

    /// Next line, or `None` on timeout or when the server closed the pipe.
    pub fn recv_line(&self, timeout: Duration) -> Option<String> {
        self.lines.recv_timeout(timeout).ok()
    }

    /// True once the server has closed the connection and every line was read.
    pub fn closed(&self, timeout: Duration) -> bool {
        matches!(
            self.lines.recv_timeout(timeout),
            Err(RecvTimeoutError::Disconnected)
        )
    }
}

impl Drop for PipeClient {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sddl_is_user_only() {
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"));
        let sddl = pipe_sddl(&sid);
        assert_eq!(sddl, format!("O:{sid}D:P(A;;GA;;;{sid})"));
        // It must parse into a real descriptor.
        SecurityDescriptor::current_user_only().unwrap();
    }

    #[test]
    fn second_server_on_the_same_name_fails() {
        let h = crate::testutil::Harness::new();
        let name = super::super::random_pipe_name();
        let a = PipeServer::start(&name, h.engine.clone()).unwrap();
        assert!(PipeServer::start(&name, h.engine.clone()).is_err());
        a.stop();
    }
}
