//! A tiny engine pipe client for `doctor` and `status`: read engine.json,
//! connect, `hello`, `health.check`. Never fails hard: an engine that isn't
//! running is a normal state.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::Serialize;
use veil_protocol::{
    Call, ClientKind, Empty, EngineInfo, HealthReport, Hello, HelloResult, PROTOCOL_VERSION,
    Request, Response,
};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EngineProbe {
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health: Option<HealthReport>,
    /// Why the engine couldn't be reached or answered badly.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl EngineProbe {
    fn down(problem: impl Into<String>) -> Self {
        Self {
            running: false,
            version: None,
            health: None,
            problem: Some(problem.into()),
        }
    }
}

pub fn probe(engine_json: &Path, timeout: Duration) -> EngineProbe {
    let info: EngineInfo = match std::fs::read(engine_json) {
        Ok(raw) => match serde_json::from_slice(&raw) {
            Ok(i) => i,
            Err(_) => return EngineProbe::down("engine.json is unreadable"),
        },
        Err(_) => return EngineProbe::down("engine not running"),
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(talk(&info, timeout));
    });
    match rx.recv_timeout(timeout + Duration::from_millis(500)) {
        Ok(Ok(p)) => p,
        Ok(Err(problem)) => EngineProbe::down(problem),
        Err(_) => EngineProbe::down("engine did not answer in time"),
    }
}

fn open_pipe(pipe: &str, timeout: Duration) -> Result<std::fs::File, String> {
    let deadline = Instant::now() + timeout;
    loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(pipe)
        {
            Ok(f) => return Ok(f),
            // ERROR_PIPE_BUSY: every instance is in use; try again shortly.
            Err(e) if e.raw_os_error() == Some(231) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return Err("engine not running".into()),
        }
    }
}

fn call(
    w: &mut std::fs::File,
    r: &mut BufReader<std::fs::File>,
    id: u64,
    call: Call,
) -> Result<serde_json::Value, String> {
    let mut line = serde_json::to_string(&Request { id: Some(id), call })
        .map_err(|_| "could not encode request".to_string())?;
    line.push('\n');
    w.write_all(line.as_bytes())
        .map_err(|_| "engine closed the connection".to_string())?;
    loop {
        let mut buf = String::new();
        let n = r
            .read_line(&mut buf)
            .map_err(|_| "engine closed the connection".to_string())?;
        if n == 0 {
            return Err("engine closed the connection".into());
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&buf) else {
            continue;
        };
        if v.get("id").and_then(serde_json::Value::as_u64) != Some(id) {
            continue; // an event, or someone else's reply
        }
        let resp: Response =
            serde_json::from_value(v).map_err(|_| "engine sent a malformed reply".to_string())?;
        if resp.ok {
            return Ok(resp.result.unwrap_or(serde_json::Value::Null));
        }
        let code = resp
            .error
            .map(|e| format!("{:?}", e.code).to_lowercase())
            .unwrap_or_default();
        return Err(format!("engine refused the request ({code})"));
    }
}

fn talk(info: &EngineInfo, timeout: Duration) -> Result<EngineProbe, String> {
    let mut w = open_pipe(&info.pipe, timeout)?;
    let mut r = BufReader::new(
        w.try_clone()
            .map_err(|_| "could not use the engine pipe".to_string())?,
    );
    let hello = call(
        &mut w,
        &mut r,
        1,
        Call::Hello(Hello {
            token: info.token.clone(),
            client: ClientKind::Cli,
            client_version: env!("CARGO_PKG_VERSION").to_string(),
            protocol_version: PROTOCOL_VERSION,
        }),
    )?;
    let hello: HelloResult = serde_json::from_value(hello)
        .map_err(|_| "engine sent a malformed hello reply".to_string())?;
    let health = call(&mut w, &mut r, 2, Call::HealthCheck(Empty {}))
        .ok()
        .and_then(|v| serde_json::from_value::<HealthReport>(v).ok());
    Ok(EngineProbe {
        running: true,
        version: Some(hello.engine_version),
        health,
        problem: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_bad_engine_json_is_not_running() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("engine.json");
        let r = probe(&p, Duration::from_millis(200));
        assert!(!r.running);
        assert_eq!(r.problem.as_deref(), Some("engine not running"));

        std::fs::write(&p, b"nope").unwrap();
        assert!(!probe(&p, Duration::from_millis(200)).running);

        // A pipe that doesn't exist.
        let info = EngineInfo {
            pipe: r"\\.\pipe\veil-engine-test-does-not-exist-7f3a".into(),
            token: "fake-token-for-tests".into(),
            pid: 1,
            engine_version: "0.0.0".into(),
            protocol_version: PROTOCOL_VERSION,
        };
        std::fs::write(&p, serde_json::to_vec(&info).unwrap()).unwrap();
        let r = probe(&p, Duration::from_millis(200));
        assert!(!r.running);
    }
}
