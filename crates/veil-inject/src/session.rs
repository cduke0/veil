//! Is the engine in the middle of a stream? Asked before an update stops it:
//! by the app before it runs a downloaded installer, and by the installer's
//! update mode before it closes Veil. A session (practice or protecting)
//! means "not now". Anything that can't be read for sure counts as busy too,
//! so an update never cuts a stream off.
//!
//! A tiny blocking pipe client: read engine.json, connect, `hello` as
//! `setup` (no side effects in the engine), `status.get`, read `state`.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::Serialize;
use veil_protocol::{Call, ClientKind, Empty, EngineInfo, Hello, PROTOCOL_VERSION, Request};

use crate::fsx;

/// How long the update path waits for the engine to answer.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineActivity {
    /// No engine.json, or no engine behind its pipe.
    NotRunning,
    /// Running with no session open.
    Idle,
    /// Practising, starting, protecting a stream or stopping one.
    Busy,
    /// Couldn't tell: an unreadable engine.json, no answer in time, a
    /// refused request, or a state this build doesn't know.
    Unknown,
}

impl EngineActivity {
    /// Closing the engine now can't interrupt a stream.
    pub fn may_stop(self) -> bool {
        matches!(self, Self::NotRunning | Self::Idle)
    }
}

/// `Status.state` as the engine sends it. Unknown values are `Unknown`, so a
/// newer engine's new state never reads as idle.
pub fn activity_from_state(state: &str) -> EngineActivity {
    match state {
        "idle" => EngineActivity::Idle,
        "practice" | "starting" | "live" | "stopping" => EngineActivity::Busy,
        _ => EngineActivity::Unknown,
    }
}

/// Asks the engine named by `engine_json` whether a session is open.
pub fn engine_activity(engine_json: &Path, timeout: Duration) -> EngineActivity {
    let raw = match fsx::read_limited(engine_json, 64 * 1024) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return EngineActivity::NotRunning,
        Err(_) => return EngineActivity::Unknown,
    };
    let Ok(info) = serde_json::from_slice::<EngineInfo>(&raw) else {
        return EngineActivity::Unknown;
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(connect_and_ask(&info, timeout));
    });
    rx.recv_timeout(timeout + Duration::from_millis(500))
        .unwrap_or(EngineActivity::Unknown)
}

fn connect_and_ask(info: &EngineInfo, timeout: Duration) -> EngineActivity {
    let deadline = Instant::now() + timeout;
    let pipe = loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&info.pipe)
        {
            Ok(f) => break f,
            // No such pipe: engine.json is left over from an engine that's gone.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return EngineActivity::NotRunning;
            }
            // ERROR_PIPE_BUSY: every instance is in use; try again shortly.
            Err(e) if e.raw_os_error() == Some(231) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return EngineActivity::Unknown,
        }
    };
    let Ok(reader) = pipe.try_clone() else {
        return EngineActivity::Unknown;
    };
    ask(&mut BufReader::new(reader), &mut &pipe, info)
}

/// `hello`, then `status.get`, on an open connection.
pub(crate) fn ask(r: &mut impl BufRead, w: &mut impl Write, info: &EngineInfo) -> EngineActivity {
    // The engine only accepts its own protocol version, and an update is
    // exactly when ours may differ. `hello` and `status.get`'s `state` are the
    // parts every version shares, so speak the version engine.json names.
    let protocol_version = if info.protocol_version == 0 {
        PROTOCOL_VERSION
    } else {
        info.protocol_version
    };
    let hello = Call::Hello(Hello {
        token: info.token.clone(),
        client: ClientKind::Setup,
        client_version: env!("CARGO_PKG_VERSION").to_string(),
        protocol_version,
    });
    if call(r, w, 1, hello).is_none() {
        return EngineActivity::Unknown;
    }
    match call(r, w, 2, Call::StatusGet(Empty {})) {
        Some(status) => status
            .get("state")
            .and_then(serde_json::Value::as_str)
            .map_or(EngineActivity::Unknown, activity_from_state),
        None => EngineActivity::Unknown,
    }
}

