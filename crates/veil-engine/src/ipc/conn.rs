//! One client connection, independent of the transport.
//!
//! - The first line must be `hello` with the right token and protocol
//!   version. Anything else, or a wrong token, gets an error (when it has an
//!   id) and the connection is closed.
//! - After that: a line with an `id` is a request and always gets exactly one
//!   response; a line without one is a notification and never does.
//! - Unknown methods → `unknown_method`; bad params → `bad_request`. Error
//!   messages never echo what the client sent.
//! - Events go to the connection only once it's authenticated.
//! - `paste.check` runs on the connection's own paste thread, so a long paste
//!   never holds up the calls behind it on the pipe (`discord.regions`).
//!   Replies carry the request's id and may come back out of order.

use std::sync::Arc;

use crossbeam_channel::{Sender, TrySendError, bounded};
use serde_json::Value;
use veil_protocol::{Call, ErrorCode, PasteCheck, Request, Response};

use crate::engine::{ApiError, ClientCtx, Engine};
use crate::events::{Outbound, encode_line};

/// Every method name in `veil_protocol::Call`. A call that parses is handled
/// whether it is listed here or not; this list tells a misspelt method
/// (`unknown_method`) from a known one with bad params (`bad_request`), and
/// the tests check every method is either guarded or deliberately open.
pub const METHODS: &[&str] = &[
    "hello",
    "config.get",
    "config.set",
    "status.get",
    "health.check",
    "sources.list",
    "discord.attach",
    "discord.regions",
    "session.prepare",
    "session.start",
    "session.stop",
    "practice.set",
    "control.panic",
    "control.pause",
    "control.pickHide",
    "control.hideFrontApp",
    "control.clearManual",
    "control.preview",
    "control.highlights",
    "discord.hideShown",
    "paste.check",
    "control.protectionOff",
    "control.protectionOn",
    "control.spotlight",
    "control.reveal",
    "control.clearReveals",
    "pause.setImage",
    "pause.clearImage",
    "pause.getImage",
    "notSure.answer",
    "safeStart.check",
    "safeStart.hide",
    "vault.add",
    "vault.list",
    "vault.remove",
    "vault.clear",
    "reports.list",
    "reports.get",
    "reports.delete",
    "reports.clear",
    "lifetime.get",
    "lifetime.reset",
    "perf.get",
    "lock.status",
    "lock.unlock",
    "lock.lock",
    "lock.set",
    "lock.clear",
    "config.export",
    "config.importPreview",
    "config.import",
    "browser.attach",
    "browser.scan",
    "browser.page",
    "browser.gone",
    "engine.shutdown",
];

/// Pastes that can wait for the paste thread. More get `not_ready` at once
/// (the Discord mod then lets the paste through unchecked).
const PASTE_QUEUE: usize = 16;

struct PasteJob {
    id: Option<u64>,
    check: PasteCheck,
}

/// Methods the PIN lock guards: while a PIN is set, the calling connection
/// must be unlocked (`lock.unlock`), else the call is refused with `locked`.
/// Reviewed one by one: everything that changes settings or lets viewers
/// see more than before.
///
/// Left open on purpose: reading (`config.get`, `config.export`,
/// `config.importPreview`, `status.get`, `health.check`, `sources.list`,
/// `pause.getImage`, `lock.status`, `paste.check`); starting, switching and
/// stopping protection and practice (stopping turns the protected window
/// black, never raw); the Discord mod's reports; and everything that only
/// covers more or puts cover back: panic, pause, click to hide, hide the
/// front app, spotlight (it curtains, its window is still protected), hide
/// a shown DM again, cover reveals again, protection back on, the viewer
/// preview and highlights (on the user's own screen only). `lock.*` methods
/// check the PIN themselves. One more weakening action isn't a method: a
/// Discord mod's Show (`shown` in `discord.regions`) needs its connection
/// unlocked too, see `Engine::discord_regions`. Hotkeys for guarded actions
/// don't act while a PIN is set (`Engine::on_hotkey`). Nor is Show on a
/// "not sure" prompt: `notSure.answer` is open for Keep, but `show` needs
/// the connection unlocked (`Engine::handle`). Also open: the safe-start
/// check and its "Hide it" (minimizing only covers more), adding to the
/// secrets vault and listing it, and stream reports, the lifetime counter
/// and the performance meter (none of them change what viewers see).
/// Removing or clearing vault values is guarded: it stops hiding them. The
/// browser extension's calls are open too: only a browser connection may
/// make them (`Engine::handle`), and it holds no PIN to unlock with; what
/// it vouches for has its own guards (`engine/browser.rs`). Turning Veil
/// off (`engine.shutdown`) is guarded: it ends protection until the user
/// starts Veil again.
pub const GUARDED: &[&str] = &[
    "config.set",
    "config.import",
    "control.protectionOff",
    "control.reveal",
    "control.clearManual",
    "pause.setImage",
    "pause.clearImage",
    "vault.remove",
    "vault.clear",
    "engine.shutdown",
];

