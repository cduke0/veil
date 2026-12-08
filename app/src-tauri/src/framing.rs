//! NDJSON framing for the engine pipe (docs/ipc-protocol.md): one UTF-8 JSON
//! message per line, at most 1 MiB per line. Pure, no I/O.

use serde::Serialize;
use serde_json::Value;

use crate::error::CallError;

/// Maximum accepted line length in bytes (excluding the newline).
pub const MAX_LINE: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// A line longer than [`MAX_LINE`] was dropped. Carries its length so far.
    Oversize(usize),
    /// A line wasn't valid UTF-8 and was dropped.
    InvalidUtf8,
}

/// Splits a byte stream into lines. Handles lines split across reads and
/// `\r\n` endings, skips blank lines, and drops oversize lines without keeping
/// their content around.
#[derive(Debug, Default)]
pub struct LineBuffer {
    buf: Vec<u8>,
    /// Inside an oversize line: discard bytes until the next newline.
    discarding: bool,
}

impl LineBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed bytes; returns every complete line (or error) in order.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<Result<String, FrameError>> {
        let mut out = Vec::new();
        let mut rest = chunk;
        while let Some(pos) = rest.iter().position(|&b| b == b'\n') {
            let (head, tail) = rest.split_at(pos);
            rest = &tail[1..];
            if self.discarding {
                self.discarding = false;
                self.buf.clear();
                continue;
            }
            self.buf.extend_from_slice(head);
            let line = std::mem::take(&mut self.buf);
            if let Some(result) = finish_line(line) {
                out.push(result);
            }
        }
        if self.discarding {
            return out;
        }
        self.buf.extend_from_slice(rest);
        if self.buf.len() > MAX_LINE {
            out.push(Err(FrameError::Oversize(self.buf.len())));
            self.buf = Vec::new();
            self.discarding = true;
        }
        out
    }

    /// Bytes buffered for an incomplete line.
    #[cfg(test)]
    pub fn pending(&self) -> usize {
        self.buf.len()
    }
}

fn finish_line(mut line: Vec<u8>) -> Option<Result<String, FrameError>> {
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    if line.len() > MAX_LINE {
        return Some(Err(FrameError::Oversize(line.len())));
    }
    if line.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    Some(String::from_utf8(line).map_err(|_| FrameError::InvalidUtf8))
}

#[derive(Serialize)]
struct OutRequest<'a> {
    id: u64,
    method: &'a str,
    params: &'a Value,
}

/// One request line, newline-terminated.
pub fn encode_request(id: u64, method: &str, params: &Value) -> String {
    let params = if params.is_null() {
        &Value::Object(Default::default())
    } else {
        params
    };
    let mut s = serde_json::to_string(&OutRequest { id, method, params })
        .unwrap_or_else(|_| format!(r#"{{"id":{id},"method":"","params":{{}}}}"#));
    s.push('\n');
    s
}

/// A parsed line from the engine.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Response {
        id: u64,
        result: Result<Value, CallError>,
    },
    /// An engine push. `raw` is the whole message (`{event, data}`), forwarded
    /// to the frontend as-is.
    Event {
        name: String,
        raw: Value,
    },
    Unknown,
}

