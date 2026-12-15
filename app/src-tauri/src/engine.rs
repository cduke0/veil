//! The app's connection to veil-engine: named pipe, NDJSON, `hello` with the
//! per-run token from engine.json, then requests/responses and pushed events.
//! Starts the engine if it isn't running and reconnects with backoff, except
//! while Veil is turned off (`crate::power`).
//!
//! Privacy: params, results and events can contain the user's config (word
//! lists) and source titles. Nothing here logs them: method names, error codes
//! and byte counts only.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use veil_core::config::Config;
use veil_protocol::{EngineInfo, PROTOCOL_VERSION, Status};

use crate::error::CallError;
use crate::framing::{FrameError, Incoming, LineBuffer, encode_request, parse_incoming};

const BACKOFF_MIN: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(5);
/// Don't relaunch the engine more often than this.
const SPAWN_INTERVAL: Duration = Duration::from_secs(10);
/// Show "connecting" (not "disconnected") for this long after startup.
const CONNECTING_GRACE: Duration = Duration::from_secs(8);
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// While Veil is off, look this often for it being turned back on.
const OFF_POLL: Duration = Duration::from_secs(1);
const CALL_TIMEOUT: Duration = Duration::from_secs(15);
const HELLO_ID: u64 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnState {
    Connecting,
    Connected,
    Disconnected,
    EngineMissing,
    /// Veil is turned off: the engine isn't started.
    Off,
}

/// Sent to the frontend as the `engine-connection` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInfo {
    pub state: ConnState,
    pub engine_version: Option<String>,
    pub protocol_version: Option<u32>,
    pub message: Option<String>,
}

impl ConnectionInfo {
    fn new(state: ConnState, message: Option<&str>) -> Self {
        Self {
            state,
            engine_version: None,
            protocol_version: None,
            message: message.map(str::to_string),
        }
    }
}

type Pending = HashMap<u64, oneshot::Sender<Result<Value, CallError>>>;

struct Inner {
    app: AppHandle,
    conn: Mutex<ConnectionInfo>,
    tx: Mutex<Option<mpsc::UnboundedSender<String>>>,
    pending: Mutex<Pending>,
    next_id: AtomicU64,
    status: Mutex<Option<Status>>,
    last_source: Mutex<Option<String>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Managed Tauri state.
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    pub fn new(app: AppHandle) -> Self {
        Self {
            inner: Arc::new(Inner {
                app,
                conn: Mutex::new(ConnectionInfo::new(ConnState::Connecting, None)),
                tx: Mutex::new(None),
                pending: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(HELLO_ID + 1),
                status: Mutex::new(None),
                last_source: Mutex::new(None),
            }),
        }
    }

    /// Start the connect/reconnect loop.
    pub fn start(&self) {
        let inner = self.inner.clone();
        tauri::async_runtime::spawn(async move { run(inner).await });
    }

    pub fn connection(&self) -> ConnectionInfo {
        lock(&self.inner.conn).clone()
    }

    pub fn is_connected(&self) -> bool {
        lock(&self.inner.conn).state == ConnState::Connected
    }

    pub fn status(&self) -> Option<Status> {
        lock(&self.inner.status).clone()
    }

    pub fn last_source(&self) -> Option<String> {
        lock(&self.inner.last_source).clone()
    }

    /// Internal call (tray, seeding).
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, CallError> {
        let result = self.inner.call(method, params).await;
        if let Ok(v) = &result {
            self.inner.observe(method, v);
        }
        result
    }

    /// A call from the frontend (`engine_call`). The app owns `hello`.
    pub async fn call_from_frontend(
        &self,
        method: &str,
        params: Value,
    ) -> Result<Value, CallError> {
        if method == "hello" {
            return Err(CallError::bad_request("The app handles hello itself."));
        }
        if method.is_empty() || method.len() > 64 {
            return Err(CallError::bad_request("Unknown method."));
        }
        if method == "session.start"
            && let Some(src) = params.get("realSourceId").and_then(Value::as_str)
        {
            *lock(&self.inner.last_source) = Some(src.to_string());
        }
        self.call(method, params).await
    }
}

impl Inner {
    async fn call(&self, method: &str, params: Value) -> Result<Value, CallError> {
        let tx = lock(&self.tx)
            .clone()
            .ok_or_else(CallError::not_connected)?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (otx, orx) = oneshot::channel();
        lock(&self.pending).insert(id, otx);
        if tx.send(encode_request(id, method, &params)).is_err() {
            lock(&self.pending).remove(&id);
            return Err(CallError::not_connected());
        }
        match tokio::time::timeout(CALL_TIMEOUT, orx).await {
            Ok(Ok(result)) => {
                if let Err(e) = &result {
                    tracing::debug!(method, code = %e.code, "engine call failed");
                }
                result
            }
            Ok(Err(_)) => Err(CallError::lost_connection()),
            Err(_) => {
                lock(&self.pending).remove(&id);
                tracing::warn!(method, "engine call timed out");
                Err(CallError::timeout())
            }
        }
    }