/// Does this method need an unlocked connection while a PIN is set?
pub fn guarded(method: &str) -> bool {
    GUARDED.contains(&method)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Close,
}

pub struct Connection {
    engine: Arc<Engine>,
    ctx: ClientCtx,
    authed: bool,
    out: Sender<Outbound>,
    /// The paste thread's queue, started on the first `paste.check`.
    paste_jobs: Option<Sender<PasteJob>>,
}

impl Connection {
    /// `out` is this connection's outbound queue (drained by its writer).
    pub fn new(engine: Arc<Engine>, pid: Option<u32>, out: Sender<Outbound>) -> Self {
        let ctx = engine.connect(pid);
        Self {
            engine,
            ctx,
            authed: false,
            out,
            paste_jobs: None,
        }
    }

    pub fn ctx(&self) -> &ClientCtx {
        &self.ctx
    }

    pub fn authenticated(&self) -> bool {
        self.authed
    }

    fn reply(&self, id: Option<u64>, result: Result<Value, ApiError>) {
        reply(&self.out, id, result);
    }

    /// Hand a `paste.check` to the paste thread (started now if needed).
    fn queue_paste(&mut self, id: Option<u64>, check: PasteCheck) {
        let mut job = PasteJob { id, check };
        if let Some(tx) = &self.paste_jobs {
            match tx.try_send(job) {
                Ok(()) => return,
                Err(TrySendError::Full(_)) => {
                    self.reply(id, Err(ApiError::not_ready("too many pastes waiting")));
                    return;
                }
                // The thread is gone: start another below.
                Err(TrySendError::Disconnected(back)) => job = back,
            }
        }
        let Some(tx) = self.spawn_paste_thread() else {
            tracing::warn!(conn = self.ctx.conn, "couldn't start the paste thread");
            self.reply(
                id,
                Err(ApiError::new(
                    ErrorCode::Internal,
                    "couldn't check the paste",
                )),
            );
            return;
        };
        if tx.try_send(job).is_err() {
            self.reply(id, Err(ApiError::not_ready("too many pastes waiting")));
        }
        self.paste_jobs = Some(tx);
    }

    fn spawn_paste_thread(&self) -> Option<Sender<PasteJob>> {
        let (tx, rx) = bounded::<PasteJob>(PASTE_QUEUE);
        let engine = self.engine.clone();
        let ctx = self.ctx.clone();
        let out = self.out.clone();
        // Its logs go where this connection's go.
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        std::thread::Builder::new()
            .name("veil-ipc-paste".into())
            .spawn(move || {
                tracing::dispatcher::with_default(&dispatch, || {
                    // Ends when the connection (the only sender) is dropped.
                    for job in rx {
                        let result = engine.handle(&ctx, Call::PasteCheck(job.check));
                        reply(&out, job.id, result);
                    }
                });
            })
            .ok()?;
        Some(tx)
    }

