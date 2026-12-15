//! Smoke test of the real binary, sandboxed with VEIL_HOME in a temp folder
//! and started with --background (idle: no sensing, no hotkeys, and with no
//! install.json in the sandbox, no Discord watcher).

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use veil_engine::ipc::pipe::PipeClient;
use veil_engine::paths::EnginePaths;
use veil_engine::winutil::Event;
use veil_protocol::EngineInfo;

const EXE: &str = env!("CARGO_BIN_EXE_veil-engine");

/// Kills the engine if the test fails half-way.
struct Guard(Child);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn spawn(home: &Path, args: &[&str]) -> Child {
    Command::new(EXE)
        .args(args)
        .env("VEIL_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn veil-engine")
}

fn wait_exit(child: &mut Child, timeout: Duration) -> Option<std::process::ExitStatus> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Ok(Some(s)) = child.try_wait() {
            return Some(s);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

fn read_info(path: &Path, timeout: Duration) -> Option<EngineInfo> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Some(info) = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<EngineInfo>(&b).ok())
        {
            return Some(info);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

fn response(c: &PipeClient, id: u64) -> Value {
    loop {
        let line = c.recv_line(Duration::from_secs(10)).expect("response");
        let v: Value = serde_json::from_str(&line).unwrap();
        if v["id"] == id {
            return v;
        }
    }
}

#[test]
fn version_flag_prints_and_exits() {
    let out = Command::new(EXE).arg("--version").output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn background_engine_serves_is_single_instance_and_shuts_down_cleanly() {
    let dir = Dir(std::env::temp_dir()
        .join("veil-engine-tests")
        .join(format!("bin-{}", veil_engine::random_hex(6))));
    std::fs::create_dir_all(&dir.0).unwrap();
    let paths = EnginePaths::under(&dir.0);

    let mut engine = Guard(spawn(&dir.0, &["--background"]));
    let info = read_info(&paths.engine_info, Duration::from_secs(20)).expect("engine.json");
    assert_eq!(info.pid, engine.0.id());
    assert!(info.pipe.starts_with(r"\\.\pipe\veil-engine-"));
    assert_eq!(info.token.len(), 64);

    // It speaks the protocol.
    let c = PipeClient::connect(&info.pipe).expect("connect");
    c.send_line(
        &json!({"id": 1, "method": "hello", "params": {
            "token": info.token, "client": "test", "clientVersion": "0", "protocolVersion": 1
        }})
        .to_string(),
    )
    .unwrap();
    assert_eq!(response(&c, 1)["ok"], true);
    c.send_line(&json!({"id": 2, "method": "status.get", "params": {}}).to_string())
        .unwrap();
    assert_eq!(response(&c, 2)["result"]["state"], "idle");
    c.send_line(&json!({"id": 3, "method": "health.check", "params": {}}).to_string())
        .unwrap();
    let health = response(&c, 3);
    assert!(health["result"]["checks"].as_array().is_some());

    // A second engine in the same session exits cleanly at once.
    let mut second = spawn(&dir.0, &[]);
    let status = wait_exit(&mut second, Duration::from_secs(20)).expect("second instance exited");
    assert!(status.success());
    assert!(
        engine.0.try_wait().unwrap().is_none(),
        "first engine still running"
    );

    // Clean shutdown on request: exits 0 and removes engine.json.
    Event::signal_named(&paths.shutdown_event_name()).expect("signal shutdown");
    let status = wait_exit(&mut engine.0, Duration::from_secs(20)).expect("engine exited");
    assert!(status.success());
    assert!(!paths.engine_info.exists(), "engine.json removed");
    assert!(c.closed(Duration::from_secs(5)));
    assert!(paths.logs.is_dir(), "logs written in the sandbox");
}

#[test]
fn turn_veil_off_exits_and_later_starts_exit_at_once() {
    let dir = Dir(std::env::temp_dir()
        .join("veil-engine-tests")
        .join(format!("bin-{}", veil_engine::random_hex(6))));
    std::fs::create_dir_all(&dir.0).unwrap();
    let paths = EnginePaths::under(&dir.0);

    let mut engine = Guard(spawn(&dir.0, &["--background"]));
    let info = read_info(&paths.engine_info, Duration::from_secs(20)).expect("engine.json");
    let c = PipeClient::connect(&info.pipe).expect("connect");
    c.send_line(
        &json!({"id": 1, "method": "hello", "params": {
            "token": info.token, "client": "test", "clientVersion": "0", "protocolVersion": 1
        }})
        .to_string(),
    )
    .unwrap();
    assert_eq!(response(&c, 1)["ok"], true);

    // Turn Veil off: it answers, writes off.json and exits 0.
    c.send_line(&json!({"id": 2, "method": "engine.shutdown", "params": {}}).to_string())
        .unwrap();
    assert_eq!(response(&c, 2)["ok"], true);
    let status = wait_exit(&mut engine.0, Duration::from_secs(20)).expect("engine exited");
    assert!(status.success());
    assert!(paths.off_marker.exists(), "off.json written");
    assert!(!paths.engine_info.exists(), "engine.json removed");

    // While off, a start (normal or at login) exits at once without serving.
    for args in [&[][..], &["--background"][..]] {
        let mut again = spawn(&dir.0, args);
        let status = wait_exit(&mut again, Duration::from_secs(20)).expect("exited at once");
        assert!(status.success());
        assert!(!paths.engine_info.exists(), "no engine.json while off");
    }

    // Turned back on (the app removes off.json): it starts again.
    std::fs::remove_file(&paths.off_marker).unwrap();
    let mut back = Guard(spawn(&dir.0, &["--background"]));
    read_info(&paths.engine_info, Duration::from_secs(20)).expect("engine.json again");
    Event::signal_named(&paths.shutdown_event_name()).expect("signal shutdown");
    assert!(wait_exit(&mut back.0, Duration::from_secs(20)).is_some());
}
