//! Fan-out of engine events to authenticated clients.
//!
//! Each connection owns a bounded outbound queue drained by its writer
//! thread. Events are serialized once and `try_send` to every client: a slow
//! client loses events (status is re-sent at 4 Hz anyway) instead of stalling
//! the engine.

use std::collections::BTreeMap;
use std::sync::Arc;

use crossbeam_channel::{Sender, TrySendError};
use parking_lot::Mutex;
use serde::Serialize;
use veil_protocol::{Event, Notice};

/// What a connection's writer sends next.
#[derive(Debug, Clone)]
pub enum Outbound {
    /// One complete NDJSON line, including the trailing `\n`.
    Line(Arc<str>),
    /// Flush what's queued, then close the connection.
    Close,
}

/// Serialize a message as one NDJSON line.
pub fn encode_line<T: Serialize>(value: &T) -> serde_json::Result<String> {
    let mut s = serde_json::to_string(value)?;
    s.push('\n');
    Ok(s)
}

#[derive(Default)]
struct HubInner {
    clients: BTreeMap<u64, Sender<Outbound>>,
    /// Browser extension connections: they get `browserActive` and nothing
    /// else, and nobody else gets it.
    browsers: BTreeMap<u64, Sender<Outbound>>,
    /// Notices that should reach clients that connect later (e.g. "Discord
    /// updated, restart it"), keyed by code.
    sticky: BTreeMap<String, Notice>,
    dropped: u64,
}

#[derive(Default)]
pub struct Hub {
    inner: Mutex<HubInner>,
}

impl Hub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start delivering events to `conn`. Sticky notices are sent first.
    pub fn add(&self, conn: u64, tx: Sender<Outbound>) {
        let mut inner = self.inner.lock();
        for notice in inner.sticky.values() {
            if let Ok(line) = encode_line(&Event::Notice(notice.clone())) {
                let _ = tx.try_send(Outbound::Line(line.into()));
            }
        }
        inner.clients.insert(conn, tx);
    }

    /// Start delivering `browserActive` (and only that) to `conn`.
    pub fn add_browser(&self, conn: u64, tx: Sender<Outbound>) {
        self.inner.lock().browsers.insert(conn, tx);
    }

    pub fn remove(&self, conn: u64) {
        let mut inner = self.inner.lock();
        inner.clients.remove(&conn);
        inner.browsers.remove(&conn);
    }

    pub fn len(&self) -> usize {
        self.inner.lock().clients.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Events dropped because a client's queue was full.
    pub fn dropped(&self) -> u64 {
        self.inner.lock().dropped
    }

    pub fn broadcast(&self, event: &Event) {
        let line: Arc<str> = match encode_line(event) {
            Ok(l) => l.into(),
            Err(_) => {
                tracing::error!("couldn't encode an event");
                return;
            }
        };
        let mut inner = self.inner.lock();
        let browsers = matches!(event, Event::BrowserActive(_));
        let mut gone = Vec::new();
        let mut dropped = 0;
        let targets = if browsers {
            &inner.browsers
        } else {
            &inner.clients
        };
        for (id, tx) in targets {
            match tx.try_send(Outbound::Line(line.clone())) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => dropped += 1,
                Err(TrySendError::Disconnected(_)) => gone.push(*id),
            }
        }
        inner.dropped += dropped;
        for id in gone {
            if browsers {
                inner.browsers.remove(&id);
            } else {
                inner.clients.remove(&id);
            }
        }
    }

    pub fn notice(&self, notice: Notice) {
        self.broadcast(&Event::Notice(notice));
    }

    /// Broadcast now and replay to clients that connect later.
    pub fn sticky_notice(&self, notice: Notice) {
        self.inner
            .lock()
            .sticky
            .insert(notice.code.clone(), notice.clone());
        self.notice(notice);
    }

    pub fn clear_sticky(&self, code: &str) {
        self.inner.lock().sticky.remove(code);
    }

    pub fn sticky(&self) -> Vec<Notice> {
        self.inner.lock().sticky.values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::bounded;
    use veil_protocol::{HotkeyAction, HotkeyEvent, NoticeLevel};

    fn notice(code: &str) -> Notice {
        Notice {
            level: NoticeLevel::Info,
            code: code.into(),
            message: "m".into(),
        }
    }

    fn line(o: Outbound) -> String {
        match o {
            Outbound::Line(l) => l.to_string(),
            Outbound::Close => panic!("unexpected close"),
        }
    }

    #[test]
    fn broadcast_reaches_every_client_as_one_line() {
        let hub = Hub::new();
        let (a_tx, a_rx) = bounded(8);
        let (b_tx, b_rx) = bounded(8);
        hub.add(1, a_tx);
        hub.add(2, b_tx);
        hub.broadcast(&Event::Hotkey(HotkeyEvent {
            action: HotkeyAction::Panic,
        }));
        let expected = "{\"event\":\"hotkey\",\"data\":{\"action\":\"panic\"}}\n";
        assert_eq!(line(a_rx.try_recv().unwrap()), expected);
        assert_eq!(line(b_rx.try_recv().unwrap()), expected);
    }

    #[test]
    fn full_queues_drop_and_dead_clients_are_removed() {
        let hub = Hub::new();
        let (a_tx, _a_rx) = bounded(1);
        let (b_tx, b_rx) = bounded(1);
        hub.add(1, a_tx);
        hub.add(2, b_tx);
        drop(b_rx);
        hub.notice(notice("x"));
        hub.notice(notice("y"));
        assert_eq!(hub.len(), 1);
        assert_eq!(hub.dropped(), 1);
        hub.remove(1);
        assert!(hub.is_empty());
    }

    #[test]
    fn sticky_notices_replay_to_new_clients_until_cleared() {
        let hub = Hub::new();
        hub.sticky_notice(notice("discord_updated_restart_needed"));
        let (tx, rx) = bounded(8);
        hub.add(1, tx);
        assert!(line(rx.try_recv().unwrap()).contains("discord_updated_restart_needed"));
        hub.clear_sticky("discord_updated_restart_needed");
        let (tx2, rx2) = bounded(8);
        hub.add(2, tx2);
        assert!(rx2.try_recv().is_err());
    }
}
