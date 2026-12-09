//! The whole host against a fake engine on a real named pipe, with the
//! extension's side played over anonymous pipes standing in for stdio.

use std::fs::File;
use std::io::{self, BufRead, BufReader, PipeReader, PipeWriter, Write};
use std::os::windows::io::FromRawHandle;
use std::time::Duration;

use serde_json::{Value, json};
use veil_protocol::{EngineInfo, PROTOCOL_VERSION};
use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::core::HSTRING;

use crate::frame::{self, Frame};
use crate::host::{self, Settings};
use crate::win::PipeConnector;

const TOKEN: &str = "fake-token-for-tests";

/// One server instance of the pipe, created now so a client can find it.
fn listen(name: &str) -> isize {
    // SAFETY: valid name; the handle becomes a `File` in `accept`.
    let h = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(name),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            4,
            64 * 1024,
            64 * 1024,
            0,
            None,
        )
    };
    assert!(!h.is_invalid());
    h.0 as isize
}

fn accept(raw: isize) -> (BufReader<File>, File) {
    let h = windows::Win32::Foundation::HANDLE(raw as *mut core::ffi::c_void);
    // SAFETY: a pipe instance from `listen`; blocks until the client connects.
    let _ = unsafe { ConnectNamedPipe(h, None) };
    // SAFETY: we own the handle from here on.
    let file = unsafe { File::from_raw_handle(h.0) };
    let w = file.try_clone().unwrap();
    (BufReader::new(file), w)
}

fn recv(r: &mut BufReader<File>) -> Option<Value> {
    let mut line = String::new();
    match r.read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(serde_json::from_str(&line).unwrap()),
    }
}

fn send(w: &mut File, msg: Value) {
    writeln!(w, "{msg}").unwrap();
}

fn to_host(w: &mut PipeWriter, msg: Value) {
    let body = msg.to_string();
    w.write_all(&(body.len() as u32).to_le_bytes()).unwrap();
    w.write_all(body.as_bytes()).unwrap();
}

fn from_host(r: &mut PipeReader) -> Value {
    match frame::read_frame(r).unwrap() {
        Some(Frame::Message(b)) => serde_json::from_slice(&b).unwrap(),
        other => panic!("expected a message, got {other:?}"),
    }
}

/// Accept `hello` from the host and say yes.
fn greet(r: &mut BufReader<File>, w: &mut File) {
    let hello = recv(r).unwrap();
    assert_eq!(hello["id"], 1);
    assert_eq!(hello["method"], "hello");
    assert_eq!(hello["params"]["token"], TOKEN);
    assert_eq!(hello["params"]["client"], "browser");
    assert_eq!(hello["params"]["protocolVersion"], PROTOCOL_VERSION);
    send(
        w,
        json!({"id": 1, "ok": true, "result": {"engineVersion": "0.0.0", "protocolVersion": 1, "capabilities": []}}),
    );
}

#[test]
fn relays_between_the_extension_and_a_fake_engine() {
    let name = format!(r"\\.\pipe\veil-browser-host-test-{}", std::process::id());
    let dir = tempfile::tempdir().unwrap();
    let info = EngineInfo {
        pipe: name.clone(),
        token: TOKEN.into(),
        pid: std::process::id(),
        engine_version: "0.0.0".into(),
        protocol_version: PROTOCOL_VERSION,
    };
    std::fs::write(
        dir.path().join("engine.json"),
        serde_json::to_vec(&info).unwrap(),
    )
    .unwrap();

    let first = listen(&name);
    let engine = std::thread::spawn(move || {
        let (mut r, mut w) = accept(first);
        greet(&mut r, &mut w);

        let attach = recv(&mut r).unwrap();
        assert_eq!(attach["method"], "browser.attach");
        assert_eq!(attach["params"]["browserPid"], 77);
        send(
            &mut w,
            json!({"id": attach["id"], "ok": true, "result": {"active": false}}),
        );

        let scan = recv(&mut r).unwrap();
        assert_eq!(scan["method"], "browser.scan");
        assert_eq!(scan["params"]["blocks"][0]["text"], "a@b.example");
        send(&mut w, json!({"event": "status", "data": {"live": true}}));
        send(
            &mut w,
            json!({"id": scan["id"], "ok": true, "result": {"hits": [
                {"block": 0, "start": 0, "end": 11, "category": "email", "confidence": 0.9}
            ]}}),
        );
        send(
            &mut w,
            json!({"event": "browserActive", "data": {"active": true}}),
        );

        // Hang up, then take the reconnect on a fresh instance.
        let second = listen(&name);
        drop((r, w));
        let (mut r, mut w) = accept(second);
        greet(&mut r, &mut w);
        // Runs until the host exits and closes its end.
        while recv(&mut r).is_some() {}
    });

    let (stdin_r, mut stdin_w) = io::pipe().unwrap();
    let (mut stdout_r, mut stdout_w) = io::pipe().unwrap();
    let engine_json = dir.path().join("engine.json");
    let host = std::thread::spawn(move || {
        let mut connector = PipeConnector { engine_json };
        let settings = Settings {
            retry: Duration::from_millis(50),
            hello_timeout: Duration::from_secs(5),
        };
        host::run(&mut connector, stdin_r, &mut stdout_w, 77, settings)
    });

    assert_eq!(
        from_host(&mut stdout_r),
        json!({"event": "hostConnected", "data": {}})
    );
    to_host(
        &mut stdin_w,
        json!({"id": 1, "method": "browser.attach", "params": {"browser": "chrome", "browserPid": 0, "extensionVersion": "0.1.0"}}),
    );
    assert_eq!(
        from_host(&mut stdout_r),
        json!({"id": 1, "ok": true, "result": {"active": false}})
    );
    to_host(
        &mut stdin_w,
        json!({"id": 2, "method": "config.get", "params": {}}),
    );
    to_host(
        &mut stdin_w,
        json!({"id": 3, "method": "browser.scan", "params": {"blocks": [
            {"id": 0, "text": "a@b.example", "before": "", "after": "", "field": false}
        ]}}),
    );
    let hits = from_host(&mut stdout_r);
    assert_eq!(hits["id"], 3);
    assert_eq!(hits["result"]["hits"][0]["category"], "email");
    assert_eq!(
        from_host(&mut stdout_r),
        json!({"event": "browserActive", "data": {"active": true}})
    );
    // The engine went away and came back.
    assert_eq!(
        from_host(&mut stdout_r),
        json!({"event": "browserActive", "data": {"active": false}})
    );
    assert_eq!(
        from_host(&mut stdout_r),
        json!({"event": "hostConnected", "data": {}})
    );

    drop(stdin_w);
    let counts = host.join().unwrap();
    engine.join().unwrap();
    assert_eq!(counts.forwarded, 2);
    assert!(counts.dropped >= 1);
}
