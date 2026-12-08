//! End to end: the real named-pipe server (security descriptor, overlapped
//! I/O, framing, auth) on a random test pipe, driven by real pipe clients.
//! The engine underneath runs on fakes in a temp folder.

use std::time::Duration;

use serde_json::{Value, json};

use super::pipe::{PipeClient, PipeServer};
use super::random_pipe_name;
use crate::testutil::{Harness, TOKEN};

const WAIT: Duration = Duration::from_secs(5);

fn hello(id: u64, token: &str, client: &str) -> String {
    json!({"id": id, "method": "hello", "params": {
        "token": token, "client": client, "clientVersion": "0.0.0-test", "protocolVersion": 1
    }})
    .to_string()
}

fn req(id: u64, method: &str, params: Value) -> String {
    json!({"id": id, "method": method, "params": params}).to_string()
}

/// Next response with `id`, skipping events.
fn response(c: &PipeClient, id: u64) -> Value {
    loop {
        let line = c.recv_line(WAIT).expect("response timed out");
        let v: Value = serde_json::from_str(&line).expect("valid JSON");
        if v.get("id").and_then(Value::as_u64) == Some(id) {
            return v;
        }
        assert!(v.get("event").is_some(), "unexpected line: {v}");
    }
}

/// Next event named `name`, skipping others.
fn event(c: &PipeClient, name: &str) -> Value {
    loop {
        let line = c.recv_line(WAIT).expect("event timed out");
        let v: Value = serde_json::from_str(&line).unwrap();
        if v["event"] == name {
            return v["data"].clone();
        }
    }
}

fn connect(name: &str, client: &str) -> PipeClient {
    let c = PipeClient::connect(name).expect("connect");
    c.send_line(&hello(1, TOKEN, client)).unwrap();
    let r = response(&c, 1);
    assert_eq!(r["ok"], true, "{r}");
    c
}

#[test]
fn end_to_end_over_a_named_pipe() {
    let h = Harness::new();
    let name = random_pipe_name();
    let server = PipeServer::start(&name, h.engine.clone()).expect("server");

    // Wrong token: an unauthorized error, then the pipe is closed.
    let bad = PipeClient::connect(&name).unwrap();
    bad.send_line(&hello(1, "not-the-token", "test")).unwrap();
    if let Some(line) = bad.recv_line(WAIT) {
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["error"]["code"], "unauthorized");
    }
    assert!(bad.closed(WAIT), "server must close after a bad hello");

    // Anything other than hello first: closed.
    let early = PipeClient::connect(&name).unwrap();
    early.send_line(&req(1, "status.get", json!({}))).unwrap();
    let _ = early.recv_line(WAIT);
    assert!(early.closed(WAIT));

    // Two authenticated clients at once.
    let a = connect(&name, "discord_mod");
    let b = connect(&name, "app");

    a.send_line(&req(2, "status.get", json!({}))).unwrap();
    let r = response(&a, 2);
    assert_eq!(r["result"]["state"], "idle");

    // A notification gets no reply; the next request's reply comes first.
    a.send_line(&json!({"method": "control.panic", "params": {}}).to_string())
        .unwrap();
    a.send_line(&req(3, "no.such.method", json!({}))).unwrap();
    let r = response(&a, 3);
    assert_eq!(r["error"]["code"], "unknown_method");

    // b changes the config: a sees the config event.
    let mut cfg: Value = {
        b.send_line(&req(2, "config.get", json!({}))).unwrap();
        response(&b, 2)["result"].clone()
    };
    cfg["strictness"] = json!("paranoid");
    b.send_line(&req(3, "config.set", json!({ "config": cfg })))
        .unwrap();
    assert_eq!(response(&b, 3)["result"]["strictness"], "paranoid");
    assert_eq!(event(&a, "config")["strictness"], "paranoid");

    // b starts a standalone session: a sees it go live.
    b.send_line(&req(
        4,
        "session.start",
        json!({
            "realSourceId": "screen:0:0",
            "context": {"kind": "standalone"}
        }),
    ))
    .unwrap();
    let r = response(&b, 4);
    assert_eq!(r["ok"], true, "{r}");
    assert!(
        r["result"]["outputSourceId"]
            .as_str()
            .unwrap()
            .starts_with("window:")
    );
    loop {
        let s = event(&a, "status");
        if s["state"] == "live" {
            assert_eq!(s["sessionKind"], "standalone");
            break;
        }
    }
    b.send_line(&req(5, "session.stop", json!({}))).unwrap();
    assert_eq!(response(&b, 5)["ok"], true);

    // A line over 1 MiB closes that connection only.
    let big = connect(&name, "test");
    let _ = big.send_raw(&vec![b'x'; super::MAX_LINE + 16]);
    assert!(big.closed(WAIT), "oversized message must close the pipe");
    a.send_line(&req(6, "status.get", json!({}))).unwrap();
    assert_eq!(response(&a, 6)["result"]["state"], "idle");

    // Stopping the server closes every connection.
    server.stop();
    assert!(a.closed(WAIT));
    assert!(b.closed(WAIT));
    // Only the harness's own in-process subscriber is left.
    assert_eq!(h.engine.hub().len(), 1);
}

#[test]
fn discord_gate_and_hide_again_over_a_named_pipe() {
    let h = Harness::new();
    let name = random_pipe_name();
    let server = PipeServer::start(&name, h.engine.clone()).expect("server");
    let m = connect(&name, "discord_mod");
    let app = connect(&name, "app");

    m.send_line(&req(
        2,
        "discord.attach",
        json!({
            "hwnd": crate::testutil::DISCORD_HWND.to_string(), "pid": 4321,
            "discordVersion": "1.0.9999", "channel": "canary", "modVersion": "0.0.0-test",
            "coexistingMods": [], "selfTest": {"checks": []}
        }),
    ))
    .unwrap();
    assert_eq!(response(&m, 2)["ok"], true);
    app.send_line(&req(2, "practice.set", json!({"enabled": true})))
        .unwrap();
    assert_eq!(response(&app, 2)["ok"], true);

    // The mod shows a group DM (kinds only cross the pipe).
    m.send_line(
        &json!({"method": "discord.regions", "params": {
            "seq": 1, "dpr": 1.0, "regions": [],
            "gate": {"kind": "group_dm", "shown": true}
        }})
        .to_string(),
    )
    .unwrap();
    // A request on the same pipe: the notification before it was handled.
    m.send_line(&req(3, "status.get", json!({}))).unwrap();
    assert_eq!(response(&m, 3)["result"]["discordShown"], "group_dm");

    // The app hides it again: the mod hears it, the status says so.
    app.send_line(&req(3, "discord.hideShown", json!({})))
        .unwrap();
    assert_eq!(response(&app, 3)["ok"], true);
    assert_eq!(event(&m, "discordHideShown"), json!({}));
    app.send_line(&req(4, "status.get", json!({}))).unwrap();
    assert!(response(&app, 4)["result"]["discordShown"].is_null());

    server.stop();
}