pub fn parse_incoming(line: &str) -> Incoming {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Incoming::Unknown;
    };
    if let Some(name) = value.get("event").and_then(Value::as_str) {
        return Incoming::Event {
            name: name.to_string(),
            raw: value,
        };
    }
    let (Some(id), Some(ok)) = (
        value.get("id").and_then(Value::as_u64),
        value.get("ok").and_then(Value::as_bool),
    ) else {
        return Incoming::Unknown;
    };
    let result = if ok {
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    } else {
        let err = value.get("error");
        let field = |k: &str| {
            err.and_then(|e| e.get(k))
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        Err(CallError::new(
            field("code").unwrap_or_else(|| "internal".into()),
            field("message").unwrap_or_else(|| "The Veil engine reported an error.".into()),
        ))
    };
    Incoming::Response { id, result }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn lines(results: Vec<Result<String, FrameError>>) -> Vec<String> {
        results.into_iter().map(|r| r.unwrap()).collect()
    }

    #[test]
    fn splits_complete_lines() {
        let mut b = LineBuffer::new();
        assert_eq!(
            lines(b.push(b"{\"a\":1}\n{\"b\":2}\n")),
            ["{\"a\":1}", "{\"b\":2}"]
        );
        assert_eq!(b.pending(), 0);
    }

    #[test]
    fn joins_lines_split_across_chunks() {
        let mut b = LineBuffer::new();
        assert!(b.push(b"{\"ev").is_empty());
        assert!(b.push(b"ent\":").is_empty());
        assert_eq!(lines(b.push(b"1}\n{\"x\"")), ["{\"event\":1}"]);
        assert_eq!(b.pending(), 4);
        assert_eq!(lines(b.push(b":2}\n")), ["{\"x\":2}"]);
    }

    #[test]
    fn strips_crlf_and_skips_blank_lines() {
        let mut b = LineBuffer::new();
        assert_eq!(lines(b.push(b"{}\r\n\r\n\n  \n{}\n")), ["{}", "{}"]);
    }

    #[test]
    fn drops_oversize_line_and_recovers() {
        let mut b = LineBuffer::new();
        let big = vec![b'a'; MAX_LINE + 10];
        let out = b.push(&big);
        assert_eq!(out.len(), 1);
        assert!(matches!(out[0], Err(FrameError::Oversize(_))));
        // Rest of the oversize line is discarded, the next line comes through.
        assert!(b.push(b"aaaa").is_empty());
        assert_eq!(lines(b.push(b"aaa\n{\"ok\":true}\n")), ["{\"ok\":true}"]);
    }

    #[test]
    fn oversize_line_in_single_chunk() {
        let mut b = LineBuffer::new();
        let mut data = vec![b'a'; MAX_LINE + 1];
        data.extend_from_slice(b"\n{}\n");
        let out = b.push(&data);
        assert!(matches!(out[0], Err(FrameError::Oversize(_))));
        assert_eq!(out[1], Ok("{}".to_string()));
    }

    #[test]
    fn line_at_limit_is_accepted() {
        let mut b = LineBuffer::new();
        let mut data = vec![b'a'; MAX_LINE];
        data.push(b'\n');
        let out = b.push(&data);
        assert_eq!(out.len(), 1);
        assert!(out[0].is_ok());
    }

    #[test]
    fn invalid_utf8_is_reported() {
        let mut b = LineBuffer::new();
        assert_eq!(b.push(b"\xff\xfe\n"), vec![Err(FrameError::InvalidUtf8)]);
    }

    #[test]
    fn encodes_request_line() {
        let s = encode_request(7, "control.panic", &json!({"on": true}));
        assert_eq!(
            s,
            "{\"id\":7,\"method\":\"control.panic\",\"params\":{\"on\":true}}\n"
        );
        let s = encode_request(1, "status.get", &Value::Null);
        assert_eq!(s, "{\"id\":1,\"method\":\"status.get\",\"params\":{}}\n");
    }

    #[test]
    fn encoded_request_matches_protocol_crate() {
        let line = encode_request(3, "status.get", &json!({}));
        let req: veil_protocol::Request = serde_json::from_str(line.trim_end()).unwrap();
        assert_eq!(req.id, Some(3));
        assert_eq!(
            req.call,
            veil_protocol::Call::StatusGet(veil_protocol::Empty {})
        );
    }

    #[test]
    fn parses_success_response() {
        assert_eq!(
            parse_incoming(r#"{"id":4,"ok":true,"result":{"on":true}}"#),
            Incoming::Response {
                id: 4,
                result: Ok(json!({"on": true}))
            }
        );
        assert_eq!(
            parse_incoming(r#"{"id":5,"ok":true}"#),
            Incoming::Response {
                id: 5,
                result: Ok(Value::Null)
            }
        );
    }

    #[test]
    fn parses_error_response() {
        let r = veil_protocol::Response::err(9, veil_protocol::ErrorCode::NoSession, "No session");
        let line = serde_json::to_string(&r).unwrap();
        assert_eq!(
            parse_incoming(&line),
            Incoming::Response {
                id: 9,
                result: Err(CallError::new("no_session", "No session"))
            }
        );
        match parse_incoming(r#"{"id":2,"ok":false}"#) {
            Incoming::Response { result: Err(e), .. } => assert_eq!(e.code, "internal"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn parses_event() {
        let e = veil_protocol::Event::Hotkey(veil_protocol::HotkeyEvent {
            action: veil_protocol::HotkeyAction::Panic,
        });
        let line = serde_json::to_string(&e).unwrap();
        match parse_incoming(&line) {
            Incoming::Event { name, raw } => {
                assert_eq!(name, "hotkey");
                assert_eq!(raw, json!({"event": "hotkey", "data": {"action": "panic"}}));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn garbage_is_unknown() {
        assert_eq!(parse_incoming("not json"), Incoming::Unknown);
        assert_eq!(parse_incoming("[1,2]"), Incoming::Unknown);
        assert_eq!(parse_incoming(r#"{"id":"x","ok":true}"#), Incoming::Unknown);
        assert_eq!(
            parse_incoming(r#"{"method":"x","params":{}}"#),
            Incoming::Unknown
        );
    }
}
