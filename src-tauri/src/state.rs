use std::sync::Mutex;

use crate::events::{Event, RingBuffer, StoredEvent};
use crate::mood::{Mood, MoodEngine};

pub struct AppState {
    pub buffer: Mutex<RingBuffer>,
    pub mood: Mutex<MoodEngine>,
}

impl AppState {
    pub fn new(now_ms: u64) -> Self {
        Self {
            buffer: Mutex::new(RingBuffer::new(50)),
            mood: Mutex::new(MoodEngine::new(now_ms)),
        }
    }

    pub fn ingest(&self, event: Event, now_ms: u64) -> (StoredEvent, Mood) {
        let stored = StoredEvent { event: event.clone(), received_ms: now_ms };
        self.buffer.lock().unwrap().push(stored.clone());
        let mood = self.mood.lock().unwrap().apply(&event.r#type, now_ms);
        (stored, mood)
    }

    pub fn tick(&self, now_ms: u64) -> Mood {
        self.mood.lock().unwrap().tick(now_ms)
    }

    pub fn recent(&self, n: usize) -> Vec<StoredEvent> {
        self.buffer.lock().unwrap().recent(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(t: &str) -> Event {
        Event { r#type: t.into(), source: "test".into(), detail: None, payload: serde_json::Value::Null }
    }

    #[test]
    fn ingest_stores_and_returns_mood() {
        let s = AppState::new(0);
        let (stored, mood) = s.ingest(event("Stop"), 500);
        assert_eq!(stored.received_ms, 500);
        assert_eq!(stored.event.r#type, "Stop");
        assert_eq!(mood, Mood::Happy);
        assert_eq!(s.recent(10).len(), 1);
    }

    #[test]
    fn recent_reflects_ingest_order() {
        let s = AppState::new(0);
        s.ingest(event("SessionStart"), 1);
        s.ingest(event("Stop"), 2);
        let r = s.recent(5);
        assert_eq!(r[0].event.r#type, "Stop");
        assert_eq!(r[1].event.r#type, "SessionStart");
    }
}
