//! What may cross between the extension and the engine, and how replies find
//! their way back. Pure: parsed messages in, bytes out.
//!
//! - Extension → engine: only `browser.*` methods; everything else is
//!   dropped. Request ids are replaced with our own and mapped back on reply.
//! - Engine → extension: replies to those requests and `browserActive`.
//! - One `browser.attach` per engine connection, and nothing else before it:
//!   the extension attaches when it connects and again on `hostConnected`,
//!   and those two can race. A second attach is answered here.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::frame::MAX_TO_EXTENSION;
use crate::lines::MAX_LINE;

/// Methods the extension may call.
pub const METHODS: [&str; 4] = [
    "browser.attach",
    "browser.scan",
    "browser.page",
    "browser.gone",
];

/// The `hello` request's id; forwarded requests count from the next one.
pub const HELLO_ID: u64 = 1;

/// Requests waiting for the engine. The extension waits for its own replies,
/// so this is only reached if the engine stops answering.
const MAX_WAITING: usize = 512;

#[derive(Debug, PartialEq, Eq)]
pub enum Out {
    /// A message for the extension (JSON, not yet framed).
    Extension(Vec<u8>),
    /// A line for the engine, newline included.
    Engine(Vec<u8>),
}

/// The extension's id for a request in flight.
enum Waiting {
    Reply(Value),
    /// `browser.attach`; `None` when the extension sent it as a notification.
    Attach(Option<Value>),
}

impl Waiting {
    fn ext_id(&self) -> Option<&Value> {
        match self {
            Waiting::Reply(id) => Some(id),
            Waiting::Attach(id) => id.as_ref(),
        }
    }
}

#[derive(Default)]
enum Attach {
    #[default]
    None,
    /// Sent; later attaches wait for its reply.
    InFlight(Vec<Value>),
    Done,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub forwarded: u64,
    pub dropped: u64,
}

pub struct Router {
    browser_pid: u32,
    connected: bool,
    next_id: u64,
    waiting: HashMap<u64, Waiting>,
    attach: Attach,
    active: bool,
    /// `browserActive {active: false}` went out since the last connection.
    told_inactive: bool,
    counts: Counts,
}