    /// Learn from results that pass through (config and status).
    fn observe(&self, method: &str, value: &Value) {
        match method {
            "config.get" | "config.set" | "config.import" => self.on_config(value),
            "status.get" => self.on_status(value),
            _ => {}
        }
    }

    fn on_config(&self, value: &Value) {
        match serde_json::from_value::<Config>(value.clone()) {
            Ok(config) => crate::prefs::on_config(&self.app, &config),
            Err(_) => tracing::debug!("couldn't read a config from the engine"),
        }
    }

    fn on_status(&self, value: &Value) {
        match serde_json::from_value::<Status>(value.clone()) {
            Ok(status) => {
                *lock(&self.status) = Some(status);
                crate::tray::refresh(&self.app);
            }
            Err(_) => tracing::debug!("couldn't read a status from the engine"),
        }
    }

    fn set_conn(&self, info: ConnectionInfo) {
        {
            let mut cur = lock(&self.conn);
            if *cur == info {
                return;
            }
            if cur.state != info.state {
                tracing::info!(state = ?info.state, "engine connection");
            }
            *cur = info.clone();
        }
        if info.state != ConnState::Connected {
            *lock(&self.status) = None;
        }
        let _ = self.app.emit("engine-connection", info);
        crate::tray::refresh(&self.app);
    }

    fn fail_pending(&self) {
        let pending: Vec<_> = lock(&self.pending).drain().collect();
        for (_, tx) in pending {
            let _ = tx.send(Err(CallError::lost_connection()));
        }
    }

    fn handle_line(&self, line: &str) {
        match parse_incoming(line) {
            Incoming::Response { id, result } => {
                if let Some(tx) = lock(&self.pending).remove(&id) {
                    let _ = tx.send(result);
                }
            }
            Incoming::Event { name, raw } => {
                if let Some(data) = raw.get("data") {
                    match name.as_str() {
                        "status" => self.on_status(data),
                        "config" => self.on_config(data),
                        _ => {}
                    }
                }
                let _ = self.app.emit("engine-event", raw);
            }
            Incoming::Unknown => tracing::debug!("ignored an unrecognised engine message"),
        }
    }
}

// ---------------------------------------------------------------------------
// Connection loop

