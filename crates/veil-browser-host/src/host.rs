//! The host's main loop: stdin frames and engine lines come in on one
//! channel, the router decides, and we write to stdout or the pipe. Until
//! the engine answers `hello`, we try again every [`Settings::retry`].

use std::io::{self, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::Value;
use veil_protocol::{Call, ClientKind, Hello, PROTOCOL_VERSION, Request};

use crate::frame::{self, Frame};
use crate::router::{Counts, HELLO_ID, Out, Router};

pub enum Input {
    Extension(Vec<u8>),
    ExtensionTooLarge,
    ExtensionClosed,
    /// A line from engine connection number `.0`.
    Engine(u64, Vec<u8>),
    EngineClosed(u64),
}

/// A live engine connection. Dropping it closes the pipe.
pub trait EngineLink {
    fn send(&mut self, line: &[u8]) -> io::Result<()>;
}

pub struct Connected<L> {
    pub link: L,
    pub token: String,
}

pub trait Connect {
    type Link: EngineLink;
    /// Open connection `generation`; its lines and its end arrive on `tx`.
    fn connect(&mut self, generation: u64, tx: Sender<Input>) -> io::Result<Connected<Self::Link>>;
}

#[derive(Debug, Clone, Copy)]
pub struct Settings {
    pub retry: Duration,
    pub hello_timeout: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            retry: Duration::from_secs(2),
            hello_timeout: Duration::from_secs(5),
        }
    }
}

enum State<L> {
    Waiting { retry_at: Instant },
    Hello { link: L, deadline: Instant },
    Connected { link: L },
}