    /// Handle one complete line.
    pub fn on_line(&mut self, line: &[u8]) -> Flow {
        let value: Value = match serde_json::from_slice(line) {
            Ok(v @ Value::Object(_)) => v,
            _ => {
                if !self.authed {
                    tracing::warn!(conn = self.ctx.conn, "first message wasn't JSON; closing");
                    return Flow::Close;
                }
                tracing::debug!(
                    conn = self.ctx.conn,
                    "ignored a line that isn't a JSON object"
                );
                return Flow::Continue;
            }
        };
        let id = value.get("id").and_then(Value::as_u64);
        let method = value
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_owned);

        if !self.authed || method.as_deref() == Some("hello") {
            return self.on_hello(id, method.as_deref(), value);
        }
        let Some(method) = method else {
            self.reply(id, Err(ApiError::bad_request("missing method")));
            return Flow::Continue;
        };
        // A call that parses is a method the protocol knows, listed in
        // METHODS or not: the list only names the error for one that doesn't.
        let request: Request = match serde_json::from_value(value) {
            Ok(r) => r,
            Err(_) => {
                let err = if METHODS.contains(&method.as_str()) {
                    ApiError::bad_request(format!("invalid params for {method}"))
                } else {
                    ApiError::new(ErrorCode::UnknownMethod, "unknown method")
                };
                self.reply(id, Err(err));
                return Flow::Continue;
            }
        };
        let call = match request.call {
            Call::PasteCheck(check) => {
                self.queue_paste(request.id, check);
                return Flow::Continue;
            }
            call => call,
        };
        let result = self.engine.handle(&self.ctx, call);
        if let Err(e) = &result {
            tracing::debug!(conn = self.ctx.conn, method, code = ?e.code, "call failed");
        }
        self.reply(request.id, result);
        Flow::Continue
    }

    fn on_hello(&mut self, id: Option<u64>, method: Option<&str>, value: Value) -> Flow {
        let hello = match (method, serde_json::from_value::<Request>(value)) {
            (
                Some("hello"),
                Ok(Request {
                    call: Call::Hello(h),
                    ..
                }),
            ) => h,
            _ => {
                tracing::warn!(
                    conn = self.ctx.conn,
                    "first message wasn't a valid hello; closing"
                );
                self.reply(
                    id,
                    Err(ApiError::new(
                        ErrorCode::Unauthorized,
                        "send hello with the engine token first",
                    )),
                );
                return Flow::Close;
            }
        };
        match self.engine.authenticate(&mut self.ctx, &hello) {
            Ok(result) => {
                self.reply(
                    id,
                    serde_json::to_value(result).map_err(|_| ApiError::internal("encode failed")),
                );
                if !self.authed {
                    self.authed = true;
                    self.engine.subscribe(self.ctx.conn, self.out.clone());
                }
                Flow::Continue
            }
            Err(e) => {
                self.reply(id, Err(e));
                Flow::Close
            }
        }
    }

    /// The transport closed (or we closed it).
    pub fn closed(&mut self) {
        self.engine.disconnect(self.ctx.conn);
        self.authed = false;
    }
}

fn send(out: &Sender<Outbound>, response: &Response) {
    match encode_line(response) {
        // Responses must not be dropped: block if the queue is full.
        Ok(line) => {
            let _ = out.send(Outbound::Line(line.into()));
        }
        Err(_) => tracing::error!("couldn't encode a response"),
    }
}