#[derive(Debug)]
enum ConnectError {
    /// No engine.json, or its pipe is gone: the engine isn't running.
    NotRunning,
    /// All pipe instances are busy; retry soon.
    Busy,
    /// The engine answered `hello` with an error.
    Rejected(&'static str),
    Failed,
}

struct Connection<R, W> {
    rd: R,
    wr: W,
    buf: LineBuffer,
    backlog: VecDeque<String>,
    engine_version: Option<String>,
    protocol_version: Option<u32>,
}

async fn run(inner: Arc<Inner>) {
    let paths = crate::paths::AppPaths::from_env();
    let mut started = Instant::now();
    let mut backoff = BACKOFF_MIN;
    let mut last_spawn: Option<Instant> = None;
    let mut ever_connected = false;
    let mut was_off = false;
    loop {
        if crate::power::is_off(&paths) {
            inner.set_conn(ConnectionInfo::new(ConnState::Off, Some("Veil is off.")));
            backoff = BACKOFF_MIN;
            was_off = true;
            tokio::time::sleep(OFF_POLL).await;
            continue;
        }
        if was_off {
            // Turned back on: the engine is starting, as at launch.
            was_off = false;
            started = Instant::now();
            ever_connected = false;
            last_spawn = None;
        }
        let waiting = if !ever_connected && started.elapsed() < CONNECTING_GRACE {
            ConnState::Connecting
        } else {
            ConnState::Disconnected
        };
        match connect().await {
            Ok(conn) => {
                ever_connected = true;
                backoff = BACKOFF_MIN;
                serve(&inner, conn).await;
                inner.fail_pending();
                // Turned off: the loop says so next, without a reconnect.
                if !crate::power::is_off(&paths) {
                    inner.set_conn(ConnectionInfo::new(
                        ConnState::Disconnected,
                        Some("Lost connection to the Veil engine. Reconnecting…"),
                    ));
                }
            }
            Err(ConnectError::NotRunning) => match crate::engine_path::find_engine() {
                None => inner.set_conn(ConnectionInfo::new(
                    ConnState::EngineMissing,
                    Some("Veil's engine (veil-engine.exe) wasn't found. Reinstalling Veil fixes this."),
                )),
                Some(path) => {
                    if last_spawn.is_none_or(|t| t.elapsed() >= SPAWN_INTERVAL) {
                        last_spawn = Some(Instant::now());
                        match spawn_engine(&path) {
                            Ok(()) => tracing::debug!("started the engine"),
                            Err(e) => {
                                tracing::warn!(kind = ?e.kind(), "couldn't start the engine")
                            }
                        }
                    }
                    let message = if waiting == ConnState::Connecting {
                        "Starting the Veil engine…"
                    } else {
                        "Can't reach the Veil engine. Retrying…"
                    };
                    inner.set_conn(ConnectionInfo::new(waiting, Some(message)));
                }
            },
            Err(ConnectError::Busy) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            Err(ConnectError::Rejected(message)) => {
                inner.set_conn(ConnectionInfo::new(ConnState::Disconnected, Some(message)))
            }
            Err(ConnectError::Failed) => inner.set_conn(ConnectionInfo::new(
                waiting,
                Some("Can't reach the Veil engine. Retrying…"),
            )),
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(BACKOFF_MAX);
    }
}

fn read_engine_info() -> Option<EngineInfo> {
    let text = std::fs::read_to_string(crate::paths::AppPaths::from_env().engine_info).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

#[cfg(windows)]
async fn connect() -> Result<
    Connection<impl AsyncRead + Unpin, impl AsyncWrite + Unpin + Send + 'static>,
    ConnectError,
> {
    use tokio::net::windows::named_pipe::ClientOptions;
    const ERROR_PIPE_BUSY: i32 = 231;

    let info = read_engine_info().ok_or(ConnectError::NotRunning)?;
    let client = match ClientOptions::new().open(&info.pipe) {
        Ok(c) => c,
        Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => return Err(ConnectError::Busy),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ConnectError::NotRunning);
        }
        Err(e) => {
            tracing::debug!(kind = ?e.kind(), "pipe connect failed");
            return Err(ConnectError::Failed);
        }
    };
    let (rd, wr) = tokio::io::split(client);
    handshake(rd, wr, &info.token).await
}

#[cfg(not(windows))]
async fn connect() -> Result<Connection<tokio::io::Empty, tokio::io::Sink>, ConnectError> {
    let _ = read_engine_info();
    Err(ConnectError::NotRunning)
}

/// Send `hello` and wait for its answer. Lines that arrive before it are kept.
async fn handshake<R, W>(
    mut rd: R,
    mut wr: W,
    token: &str,
) -> Result<Connection<R, W>, ConnectError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let hello = encode_request(
        HELLO_ID,
        "hello",
        &json!({
            "token": token,
            "client": "app",
            "clientVersion": env!("CARGO_PKG_VERSION"),
            "protocolVersion": PROTOCOL_VERSION,
        }),
    );
    wr.write_all(hello.as_bytes())
        .await
        .map_err(|_| ConnectError::Failed)?;
    wr.flush().await.map_err(|_| ConnectError::Failed)?;

    let deadline = tokio::time::Instant::now() + HELLO_TIMEOUT;
    let mut buf = LineBuffer::new();
    let mut backlog = VecDeque::new();
    let mut chunk = vec![0u8; 16 * 1024];
    let result = 'wait: loop {
        let n = match tokio::time::timeout_at(deadline, rd.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => return Err(ConnectError::Failed),
            Ok(Ok(n)) => n,
        };
        for line in buf.push(&chunk[..n]).into_iter().flatten() {
            match parse_incoming(&line) {
                Incoming::Response {
                    id: HELLO_ID,
                    result,
                } => break 'wait result,
                _ => backlog.push_back(line),
            }
        }
    };
    let hello = match result {
        Ok(v) => v,
        Err(e) if e.code == "unauthorized" => {
            return Err(ConnectError::Rejected(
                "The Veil engine didn't accept the connection. Retrying…",
            ));
        }
        Err(e) => {
            tracing::warn!(code = %e.code, "engine rejected hello");
            return Err(ConnectError::Rejected(
                "The Veil engine couldn't talk to this version of the app.",
            ));
        }
    };
    Ok(Connection {
        rd,
        wr,
        buf,
        backlog,
        engine_version: hello
            .get("engineVersion")
            .and_then(Value::as_str)
            .map(str::to_string),
        protocol_version: hello
            .get("protocolVersion")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok()),
    })
}