/// One request; its result, or `None` for an error or a closed pipe.
fn call(
    r: &mut impl BufRead,
    w: &mut impl Write,
    id: u64,
    call: Call,
) -> Option<serde_json::Value> {
    let mut line = serde_json::to_string(&Request { id: Some(id), call }).ok()?;
    line.push('\n');
    w.write_all(line.as_bytes()).ok()?;
    w.flush().ok()?;
    // Events and other lines may come first; a few hundred is plenty.
    for _ in 0..512 {
        let mut buf = String::new();
        if r.read_line(&mut buf).ok()? == 0 {
            return None;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&buf) else {
            continue;
        };
        if v.get("id").and_then(serde_json::Value::as_u64) != Some(id) {
            continue;
        }
        return match v.get("ok").and_then(serde_json::Value::as_bool) {
            Some(true) => Some(v.get("result").cloned().unwrap_or(serde_json::Value::Null)),
            _ => None,
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> EngineInfo {
        EngineInfo {
            pipe: r"\\.\pipe\veil-inject-test-no-such-pipe".into(),
            token: "fake-token-for-tests".into(),
            pid: 1,
            engine_version: "0.0.0".into(),
            protocol_version: PROTOCOL_VERSION,
        }
    }

    /// Replays `replies` (one JSON line each) and records what was sent.
    fn scripted(replies: &[&str], info: &EngineInfo) -> (EngineActivity, String) {
        let input = replies.iter().map(|l| format!("{l}\n")).collect::<String>();
        let mut r = std::io::Cursor::new(input.into_bytes());
        let mut sent = Vec::new();
        let a = ask(&mut r, &mut sent, info);
        (a, String::from_utf8(sent).unwrap())
    }

    const HELLO_OK: &str = r#"{"id":1,"ok":true,"result":{"engineVersion":"0.0.0","protocolVersion":1,"capabilities":[]}}"#;

    #[test]
    fn states_map_to_activity_and_unknown_states_are_unknown() {
        assert_eq!(activity_from_state("idle"), EngineActivity::Idle);
        for s in ["practice", "starting", "live", "stopping"] {
            assert_eq!(activity_from_state(s), EngineActivity::Busy, "{s}");
        }
        for s in ["", "Idle", "recording", "paused"] {
            assert_eq!(activity_from_state(s), EngineActivity::Unknown, "{s}");
        }
        assert!(EngineActivity::NotRunning.may_stop());
        assert!(EngineActivity::Idle.may_stop());
        assert!(!EngineActivity::Busy.may_stop());
        assert!(!EngineActivity::Unknown.may_stop());
    }

    #[test]
    fn reads_the_state_skipping_events() {
        for (state, want) in [
            ("idle", EngineActivity::Idle),
            ("live", EngineActivity::Busy),
            ("practice", EngineActivity::Busy),
        ] {
            let status =
                format!(r#"{{"id":2,"ok":true,"result":{{"state":"{state}","panic":false}}}}"#);
            let (a, sent) = scripted(
                &[
                    r#"{"event":"notice","data":{"level":"info","code":"x","message":"m"}}"#,
                    HELLO_OK,
                    "not json",
                    &status,
                ],
                &info(),
            );
            assert_eq!(a, want, "{state}");
            let lines: Vec<&str> = sent.lines().collect();
            assert_eq!(lines.len(), 2);
            assert!(lines[0].contains(r#""method":"hello""#), "{sent}");
            assert!(lines[0].contains(r#""client":"setup""#), "{sent}");
            assert!(lines[0].contains("fake-token-for-tests"));
            assert!(lines[1].contains(r#""method":"status.get""#), "{sent}");
        }
    }

    #[test]
    fn refusals_and_odd_answers_are_unknown() {
        let refused = r#"{"id":1,"ok":false,"error":{"code":"unauthorized","message":"no"}}"#;
        assert_eq!(scripted(&[refused], &info()).0, EngineActivity::Unknown);
        // Closed before the status answer.
        assert_eq!(scripted(&[HELLO_OK], &info()).0, EngineActivity::Unknown);
        // No state, or not a string.
        for status in [
            r#"{"id":2,"ok":true,"result":{}}"#,
            r#"{"id":2,"ok":true,"result":{"state":1}}"#,
            r#"{"id":2,"ok":true}"#,
            r#"{"id":2,"ok":false,"error":{"code":"internal","message":"x"}}"#,
        ] {
            assert_eq!(
                scripted(&[HELLO_OK, status], &info()).0,
                EngineActivity::Unknown,
                "{status}"
            );
        }
    }

    #[test]
    fn speaks_the_engines_protocol_version() {
        let mut other = info();
        other.protocol_version = PROTOCOL_VERSION + 7;
        let (_, sent) = scripted(&[HELLO_OK], &other);
        assert!(
            sent.contains(&format!(r#""protocolVersion":{}"#, PROTOCOL_VERSION + 7)),
            "{sent}"
        );
    }

    #[test]
    fn missing_bad_or_stale_engine_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.json");
        assert_eq!(
            engine_activity(&path, Duration::from_millis(200)),
            EngineActivity::NotRunning
        );
        std::fs::write(&path, b"{ not json").unwrap();
        assert_eq!(
            engine_activity(&path, Duration::from_millis(200)),
            EngineActivity::Unknown
        );
        // Left over from an engine that has exited: its pipe is gone.
        std::fs::write(&path, serde_json::to_vec(&info()).unwrap()).unwrap();
        assert_eq!(
            engine_activity(&path, Duration::from_millis(500)),
            EngineActivity::NotRunning
        );
    }
}