impl Router {
    pub fn new(browser_pid: u32) -> Self {
        Self {
            browser_pid,
            connected: false,
            next_id: HELLO_ID + 1,
            waiting: HashMap::new(),
            attach: Attach::None,
            active: false,
            told_inactive: false,
            counts: Counts::default(),
        }
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// The engine accepted our `hello`: the extension must attach again.
    pub fn on_connected(&mut self) -> Vec<Out> {
        self.connected = true;
        self.next_id = HELLO_ID + 1;
        self.attach = Attach::None;
        self.active = false;
        self.told_inactive = false;
        vec![event("hostConnected", json!({}))]
    }

    /// No engine (yet, or any more). Requests in flight fail, and the
    /// extension hears it is inactive, once until the next connection.
    pub fn on_disconnected(&mut self) -> Vec<Out> {
        self.connected = false;
        let mut ids: Vec<Value> = self
            .waiting
            .drain()
            .filter_map(|(_, w)| w.ext_id().cloned())
            .collect();
        if let Attach::InFlight(waiters) = std::mem::take(&mut self.attach) {
            ids.extend(waiters);
        }
        let mut out: Vec<Out> = ids
            .into_iter()
            .map(|id| failure(id, "not_ready", "Veil isn't running"))
            .collect();
        self.active = false;
        if !self.told_inactive {
            self.told_inactive = true;
            out.push(event("browserActive", json!({ "active": false })));
        }
        out
    }

    pub fn on_extension(&mut self, raw: &[u8]) -> Vec<Out> {
        let Ok(Value::Object(mut msg)) = serde_json::from_slice::<Value>(raw) else {
            return self.dropped();
        };
        let Some(method) = msg
            .get("method")
            .and_then(Value::as_str)
            .filter(|m| METHODS.contains(m))
            .map(str::to_owned)
        else {
            return self.dropped();
        };
        let id = match msg.remove("id") {
            None | Some(Value::Null) => None,
            Some(id @ (Value::Number(_) | Value::String(_))) => Some(id),
            Some(_) => return self.dropped(),
        };
        let params = match msg.remove("params") {
            None | Some(Value::Null) => Value::Object(Map::new()),
            Some(p @ Value::Object(_)) => p,
            Some(_) => return self.refuse(id, "bad_request", "params must be an object"),
        };
        if !self.connected {
            return self.refuse(id, "not_ready", "Veil isn't running");
        }
        if method == "browser.attach" {
            return self.attach(id, params);
        }
        if matches!(self.attach, Attach::None) {
            return self.refuse(id, "not_ready", "attach first");
        }
        self.forward(&method, id.map(Waiting::Reply), params)
    }

    pub fn on_engine(&mut self, line: &[u8]) -> Vec<Out> {
        let Ok(Value::Object(msg)) = serde_json::from_slice::<Value>(line) else {
            return self.dropped();
        };
        if let Some(name) = msg.get("event") {
            if name != "browserActive" {
                return self.dropped();
            }
            let active = msg
                .get("data")
                .and_then(|d| d.get("active"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            self.active = active;
            return vec![event("browserActive", json!({ "active": active }))];
        }
        let Some(waiting) = msg
            .get("id")
            .and_then(Value::as_u64)
            .and_then(|id| self.waiting.remove(&id))
        else {
            return self.dropped();
        };
        let ok = msg.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let result = msg.get("result");
        let error = msg.get("error");
        match waiting {
            Waiting::Reply(id) => vec![reply(id, ok, result, error)],
            Waiting::Attach(id) => {
                let waiters = match std::mem::take(&mut self.attach) {
                    Attach::InFlight(w) => w,
                    _ => Vec::new(),
                };
                if ok {
                    self.attach = Attach::Done;
                    self.active = result
                        .and_then(|r| r.get("active"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                }
                id.into_iter()
                    .chain(waiters)
                    .map(|id| reply(id, ok, result, error))
                    .collect()
            }
        }
    }

    fn attach(&mut self, id: Option<Value>, mut params: Value) -> Vec<Out> {
        params["browserPid"] = json!(self.browser_pid);
        match &mut self.attach {
            Attach::InFlight(waiters) => {
                waiters.extend(id);
                Vec::new()
            }
            Attach::Done => id
                .map(|id| reply(id, true, Some(&json!({ "active": self.active })), None))
                .into_iter()
                .collect(),
            Attach::None => {
                let out = self.forward("browser.attach", Some(Waiting::Attach(id)), params);
                if matches!(out.as_slice(), [Out::Engine(_)]) {
                    self.attach = Attach::InFlight(Vec::new());
                }
                out
            }
        }
    }

    fn forward(&mut self, method: &str, waiting: Option<Waiting>, params: Value) -> Vec<Out> {
        let mut msg = Map::new();
        let pipe_id = waiting.as_ref().map(|_| {
            self.next_id += 1;
            self.next_id - 1
        });
        if let Some(id) = pipe_id {
            msg.insert("id".into(), id.into());
        }
        msg.insert("method".into(), method.into());
        msg.insert("params".into(), params);
        let mut line = serde_json::to_vec(&msg).unwrap_or_default();
        let ext_id = waiting.as_ref().and_then(Waiting::ext_id).cloned();
        if line.is_empty() || line.len() > MAX_LINE {
            return self.refuse(ext_id, "bad_request", "message too large");
        }
        if let (Some(id), Some(w)) = (pipe_id, waiting) {
            if self.waiting.len() >= MAX_WAITING {
                return self.refuse(ext_id, "not_ready", "too many requests");
            }
            self.waiting.insert(id, w);
        }
        line.push(b'\n');
        self.counts.forwarded += 1;
        vec![Out::Engine(line)]
    }

    /// Answer a request we won't forward; notifications are just dropped.
    fn refuse(&mut self, id: Option<Value>, code: &str, message: &str) -> Vec<Out> {
        self.counts.dropped += 1;
        id.map(|id| failure(id, code, message))
            .into_iter()
            .collect()
    }

    fn dropped(&mut self) -> Vec<Out> {
        self.counts.dropped += 1;
        Vec::new()
    }
}

fn event(name: &str, data: Value) -> Out {
    Out::Extension(
        json!({ "event": name, "data": data })
            .to_string()
            .into_bytes(),
    )
}

fn failure(id: Value, code: &str, message: &str) -> Out {
    let error = json!({ "code": code, "message": message });
    reply(id, false, None, Some(&error))
}

/// A reply in the extension's id. One too big for Chrome becomes an error.
fn reply(id: Value, ok: bool, result: Option<&Value>, error: Option<&Value>) -> Out {
    let mut msg = Map::new();
    msg.insert("id".into(), id.clone());
    msg.insert("ok".into(), ok.into());
    if let Some(r) = result {
        msg.insert("result".into(), r.clone());
    }
    if let Some(e) = error {
        msg.insert("error".into(), e.clone());
    }
    let bytes = Value::Object(msg).to_string().into_bytes();
    if bytes.len() <= MAX_TO_EXTENSION {
        return Out::Extension(bytes);
    }
    failure(id, "internal", "reply too large")
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_protocol::{
        BrowserActive, BrowserAttach, BrowserGone, BrowserPage, BrowserScan, Call, Event, Request,
    };

    fn json_of(out: &Out) -> Value {
        match out {
            Out::Extension(b) => serde_json::from_slice(b).unwrap(),
            Out::Engine(b) => {
                assert_eq!(b.last(), Some(&b'\n'));
                serde_json::from_slice(b).unwrap()
            }
        }
    }

    fn all(outs: &[Out]) -> Vec<Value> {
        outs.iter().map(json_of).collect()
    }

    fn ext(router: &mut Router, msg: Value) -> Vec<Out> {
        router.on_extension(msg.to_string().as_bytes())
    }

    fn engine(router: &mut Router, msg: Value) -> Vec<Out> {
        router.on_engine(msg.to_string().as_bytes())
    }

    /// Connected and attached; returns the router.
    fn attached(pid: u32) -> Router {
        let mut r = Router::new(pid);
        r.on_connected();
        let out = ext(
            &mut r,
            json!({"id": 1, "method": "browser.attach", "params": {}}),
        );
        let id = json_of(&out[0])["id"].as_u64().unwrap();
        engine(
            &mut r,
            json!({"id": id, "ok": true, "result": {"active": true}}),
        );
        r
    }

    #[test]
    fn method_names_match_the_protocol() {
        let calls = [
            Call::BrowserAttach(BrowserAttach {
                browser: Default::default(),
                browser_pid: 0,
                extension_version: String::new(),
            }),
            Call::BrowserScan(BrowserScan::default()),
            Call::BrowserPage(BrowserPage::default()),
            Call::BrowserGone(BrowserGone::default()),
        ];
        for (call, name) in calls.into_iter().zip(METHODS) {
            let v = serde_json::to_value(Request { id: None, call }).unwrap();
            assert_eq!(v["method"], name);
        }
        let v = serde_json::to_value(Event::BrowserActive(BrowserActive { active: true })).unwrap();
        assert_eq!(
            v,
            json!({"event": "browserActive", "data": {"active": true}})
        );
    }

    #[test]
    fn only_browser_methods_reach_the_engine() {
        let mut r = attached(7);
        for msg in [
            json!({"id": 5, "method": "config.get", "params": {}}),
            json!({"id": 5, "method": "hello", "params": {"token": "x"}}),
            json!({"method": "vault.list"}),
            json!({"id": 5, "params": {}}),
            json!([1, 2]),
            json!({"id": {"x": 1}, "method": "browser.scan", "params": {}}),
        ] {
            assert!(ext(&mut r, msg).is_empty());
        }
        assert!(r.on_extension(b"not json").is_empty());

        let out = all(&ext(
            &mut r,
            json!({"method": "browser.page", "params": {"seq": 1}}),
        ));
        assert_eq!(
            out,
            vec![json!({"method": "browser.page", "params": {"seq": 1}})]
        );
        let out = all(&ext(
            &mut r,
            json!({"method": "browser.gone", "params": {"window": 3}}),
        ));
        assert_eq!(out[0]["method"], "browser.gone");
        assert!(out[0].get("id").is_none());
    }

    #[test]
    fn request_ids_are_remapped_both_ways() {
        let mut r = attached(7);
        let a = all(&ext(
            &mut r,
            json!({"id": "s1", "method": "browser.scan", "params": {"blocks": []}}),
        ));
        let b = all(&ext(
            &mut r,
            json!({"id": 42, "method": "browser.scan", "params": {"blocks": []}}),
        ));
        let (pa, pb) = (a[0]["id"].as_u64().unwrap(), b[0]["id"].as_u64().unwrap());
        assert_ne!(pa, pb);
        assert!(pa > HELLO_ID && pb > HELLO_ID);

        let out = all(&engine(
            &mut r,
            json!({"id": pb, "ok": true, "result": {"hits": []}, "extra": 1}),
        ));
        assert_eq!(
            out,
            vec![json!({"id": 42, "ok": true, "result": {"hits": []}})]
        );
        let out = all(&engine(
            &mut r,
            json!({"id": pa, "ok": false, "error": {"code": "bad_request", "message": "m"}}),
        ));
        assert_eq!(
            out,
            vec![
                json!({"id": "s1", "ok": false, "error": {"code": "bad_request", "message": "m"}})
            ]
        );
        // Answered already, or never ours.
        assert!(engine(&mut r, json!({"id": pa, "ok": true})).is_empty());
        assert!(engine(&mut r, json!({"id": 999, "ok": true})).is_empty());
    }

    #[test]
    fn attach_carries_the_browser_pid() {
        let mut r = Router::new(4321);
        r.on_connected();
        let out = all(&ext(
            &mut r,
            json!({"id": 1, "method": "browser.attach",
                   "params": {"browser": "edge", "browserPid": 0, "extensionVersion": "0.1.0"}}),
        ));
        assert_eq!(out[0]["params"]["browserPid"], 4321);
        assert_eq!(out[0]["params"]["browser"], "edge");
        // Parsed by the engine's own types.
        let req: Request = serde_json::from_value(out[0].clone()).unwrap();
        assert!(matches!(req.call, Call::BrowserAttach(a) if a.browser_pid == 4321));
    }

    #[test]
    fn a_second_attach_is_answered_here() {
        let mut r = Router::new(1);
        r.on_connected();
        let first = all(&ext(&mut r, json!({"id": 1, "method": "browser.attach"})));
        assert_eq!(first.len(), 1);
        // The race: another attach while the first is in flight.
        assert!(ext(&mut r, json!({"id": 2, "method": "browser.attach"})).is_empty());
        let id = first[0]["id"].clone();
        let out = all(&engine(
            &mut r,
            json!({"id": id, "ok": true, "result": {"active": true}}),
        ));
        assert_eq!(
            out,
            vec![
                json!({"id": 1, "ok": true, "result": {"active": true}}),
                json!({"id": 2, "ok": true, "result": {"active": true}}),
            ]
        );
        // Later ones get the current state without bothering the engine.
        engine(
            &mut r,
            json!({"event": "browserActive", "data": {"active": false}}),
        );
        let out = all(&ext(&mut r, json!({"id": 3, "method": "browser.attach"})));
        assert_eq!(
            out,
            vec![json!({"id": 3, "ok": true, "result": {"active": false}})]
        );
    }

    #[test]
    fn a_failed_attach_can_be_retried() {
        let mut r = Router::new(1);
        r.on_connected();
        let first = all(&ext(&mut r, json!({"id": 1, "method": "browser.attach"})));
        engine(
            &mut r,
            json!({"id": first[0]["id"], "ok": false, "error": {"code": "internal", "message": "x"}}),
        );
        let again = all(&ext(&mut r, json!({"id": 2, "method": "browser.attach"})));
        assert_eq!(again[0]["method"], "browser.attach");
    }

    #[test]
    fn nothing_but_attach_passes_before_attaching() {
        let mut r = Router::new(1);
        r.on_connected();
        let out = all(&ext(
            &mut r,
            json!({"id": 9, "method": "browser.scan", "params": {}}),
        ));
        assert_eq!(out[0]["error"]["code"], "not_ready");
        assert!(ext(&mut r, json!({"method": "browser.page", "params": {}})).is_empty());
    }

    #[test]
    fn without_an_engine_requests_fail_and_notifications_vanish() {
        let mut r = Router::new(1);
        let out = all(&ext(&mut r, json!({"id": 1, "method": "browser.attach"})));
        assert_eq!(
            out,
            vec![
                json!({"id": 1, "ok": false, "error": {"code": "not_ready", "message": "Veil isn't running"}})
            ]
        );
        assert!(ext(&mut r, json!({"method": "browser.page", "params": {}})).is_empty());
        assert_eq!(r.counts().forwarded, 0);
    }

    #[test]
    fn losing_the_engine_fails_requests_and_says_inactive_once() {
        let mut r = attached(1);
        let scan = all(&ext(
            &mut r,
            json!({"id": 5, "method": "browser.scan", "params": {}}),
        ));
        let out = all(&r.on_disconnected());
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[0],
            json!({"id": 5, "ok": false, "error": {"code": "not_ready", "message": "Veil isn't running"}})
        );
        assert_eq!(
            out[1],
            json!({"event": "browserActive", "data": {"active": false}})
        );
        assert!(r.on_disconnected().is_empty());
        // The late reply is nobody's now.
        assert!(engine(&mut r, json!({"id": scan[0]["id"], "ok": true})).is_empty());

        let out = all(&r.on_connected());
        assert_eq!(out, vec![json!({"event": "hostConnected", "data": {}})]);
        assert_eq!(all(&r.on_disconnected()).len(), 1);
    }

    #[test]
    fn only_browser_active_events_reach_the_extension() {
        let mut r = attached(1);
        assert!(engine(&mut r, json!({"event": "status", "data": {"live": true}})).is_empty());
        assert!(engine(&mut r, json!({"event": "config", "data": {"words": ["x"]}})).is_empty());
        let out = all(&engine(
            &mut r,
            json!({"event": "browserActive", "data": {"active": true, "more": "x"}}),
        ));
        assert_eq!(
            out,
            vec![json!({"event": "browserActive", "data": {"active": true}})]
        );
        assert!(r.on_engine(b"{broken").is_empty());
    }

    #[test]
    fn messages_too_big_for_the_other_side_are_refused() {
        let mut r = attached(1);
        let text = "x".repeat(MAX_LINE);
        let out = all(&ext(
            &mut r,
            json!({"id": 3, "method": "browser.scan", "params": {"blocks": [{"id": 1, "text": text}]}}),
        ));
        assert_eq!(out[0]["error"]["code"], "bad_request");
        assert!(
            ext(
                &mut r,
                json!({"method": "browser.page", "params": {"url": text}})
            )
            .is_empty()
        );

        let sent = all(&ext(
            &mut r,
            json!({"id": 4, "method": "browser.scan", "params": {}}),
        ));
        let big = "y".repeat(MAX_TO_EXTENSION);
        let out = all(&engine(
            &mut r,
            json!({"id": sent[0]["id"], "ok": true, "result": {"pad": big}}),
        ));
        assert_eq!(
            out,
            vec![
                json!({"id": 4, "ok": false, "error": {"code": "internal", "message": "reply too large"}})
            ]
        );
    }
}