fn reply(out: &Sender<Outbound>, id: Option<u64>, result: Result<Value, ApiError>) {
    let Some(id) = id else { return };
    let response = match result {
        Ok(v) => Response {
            id,
            ok: true,
            result: Some(v),
            error: None,
        },
        Err(e) => Response::err(id, e.code, e.message),
    };
    send(out, &response);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Harness, TOKEN};
    use crossbeam_channel::Receiver;
    use std::time::Duration;
    use veil_protocol::{ClientKind, Empty, Hello, PROTOCOL_VERSION};

    fn conn(h: &Harness) -> (Connection, Receiver<Outbound>) {
        let (tx, rx) = bounded(64);
        (Connection::new(h.engine.clone(), Some(4242), tx), rx)
    }

    fn lines(rx: &Receiver<Outbound>) -> Vec<Value> {
        rx.try_iter()
            .filter_map(|o| match o {
                Outbound::Line(l) => Some(serde_json::from_str(&l).unwrap()),
                Outbound::Close => None,
            })
            .collect()
    }

    fn hello_line(token: &str) -> String {
        hello_as(token, ClientKind::Test)
    }

    fn hello_as(token: &str, client: ClientKind) -> String {
        serde_json::to_string(&Request {
            id: Some(1),
            call: Call::Hello(Hello {
                token: token.into(),
                client,
                client_version: "0".into(),
                protocol_version: PROTOCOL_VERSION,
            }),
        })
        .unwrap()
    }

    /// Replies only (events go to the same queue).
    fn answers(rx: &Receiver<Outbound>) -> Vec<Value> {
        lines(rx)
            .into_iter()
            .filter(|l| l.get("id").is_some())
            .collect()
    }

    /// The browser extension's calls as `veil-browser-host` sends them, over
    /// a real connection: every one reaches the engine. (The engine's own
    /// tests call `Engine::handle` directly and the host's talk to a fake
    /// engine, so neither saw this pipe refuse them as unknown methods.)
    #[test]
    fn the_browser_extension_attaches_and_reports_over_a_connection() {
        let h = Harness::new();
        let (mut c, rx) = conn(&h);
        c.on_line(hello_as(TOKEN, ClientKind::Browser).as_bytes());
        assert_eq!(answers(&rx)[0]["ok"], true);

        c.on_line(
            br#"{"id":2,"method":"browser.attach","params":{"browser":"chrome","browserPid":0,"extensionVersion":"0.2.1"}}"#,
        );
        c.on_line(br#"{"id":3,"method":"browser.scan","params":{"blocks":[]}}"#);
        c.on_line(br#"{"method":"browser.page","params":{"seq":1,"window":{"id":7}}}"#);
        c.on_line(br#"{"method":"browser.gone","params":{"window":7}}"#);
        let out = answers(&rx);
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(out[0]["id"], 2);
        assert_eq!(out[0]["ok"], true, "{out:?}");
        assert_eq!(out[0]["result"]["active"], false);
        assert_eq!(out[1]["id"], 3);
        assert_eq!(out[1]["ok"], true, "{out:?}");
        assert!(out[1]["result"]["hits"].as_array().unwrap().is_empty());

        // Bad params on a browser call are bad params, not an unknown method.
        c.on_line(br#"{"id":4,"method":"browser.scan","params":{"blocks":7}}"#);
        assert_eq!(answers(&rx)[0]["error"]["code"], "bad_request");
    }

    #[test]
    fn every_call_variant_is_a_known_method() {
        let calls = vec![
            Call::ConfigGet(Empty {}),
            Call::StatusGet(Empty {}),
            Call::HealthCheck(Empty {}),
            Call::SourcesList(Empty {}),
            Call::SessionPrepare(Empty {}),
            Call::ControlHideFrontApp(veil_protocol::HideFront::default()),
            Call::ControlClearManual(Empty {}),
            Call::DiscordHideShown(Empty {}),
            Call::PasteCheck(veil_protocol::PasteCheck::default()),
            Call::ControlProtectionOff(veil_protocol::ProtectionOff::default()),
            Call::ControlProtectionOn(Empty {}),
            Call::ControlSpotlight(veil_protocol::SpotlightParams::default()),
            Call::ControlReveal(Empty {}),
            Call::ControlClearReveals(Empty {}),
            Call::PauseSetImage(veil_protocol::PauseImageData::default()),
            Call::PauseClearImage(Empty {}),
            Call::PauseGetImage(Empty {}),
            Call::NotSureAnswer(veil_protocol::NotSureAnswer {
                id: "x".into(),
                choice: veil_protocol::NotSureChoice::Keep,
            }),
            Call::SafeStartCheck(veil_protocol::SafeStartCheck::default()),
            Call::SafeStartHide(veil_protocol::SafeStartHide::default()),
            Call::VaultAdd(veil_protocol::VaultAdd::default()),
            Call::VaultList(Empty {}),
            Call::VaultRemove(veil_protocol::VaultRemove::default()),
            Call::VaultClear(Empty {}),
            Call::ReportsList(Empty {}),
            Call::ReportsGet(veil_protocol::ReportId::default()),
            Call::ReportsDelete(veil_protocol::ReportId::default()),
            Call::ReportsClear(Empty {}),
            Call::LifetimeGet(Empty {}),
            Call::LifetimeReset(Empty {}),
            Call::PerfGet(Empty {}),
            Call::LockStatus(Empty {}),
            Call::LockUnlock(veil_protocol::PinUnlock::default()),
            Call::LockLock(Empty {}),
            Call::LockSet(veil_protocol::PinSet::default()),
            Call::LockClear(veil_protocol::PinClear::default()),
            Call::ConfigExport(Empty {}),
            Call::ConfigImportPreview(veil_protocol::SettingsText::default()),
            Call::ConfigImport(veil_protocol::SettingsText::default()),
            Call::BrowserAttach(veil_protocol::BrowserAttach {
                browser: veil_protocol::BrowserKind::Chrome,
                browser_pid: 0,
                extension_version: String::new(),
            }),
            Call::BrowserScan(veil_protocol::BrowserScan::default()),
            Call::BrowserPage(veil_protocol::BrowserPage::default()),
            Call::BrowserGone(veil_protocol::BrowserGone::default()),
            Call::EngineShutdown(Empty {}),
        ];
        for c in calls {
            let v = serde_json::to_value(Request { id: None, call: c }).unwrap();
            assert!(METHODS.contains(&v["method"].as_str().unwrap()));
        }
        assert_eq!(METHODS.len(), 56);
    }

    /// Every method is either guarded or deliberately open: a new method
    /// fails here until someone decides which.
    #[test]
    fn every_method_is_guarded_or_deliberately_open() {
        const OPEN: &[&str] = &[
            "hello",
            "config.get",
            "status.get",
            "health.check",
            "sources.list",
            "discord.attach",
            "discord.regions",
            "session.prepare",
            "session.start",
            "session.stop",
            "practice.set",
            "control.panic",
            "control.pause",
            "control.pickHide",
            "control.hideFrontApp",
            "control.preview",
            "control.highlights",
            "discord.hideShown",
            "paste.check",
            "control.protectionOn",
            "control.spotlight",
            "control.clearReveals",
            "pause.getImage",
            "lock.status",
            "lock.unlock",
            "lock.lock",
            "lock.set",
            "lock.clear",
            "config.export",
            "config.importPreview",
            "notSure.answer",
            "safeStart.check",
            "safeStart.hide",
            "vault.add",
            "vault.list",
            "reports.list",
            "reports.get",
            "reports.delete",
            "reports.clear",
            "lifetime.get",
            "lifetime.reset",
            "perf.get",
            "browser.attach",
            "browser.scan",
            "browser.page",
            "browser.gone",
        ];
        for m in METHODS {
            assert!(
                guarded(m) != OPEN.contains(m),
                "{m} must be either guarded or open, not both or neither"
            );
        }
        for m in GUARDED.iter().chain(OPEN) {
            assert!(METHODS.contains(m), "{m} isn't a method");
        }
        assert_eq!(GUARDED.len() + OPEN.len(), METHODS.len());
    }

    #[test]
    fn wrong_token_closes_with_unauthorized() {
        let h = Harness::new();
        let (mut c, rx) = conn(&h);
        assert_eq!(
            c.on_line(hello_line("not-the-token").as_bytes()),
            Flow::Close
        );
        let out = lines(&rx);
        assert_eq!(out[0]["error"]["code"], "unauthorized");
        assert!(!c.authenticated());
        // Only the harness's own subscriber.
        assert_eq!(h.engine.hub().len(), 1);
    }

    #[test]
    fn anything_before_hello_closes() {
        let h = Harness::new();
        let (mut c, rx) = conn(&h);
        assert_eq!(
            c.on_line(br#"{"id":1,"method":"status.get","params":{}}"#),
            Flow::Close
        );
        assert_eq!(lines(&rx)[0]["error"]["code"], "unauthorized");
        let (mut c, _rx) = conn(&h);
        assert_eq!(c.on_line(b"not json"), Flow::Close);
        let (mut c, rx) = conn(&h);
        assert_eq!(
            c.on_line(br#"{"method":"status.get","params":{}}"#),
            Flow::Close
        );
        assert!(lines(&rx).is_empty(), "notifications never get replies");
    }

    #[test]
    fn wrong_protocol_version_is_unsupported() {
        let h = Harness::new();
        let (mut c, rx) = conn(&h);
        let line = hello_line(TOKEN).replace(
            &format!("\"protocolVersion\":{PROTOCOL_VERSION}"),
            "\"protocolVersion\":999",
        );
        assert_eq!(c.on_line(line.as_bytes()), Flow::Close);
        assert_eq!(lines(&rx)[0]["error"]["code"], "unsupported");
    }

    #[test]
    fn requests_notifications_and_errors() {
        let h = Harness::new();
        let (mut c, rx) = conn(&h);
        assert_eq!(c.on_line(hello_line(TOKEN).as_bytes()), Flow::Continue);
        let out = lines(&rx);
        assert_eq!(out[0]["id"], 1);
        assert_eq!(out[0]["ok"], true);
        assert_eq!(out[0]["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert!(out[0]["result"]["capabilities"].as_array().unwrap().len() > 5);
        assert_eq!(c.ctx().kind, Some(ClientKind::Test));
        assert_eq!(c.ctx().pid, Some(4242));

        // Request -> one response.
        c.on_line(br#"{"id":2,"method":"status.get","params":{}}"#);
        let out = lines(&rx);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["id"], 2);
        assert_eq!(out[0]["result"]["state"], "idle");

        // Notification -> nothing, even on error.
        c.on_line(br#"{"method":"control.panic","params":{}}"#);
        c.on_line(br#"{"method":"no.such","params":{}}"#);
        assert!(lines(&rx).is_empty());

        // Unknown method / bad params / missing method / garbage.
        c.on_line(br#"{"id":3,"method":"no.such","params":{}}"#);
        c.on_line(br#"{"id":4,"method":"control.pickHide","params":{"mode":"lasso"}}"#);
        c.on_line(br#"{"id":5,"params":{}}"#);
        assert_eq!(c.on_line(b"[1,2,3]"), Flow::Continue);
        let out = lines(&rx);
        assert_eq!(out[0]["error"]["code"], "unknown_method");
        assert_eq!(out[1]["error"]["code"], "bad_request");
        assert!(
            !out[1]["error"]["message"]
                .as_str()
                .unwrap()
                .contains("lasso")
        );
        assert_eq!(out[2]["error"]["code"], "bad_request");
        assert_eq!(out.len(), 3);

        // A second hello is answered, not an error.
        c.on_line(hello_line(TOKEN).as_bytes());
        assert_eq!(lines(&rx)[0]["ok"], true);

        assert_eq!(h.engine.hub().len(), 2);
        c.closed();
        assert_eq!(h.engine.hub().len(), 1);
    }

    /// A `tracing` writer that keeps everything logged, for leak checks.
    #[derive(Clone, Default)]
    struct LogSink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for LogSink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if let Ok(mut v) = self.0.lock() {
                v.extend_from_slice(buf);
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn paste_check_answers_with_categories_and_never_logs_the_text() {
        let sink = LogSink::default();
        let writer = sink.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();
        let h = Harness::new();
        let (mut c, rx) = conn(&h);
        // Synthetic secrets, assembled at runtime.
        let token = format!("ghp_{}", "FAKE0123456789abcdefFAKE0123456789ab");
        let password = "Tr0ub4dor&3xFAKE";
        tracing::subscriber::with_default(subscriber, || {
            c.on_line(hello_line(TOKEN).as_bytes());
            let req = |id: u64, text: &str| {
                serde_json::json!({"id": id, "method": "paste.check", "params": {"text": text}})
                    .to_string()
            };
            c.on_line(req(2, &format!("my key {token} ok")).as_bytes());
            c.on_line(req(3, password).as_bytes());
            c.on_line(req(4, "see you at 5").as_bytes());
            // Bad params: the error never echoes what was sent.
            c.on_line(
                format!(r#"{{"id":5,"method":"paste.check","params":{{"txt":"{password}"}}}}"#)
                    .as_bytes(),
            );
        });
        let out = replies(&rx, 5);
        assert_eq!(
            out[&2]["result"]["categories"],
            serde_json::json!(["api_key"])
        );
        assert_eq!(
            out[&3]["result"]["categories"],
            serde_json::json!(["password"])
        );
        assert_eq!(out[&4]["result"]["categories"], serde_json::json!([]));
        assert_eq!(out[&5]["error"]["code"], "bad_request");
        let replies = serde_json::to_string(&out.values().collect::<Vec<_>>()).unwrap();
        let logged = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        assert!(
            logged.contains("paste checked"),
            "the scan ran under the capture"
        );
        for secret in [token.as_str(), password, "see you at 5"] {
            assert!(!logged.contains(secret), "logged a pasted text");
            assert!(!replies.contains(secret), "echoed a pasted text");
        }
    }

    /// The next `n` replies (paste checks answer from their own thread), by id.
    fn replies(rx: &Receiver<Outbound>, n: usize) -> std::collections::BTreeMap<u64, Value> {
        let mut out = std::collections::BTreeMap::new();
        while out.len() < n {
            match rx.recv_timeout(Duration::from_secs(20)) {
                Ok(Outbound::Line(l)) => {
                    let v: Value = serde_json::from_str(&l).unwrap();
                    if let Some(id) = v["id"].as_u64() {
                        out.insert(id, v);
                    }
                }
                Ok(Outbound::Close) => {}
                Err(_) => panic!("only {} of {n} replies came", out.len()),
            }
        }
        out
    }

    #[test]
    fn a_long_paste_check_never_holds_up_the_calls_behind_it() {
        let h = Harness::new();
        let (mut c, rx) = conn(&h);
        c.on_line(hello_line(TOKEN).as_bytes());
        lines(&rx);
        // About 400 KB of synthetic words: a long scan.
        let text = "lorem ipsum 12 dolor sit amet ".repeat(13_000);
        let req = serde_json::json!({"id": 2, "method": "paste.check", "params": {"text": text}});
        c.on_line(req.to_string().as_bytes());
        c.on_line(br#"{"id":3,"method":"status.get","params":{}}"#);
        let first = match rx.recv_timeout(Duration::from_secs(20)) {
            Ok(Outbound::Line(l)) => serde_json::from_str::<Value>(&l).unwrap(),
            _ => panic!("no reply"),
        };
        assert_eq!(first["id"], 3, "status.get waited behind the paste");
        let rest = replies(&rx, 1);
        assert_eq!(rest[&2]["ok"], true);
        assert_eq!(rest[&2]["result"]["categories"], serde_json::json!([]));
    }

    #[cfg(windows)]
    #[test]
    fn vault_calls_never_log_or_echo_the_value_or_label() {
        let sink = LogSink::default();
        let writer = sink.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();
        let h = Harness::new();
        let (mut c, rx) = conn(&h);
        // Synthetic, obviously fake.
        let value = format!("fake-vault-{}", "Q7xLm2Rt9Kp");
        let label = "Fake label Zebra";
        tracing::subscriber::with_default(subscriber, || {
            c.on_line(hello_line(TOKEN).as_bytes());
            let add = serde_json::json!({"id": 2, "method": "vault.add", "params": {"label": label, "value": value}});
            c.on_line(add.to_string().as_bytes());
            c.on_line(add.to_string().replace("\"id\":2", "\"id\":3").as_bytes());
            c.on_line(br#"{"id":4,"method":"vault.list","params":{}}"#);
            // Bad params: the error never echoes them.
            let bad = serde_json::json!({"id": 5, "method": "vault.add", "params": {"label": label, "valu": value}});
            c.on_line(bad.to_string().as_bytes());
            c.on_line(br#"{"id":6,"method":"vault.clear","params":{}}"#);
        });
        let out = lines(&rx);
        // Replies by id (health events go out too).
        let reply = |id: u64| {
            out.iter()
                .find(|m| m["id"] == id)
                .cloned()
                .unwrap_or_default()
        };
        assert_eq!(reply(2)["result"]["label"], label, "the app sees its label");
        assert_eq!(reply(3)["error"]["code"], "bad_request", "a duplicate");
        assert_eq!(
            reply(4)["result"]["entries"].as_array().map(Vec::len),
            Some(1)
        );
        assert_eq!(reply(5)["error"]["code"], "bad_request");
        assert_eq!(reply(6)["ok"], true);
        let replies = serde_json::to_string(&out).unwrap();
        let logged = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        assert!(
            logged.contains("value added"),
            "the calls ran under the capture"
        );
        assert!(!replies.contains(&value), "a reply carried the value");
        for secret in [value.as_str(), label, "Q7xLm2Rt9Kp"] {
            assert!(!logged.contains(secret), "logged a vault value or label");
        }
    }

    #[test]
    fn pins_are_never_logged_or_echoed() {
        let sink = LogSink::default();
        let writer = sink.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();
        let h = Harness::new();
        let (mut c, rx) = conn(&h);
        let (pin, wrong) = ("90817263", "11223344");
        tracing::subscriber::with_default(subscriber, || {
            c.on_line(hello_line(TOKEN).as_bytes());
            let req = |id: u64, method: &str, params: serde_json::Value| {
                serde_json::json!({"id": id, "method": method, "params": params}).to_string()
            };
            c.on_line(req(2, "lock.set", serde_json::json!({"pin": pin})).as_bytes());
            c.on_line(req(3, "lock.lock", serde_json::json!({})).as_bytes());
            c.on_line(req(4, "config.set", serde_json::json!({"config": {}})).as_bytes());
            c.on_line(req(5, "lock.unlock", serde_json::json!({"pin": wrong})).as_bytes());
            c.on_line(req(6, "lock.unlock", serde_json::json!({"pin": pin})).as_bytes());
            c.on_line(req(7, "lock.clear", serde_json::json!({"pin": wrong})).as_bytes());
            // Bad params: the error never echoes them.
            c.on_line(req(8, "lock.unlock", serde_json::json!({"pn": pin})).as_bytes());
            c.on_line(req(9, "lock.status", serde_json::json!({})).as_bytes());
        });
        let all = lines(&rx);
        assert!(all.iter().any(|v| v["event"] == "lock"));
        let out: Vec<&Value> = all.iter().filter(|v| v.get("id").is_some()).collect();
        assert_eq!(out[1]["result"]["ok"], true);
        assert_eq!(out[3]["error"]["code"], "locked");
        assert_eq!(out[4]["result"]["ok"], false);
        assert_eq!(out[5]["result"]["ok"], true);
        assert_eq!(out[6]["result"]["ok"], false);
        assert_eq!(out[7]["error"]["code"], "bad_request");
        assert_eq!(out[8]["result"]["set"], true);
        let replies = serde_json::to_string(&all).unwrap();
        let logged = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        assert!(
            logged.contains("PIN set"),
            "the calls ran under the capture"
        );
        for secret in [pin, wrong] {
            assert!(!logged.contains(secret), "logged a PIN");
            assert!(!replies.contains(secret), "echoed a PIN");
        }
    }

    #[test]
    fn events_only_after_auth() {
        let h = Harness::new();
        let (mut c, rx) = conn(&h);
        h.engine
            .notice(veil_protocol::NoticeLevel::Info, "x", "before");
        assert!(lines(&rx).is_empty());
        c.on_line(hello_line(TOKEN).as_bytes());
        lines(&rx);
        h.engine
            .notice(veil_protocol::NoticeLevel::Info, "x", "after");
        let out = lines(&rx);
        assert_eq!(out[0]["event"], "notice");
        assert_eq!(out[0]["data"]["message"], "after");
    }
}