async fn serve<R, W>(inner: &Arc<Inner>, conn: Connection<R, W>)
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let Connection {
        mut rd,
        mut wr,
        mut buf,
        backlog,
        engine_version,
        protocol_version,
    } = conn;

    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let mut writer = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if wr.write_all(line.as_bytes()).await.is_err() || wr.flush().await.is_err() {
                break;
            }
        }
    });
    *lock(&inner.tx) = Some(tx);

    let message = (protocol_version.is_some_and(|v| v != PROTOCOL_VERSION))
        .then(|| "The Veil engine is a different version than the app.".to_string());
    inner.set_conn(ConnectionInfo {
        state: ConnState::Connected,
        engine_version,
        protocol_version,
        message,
    });

    // Seed the tray and app prefs; the frontend fetches its own copy.
    let seed = inner.clone();
    tokio::spawn(async move {
        if let Ok(v) = seed.call("config.get", json!({})).await {
            seed.observe("config.get", &v);
        }
        if let Ok(v) = seed.call("status.get", json!({})).await {
            seed.observe("status.get", &v);
        }
    });

    for line in backlog {
        inner.handle_line(&line);
    }

    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        tokio::select! {
            read = rd.read(&mut chunk) => match read {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    for item in buf.push(&chunk[..n]) {
                        match item {
                            Ok(line) => inner.handle_line(&line),
                            Err(FrameError::Oversize(bytes)) => {
                                tracing::warn!(bytes, "dropped an oversize engine message")
                            }
                            Err(FrameError::InvalidUtf8) => {
                                tracing::warn!("dropped a malformed engine message")
                            }
                        }
                    }
                }
            },
            _ = &mut writer => break,
        }
    }
    *lock(&inner.tx) = None;
    writer.abort();
}

/// Start the engine detached from the app (it outlives Veil.exe).
fn spawn_engine(path: &Path) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(path);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Some(dir) = path.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    // The engine is a long-lived, detached process; we never wait on it.
    #[allow(clippy::zombie_processes)]
    let child = cmd.spawn()?;
    drop(child);
    Ok(())
}

#[cfg(test)]
mod tests {
    use tokio::io::duplex;

    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn off_is_its_own_state() {
        assert_eq!(serde_json::to_value(ConnState::Off).unwrap(), json!("off"));
    }

    #[test]
    fn connection_info_wire_shape() {
        let v = serde_json::to_value(ConnectionInfo::new(
            ConnState::EngineMissing,
            Some("missing"),
        ))
        .unwrap();
        assert_eq!(
            v,
            json!({"state": "engine_missing", "engineVersion": null, "protocolVersion": null, "message": "missing"})
        );
    }

    #[test]
    fn handshake_sends_hello_and_keeps_early_lines() {
        rt().block_on(async {
            let (client, mut server) = duplex(64 * 1024);
            let (rd, wr) = tokio::io::split(client);
            let server_task = tokio::spawn(async move {
                let mut buf = LineBuffer::new();
                let mut chunk = vec![0u8; 4096];
                let hello = loop {
                    let n = server.read(&mut chunk).await.unwrap();
                    if let Some(Ok(line)) = buf.push(&chunk[..n]).into_iter().next() {
                        break line;
                    }
                };
                let req: veil_protocol::Request = serde_json::from_str(&hello).unwrap();
                assert_eq!(req.id, Some(HELLO_ID));
                match req.call {
                    veil_protocol::Call::Hello(h) => {
                        assert_eq!(h.token, "fake-token-for-tests");
                        assert_eq!(h.client, veil_protocol::ClientKind::App);
                        assert_eq!(h.protocol_version, PROTOCOL_VERSION);
                    }
                    other => panic!("expected hello, got {other:?}"),
                }
                server
                    .write_all(
                        b"{\"event\":\"notice\",\"data\":{\"level\":\"info\",\"code\":\"x\",\"message\":\"m\"}}\n{\"id\":0,\"ok\":true,\"result\":{\"engineVersion\":\"9.9.9\",\"protocolVersion\":1,\"capabilities\":[]}}\n",
                    )
                    .await
                    .unwrap();
                server
            });
            let conn = handshake(rd, wr, "fake-token-for-tests").await.unwrap();
            assert_eq!(conn.engine_version.as_deref(), Some("9.9.9"));
            assert_eq!(conn.protocol_version, Some(1));
            assert_eq!(conn.backlog.len(), 1);
            drop(server_task.await.unwrap());
        });
    }

    #[test]
    fn handshake_reports_unauthorized() {
        rt().block_on(async {
            let (client, mut server) = duplex(4096);
            let (rd, wr) = tokio::io::split(client);
            server
                .write_all(b"{\"id\":0,\"ok\":false,\"error\":{\"code\":\"unauthorized\",\"message\":\"bad token\"}}\n")
                .await
                .unwrap();
            let r = handshake(rd, wr, "wrong").await;
            assert!(matches!(r, Err(ConnectError::Rejected(_))));
        });
    }

    #[test]
    fn handshake_fails_on_eof() {
        rt().block_on(async {
            let (client, server) = duplex(4096);
            drop(server);
            let (rd, wr) = tokio::io::split(client);
            assert!(matches!(
                handshake(rd, wr, "t").await,
                Err(ConnectError::Failed)
            ));
        });
    }
}
