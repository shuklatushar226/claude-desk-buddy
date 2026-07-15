use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Event {
    pub r#type: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub payload: serde_json::Value,
    /// Terminal identity captured by the hook wrapper (iterm/tmux/tty), used by
    /// the `beeline` command to raise the exact pane an agent is blocked in.
    #[serde(default)]
    pub term: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct StoredEvent {
    pub event: Event,
    pub received_ms: u64,
}

/// A latched status upsert (POST /status) from a universal source — a watcher or
/// any external tool. Unlike the dense transient `Event` stream, a status "thing"
/// persists on the board until its `ttl_ms` lapses or it is re-upserted by
/// `source:key`. `severity` is a hint; the per-source cap in `state` has final say.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct StatusUpdate {
    pub source: String,
    pub key: String,
    /// Freeform state label (e.g. "dirty", "discharging") — informational only.
    #[serde(default)]
    pub state: String,
    /// Human one-liner shown on the card (redacted before storage).
    #[serde(default)]
    pub line: String,
    /// How long this thing stays latched with no refresh (0 → a sane default).
    #[serde(default)]
    pub ttl_ms: u64,
    /// Requested severity ("beckon"/"alert"/"active"/"good"/"info"); capped per source.
    #[serde(default)]
    pub severity: String,
}

pub struct RingBuffer {
    cap: usize,
    items: VecDeque<StoredEvent>,
}

impl RingBuffer {
    pub fn new(cap: usize) -> Self {
        Self { cap, items: VecDeque::with_capacity(cap) }
    }
    pub fn push(&mut self, e: StoredEvent) {
        if self.items.len() == self.cap {
            self.items.pop_front();
        }
        self.items.push_back(e);
    }
    pub fn recent(&self, n: usize) -> Vec<StoredEvent> {
        self.items.iter().rev().take(n).cloned().collect()
    }
    // No production call site yet; kept as standard collection API and exercised by tests.
    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.items.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(t: &str, ms: u64) -> StoredEvent {
        StoredEvent {
            event: Event {
                r#type: t.into(),
                source: "test".into(),
                detail: None,
                payload: serde_json::Value::Null,
                term: serde_json::Value::Null,
            },
            received_ms: ms,
        }
    }

    #[test]
    fn evicts_oldest_beyond_capacity() {
        let mut b = RingBuffer::new(2);
        b.push(ev("a", 1));
        b.push(ev("b", 2));
        b.push(ev("c", 3));
        assert_eq!(b.len(), 2);
        let r = b.recent(10);
        assert_eq!(r[0].event.r#type, "c");
        assert_eq!(r[1].event.r#type, "b");
    }

    #[test]
    fn recent_is_most_recent_first_and_limited() {
        let mut b = RingBuffer::new(50);
        b.push(ev("a", 1));
        b.push(ev("b", 2));
        b.push(ev("c", 3));
        let r = b.recent(2);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].event.r#type, "c");
        assert_eq!(r[1].event.r#type, "b");
    }

    #[test]
    fn event_deserializes_with_defaults() {
        let e: Event = serde_json::from_str(r#"{"type":"Stop"}"#).unwrap();
        assert_eq!(e.r#type, "Stop");
        assert_eq!(e.source, "");
        assert!(e.detail.is_none());
    }
}