/// Run until the extension goes away (stdin ends or stdout breaks).
pub fn run<C: Connect>(
    connector: &mut C,
    from_extension: impl Read + Send + 'static,
    to_extension: &mut impl Write,
    browser_pid: u32,
    settings: Settings,
) -> Counts {
    let (tx, rx) = mpsc::channel();
    spawn_extension_reader(from_extension, tx.clone());
    let mut router = Router::new(browser_pid);
    let mut state: State<C::Link> = State::Waiting {
        retry_at: Instant::now(),
    };
    let mut generation = 0u64;
    let mut out = Vec::new();

    loop {
        let now = Instant::now();
        if let State::Waiting { retry_at } = state
            && now >= retry_at
        {
            generation += 1;
            state = match start(connector, generation, tx.clone()) {
                Some(link) => State::Hello {
                    link,
                    deadline: now + settings.hello_timeout,
                },
                None => {
                    out.extend(router.on_disconnected());
                    State::Waiting {
                        retry_at: now + settings.retry,
                    }
                }
            };
        }

        if !deliver(&mut out, &mut state, &mut router, to_extension, settings) {
            break;
        }
        let now = Instant::now();
        let wait = match &state {
            State::Waiting { retry_at } => retry_at.saturating_duration_since(now),
            State::Hello { deadline, .. } => deadline.saturating_duration_since(now),
            State::Connected { .. } => Duration::from_secs(3600),
        };
        let input = match rx.recv_timeout(wait) {
            Ok(input) => Some(input),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match input {
            None => {
                if let State::Hello { deadline, .. } = state
                    && Instant::now() >= deadline
                {
                    log("the engine didn't answer hello");
                    state = lost(&mut router, &mut out, settings);
                }
            }
            Some(Input::Extension(bytes)) => out.extend(router.on_extension(&bytes)),
            Some(Input::ExtensionTooLarge) => {
                log("dropped an oversized message from the extension")
            }
            Some(Input::ExtensionClosed) => break,
            Some(Input::Engine(g, line)) if g == generation => match state {
                State::Hello { link, deadline } => match hello_reply(&line) {
                    Some(true) => {
                        log("connected to the engine");
                        out.extend(router.on_connected());
                        state = State::Connected { link };
                    }
                    Some(false) => {
                        log("the engine refused hello");
                        drop(link);
                        state = lost(&mut router, &mut out, settings);
                    }
                    None => state = State::Hello { link, deadline },
                },
                State::Connected { .. } => out.extend(router.on_engine(&line)),
                State::Waiting { .. } => {}
            },
            Some(Input::EngineClosed(g)) if g == generation => {
                if !matches!(state, State::Waiting { .. }) {
                    log("the engine connection closed");
                    state = lost(&mut router, &mut out, settings);
                }
            }
            Some(Input::Engine(..) | Input::EngineClosed(_)) => {}
        }
    }
    router.counts()
}

/// Connect and say hello. `None` when the engine isn't there.
fn start<C: Connect>(connector: &mut C, generation: u64, tx: Sender<Input>) -> Option<C::Link> {
    let Connected { mut link, token } = connector.connect(generation, tx).ok()?;
    let hello = Request {
        id: Some(HELLO_ID),
        call: Call::Hello(Hello {
            token,
            client: ClientKind::Browser,
            client_version: env!("CARGO_PKG_VERSION").to_string(),
            protocol_version: PROTOCOL_VERSION,
        }),
    };
    let mut line = serde_json::to_vec(&hello).ok()?;
    line.push(b'\n');
    link.send(&line).ok()?;
    Some(link)
}

/// `Some(accepted)` when `line` is the reply to our hello.
fn hello_reply(line: &[u8]) -> Option<bool> {
    let msg: Value = serde_json::from_slice(line).ok()?;
    (msg.get("id")?.as_u64()? == HELLO_ID).then(|| msg.get("ok") == Some(&Value::Bool(true)))
}

fn lost<L>(router: &mut Router, out: &mut Vec<Out>, settings: Settings) -> State<L> {
    out.extend(router.on_disconnected());
    State::Waiting {
        retry_at: Instant::now() + settings.retry,
    }
}

/// Send everything queued. False when the extension can't be written to.
fn deliver<L: EngineLink>(
    out: &mut Vec<Out>,
    state: &mut State<L>,
    router: &mut Router,
    to_extension: &mut impl Write,
    settings: Settings,
) -> bool {
    // Losing the engine below queues more for the extension.
    while !out.is_empty() {
        for msg in std::mem::take(out) {
            match msg {
                Out::Extension(json) => {
                    let Some(framed) = frame::encode(&json) else {
                        continue;
                    };
                    if to_extension
                        .write_all(&framed)
                        .and_then(|()| to_extension.flush())
                        .is_err()
                    {
                        return false;
                    }
                }
                Out::Engine(line) => {
                    let State::Connected { link } = state else {
                        continue;
                    };
                    if link.send(&line).is_err() {
                        log("writing to the engine failed");
                        *state = lost(router, out, settings);
                    }
                }
            }
        }
    }
    true
}

fn spawn_extension_reader(mut input: impl Read + Send + 'static, tx: Sender<Input>) {
    std::thread::spawn(move || {
        loop {
            let msg = match frame::read_frame(&mut input) {
                Ok(Some(Frame::Message(bytes))) => Input::Extension(bytes),
                Ok(Some(Frame::TooLarge)) => Input::ExtensionTooLarge,
                Ok(None) | Err(_) => break,
            };
            if tx.send(msg).is_err() {
                return;
            }
        }
        let _ = tx.send(Input::ExtensionClosed);
    });
}

/// stderr only (Chrome keeps it out of the message stream). Never message
/// contents: fixed text and counts.
pub fn log(what: &str) {
    let _ = writeln!(io::stderr(), "veil-browser-host: {what}");
}

#[cfg(test)]
mod tests {
    use std::io::{PipeReader, PipeWriter};
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;

    /// The connection the host opened last, and where its lines go.
    type Wire = Arc<Mutex<Option<(u64, Sender<Input>)>>>;

    /// A fake engine: records what the host sends, and the test pushes
    /// lines back through the channel the host gave it.
    #[derive(Default)]
    struct Fake {
        up: bool,
        sent: Arc<Mutex<Vec<Value>>>,
        tx: Wire,
        attempts: Arc<Mutex<u32>>,
    }

    struct FakeLink(Arc<Mutex<Vec<Value>>>);

    impl EngineLink for FakeLink {
        fn send(&mut self, line: &[u8]) -> io::Result<()> {
            self.0
                .lock()
                .unwrap()
                .push(serde_json::from_slice(line).unwrap());
            Ok(())
        }
    }

    impl Connect for Fake {
        type Link = FakeLink;
        fn connect(
            &mut self,
            generation: u64,
            tx: Sender<Input>,
        ) -> io::Result<Connected<FakeLink>> {
            *self.attempts.lock().unwrap() += 1;
            if !self.up {
                return Err(io::ErrorKind::NotFound.into());
            }
            *self.tx.lock().unwrap() = Some((generation, tx));
            Ok(Connected {
                link: FakeLink(self.sent.clone()),
                token: "fake-token-for-tests".into(),
            })
        }
    }

    fn write_frame(w: &mut PipeWriter, msg: Value) {
        let body = msg.to_string();
        w.write_all(&(body.len() as u32).to_le_bytes()).unwrap();
        w.write_all(body.as_bytes()).unwrap();
    }

    fn read_frame(r: &mut PipeReader) -> Value {
        match frame::read_frame(r).unwrap() {
            Some(Frame::Message(b)) => serde_json::from_slice(&b).unwrap(),
            other => panic!("expected a frame, got {other:?}"),
        }
    }

    fn settings() -> Settings {
        Settings {
            retry: Duration::from_millis(30),
            hello_timeout: Duration::from_millis(500),
        }
    }

    #[test]
    fn without_an_engine_it_says_inactive_once_and_keeps_trying() {
        let mut fake = Fake::default();
        let attempts = fake.attempts.clone();
        let (stdin_r, mut stdin_w) = io::pipe().unwrap();
        let (mut stdout_r, mut stdout_w) = io::pipe().unwrap();
        let host =
            std::thread::spawn(move || run(&mut fake, stdin_r, &mut stdout_w, 9, settings()));

        assert_eq!(
            read_frame(&mut stdout_r),
            json!({"event": "browserActive", "data": {"active": false}})
        );
        write_frame(
            &mut stdin_w,
            json!({"id": 1, "method": "browser.attach", "params": {}}),
        );
        assert_eq!(read_frame(&mut stdout_r)["error"]["code"], "not_ready");
        std::thread::sleep(Duration::from_millis(150));
        drop(stdin_w);
        host.join().unwrap();
        assert!(*attempts.lock().unwrap() >= 3);
    }

    #[test]
    fn hello_then_forwarding_then_exit_on_eof() {
        let mut fake = Fake {
            up: true,
            ..Default::default()
        };
        let (sent, tx) = (fake.sent.clone(), fake.tx.clone());
        let (stdin_r, mut stdin_w) = io::pipe().unwrap();
        let (mut stdout_r, mut stdout_w) = io::pipe().unwrap();
        let host =
            std::thread::spawn(move || run(&mut fake, stdin_r, &mut stdout_w, 4242, settings()));

        let engine_says = |msg: Value| {
            let guard = tx.lock().unwrap();
            let (g, tx) = guard.as_ref().unwrap();
            tx.send(Input::Engine(*g, msg.to_string().into_bytes()))
                .unwrap();
        };
        // Wait for hello, then accept it.
        let hello = loop {
            if let Some(h) = sent.lock().unwrap().first().cloned() {
                break h;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(hello["method"], "hello");
        assert_eq!(hello["id"], HELLO_ID);
        assert_eq!(hello["params"]["client"], "browser");
        assert_eq!(hello["params"]["token"], "fake-token-for-tests");
        assert_eq!(hello["params"]["protocolVersion"], PROTOCOL_VERSION);
        engine_says(json!({"id": HELLO_ID, "ok": true, "result": {}}));
        assert_eq!(
            read_frame(&mut stdout_r),
            json!({"event": "hostConnected", "data": {}})
        );

        write_frame(
            &mut stdin_w,
            json!({"id": 7, "method": "browser.attach", "params": {"browserPid": 0}}),
        );
        write_frame(
            &mut stdin_w,
            json!({"id": 8, "method": "status.get", "params": {}}),
        );
        let attach = loop {
            if let Some(a) = sent.lock().unwrap().get(1).cloned() {
                break a;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(attach["params"]["browserPid"], 4242);
        engine_says(json!({"event": "status", "data": {}}));
        engine_says(json!({"id": attach["id"], "ok": true, "result": {"active": true}}));
        assert_eq!(
            read_frame(&mut stdout_r),
            json!({"id": 7, "ok": true, "result": {"active": true}})
        );

        drop(stdin_w);
        let counts = host.join().unwrap();
        assert_eq!(
            sent.lock().unwrap().len(),
            2,
            "status.get never reached the engine"
        );
        assert_eq!(counts.forwarded, 1);
    }

    #[test]
    fn a_refused_hello_counts_as_no_engine() {
        assert_eq!(
            hello_reply(br#"{"id":1,"ok":true,"result":{}}"#),
            Some(true)
        );
        assert_eq!(
            hello_reply(br#"{"id":1,"ok":false,"error":{"code":"unauthorized","message":""}}"#),
            Some(false)
        );
        assert_eq!(hello_reply(br#"{"event":"status","data":{}}"#), None);
        assert_eq!(hello_reply(b"junk"), None);
    }
}
