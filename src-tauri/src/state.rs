use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;

use crate::events::{Event, RingBuffer, StoredEvent};
use crate::fleet::{BeckonTarget, EventKind, Fleet, FleetEvent, TermInfo};
use crate::mood::Mood;
use crate::redact::{redact_str, redact_value};

/// A candidate native notification produced by `ingest`; the `Governor` decides
/// whether it actually fires (dedupe / cooldown / mute / snooze).
pub struct Notify {
    pub title: String,
    pub body: String,
    pub dedupe_key: String,
}

const PER_KEY_COOLDOWN_MS: u64 = 60_000;
const GLOBAL_COOLDOWN_MS: u64 = 4_000;

/// Rations the scarce native-notification channel — the only one that pierces
/// fullscreen — so a busy engineer never trains himself to ignore it.
struct Governor {
    muted: bool,
    snooze_until: u64,
    last_notified: HashMap<String, u64>,
    global_last: u64,
}

impl Governor {
    fn new() -> Self {
        Self { muted: false, snooze_until: 0, last_notified: HashMap::new(), global_last: 0 }
    }
    fn should_notify(&mut self, dedupe_key: &str, now: u64) -> bool {
        if self.muted || now < self.snooze_until {
            return false;
        }
        // Keep the dedupe map bounded to recently-notified keys.
        self.last_notified.retain(|_, t| now.saturating_sub(*t) < PER_KEY_COOLDOWN_MS);
        // `global_last == 0` means we've never notified — don't gate the first one.
        if self.global_last != 0 && now.saturating_sub(self.global_last) < GLOBAL_COOLDOWN_MS {
            return false;
        }
        if let Some(&t) = self.last_notified.get(dedupe_key) {
            if now.saturating_sub(t) < PER_KEY_COOLDOWN_MS {
                return false;
            }
        }
        self.last_notified.insert(dedupe_key.to_string(), now);
        self.global_last = now;
        true
    }
}

pub struct AppState {
    pub buffer: Mutex<RingBuffer>,
    fleet: Mutex<Fleet>,
    governor: Mutex<Governor>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            buffer: Mutex::new(RingBuffer::new(50)),
            fleet: Mutex::new(Fleet::new()),
            governor: Mutex::new(Governor::new()),
        }
    }

    /// The one hot path: classify the event, redact it, update the fleet, and
    /// return the redacted stored event, the new aggregate mood, and an optional
    /// notification candidate (Beckon / hard failure).
    pub fn ingest(&self, event: Event, now_ms: u64) -> (StoredEvent, Mood, Option<Notify>) {
        let key = session_key(&event);
        let kind = classify(&event);
        let cwd = pstr(&event.payload, "cwd");
        let term = term_info(&event.term);

        // Redacted human text for the fleet + notification.
        let pending = if kind == EventKind::Beckon {
            Some(redact_str(&beckon_text(&event)))
        } else {
            None
        };
        let error = if kind == EventKind::Failure {
            Some(redact_str(&failure_text(&event)))
        } else {
            None
        };

        // Redact the event we store/emit (payload + detail).
        let mut ev_red = event.clone();
        redact_value(&mut ev_red.payload);
        if let Some(d) = ev_red.detail.as_mut() {
            *d = redact_str(d);
        }
        let stored = StoredEvent { event: ev_red, received_ms: now_ms };
        self.buffer.lock().unwrap().push(stored.clone());

        let fe = FleetEvent { cwd, term, pending: pending.clone(), error: error.clone() };
        let mood = self.fleet.lock().unwrap().apply(key.clone(), kind, fe, now_ms);

        let notify = match kind {
            EventKind::Beckon => Some(Notify {
                title: "An agent needs you".into(),
                body: pending.unwrap_or_else(|| "waiting for your input".into()),
                dedupe_key: format!("{key}:beckon"),
            }),
            EventKind::Failure => Some(Notify {
                title: "An agent failed".into(),
                body: error.unwrap_or_else(|| "a run failed".into()),
                dedupe_key: format!("{key}:fail"),
            }),
            _ => None,
        };
        (stored, mood, notify)
    }

    pub fn tick(&self, now_ms: u64) -> Mood {
        self.fleet.lock().unwrap().tick(now_ms)
    }

    pub fn recent(&self, n: usize) -> Vec<StoredEvent> {
        self.buffer.lock().unwrap().recent(n)
    }

    pub fn worst_beckon(&self) -> Option<BeckonTarget> {
        self.fleet.lock().unwrap().worst_beckon()
    }

    pub fn ack(&self, key: &str, now_ms: u64) {
        self.fleet.lock().unwrap().ack(key, now_ms);
    }

    pub fn governor_should_notify(&self, dedupe_key: &str, now_ms: u64) -> bool {
        self.governor.lock().unwrap().should_notify(dedupe_key, now_ms)
    }

    /// Returns the new muted state.
    pub fn toggle_mute(&self) -> bool {
        let mut g = self.governor.lock().unwrap();
        g.muted = !g.muted;
        g.muted
    }

    pub fn snooze(&self, until_ms: u64) {
        self.governor.lock().unwrap().snooze_until = until_ms;
    }
}

fn pstr(v: &Value, key: &str) -> String {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn term_info(term: &Value) -> TermInfo {
    TermInfo { iterm: pstr(term, "iterm"), tmux: pstr(term, "tmux"), tty: pstr(term, "tty") }
}

fn session_key(event: &Event) -> String {
    let sid = pstr(&event.payload, "session_id");
    let base = if sid.is_empty() { "default".to_string() } else { sid };
    if matches!(event.r#type.as_str(), "SubagentStart" | "SubagentStop") {
        let aid = pstr(&event.payload, "agent_id");
        if !aid.is_empty() {
            return format!("{base}:{aid}");
        }
    }
    base
}

fn classify(event: &Event) -> EventKind {
    match event.r#type.as_str() {
        "Notification" => match pstr(&event.payload, "notification_type").as_str() {
            "permission_prompt" | "agent_needs_input" | "elicitation_dialog" => EventKind::Beckon,
            // idle_prompt / auth_success / *_complete / *_response: not urgent.
            _ => EventKind::Neutral,
        },
        "PermissionRequest" => EventKind::Beckon,
        // "Error" kept for backward-compat with manual `curl` testing.
        "PostToolUseFailure" | "StopFailure" | "Error" => EventKind::Failure,
        "PreToolUse" | "PostToolUse" | "PostToolBatch" | "UserPromptSubmit" | "SessionStart"
        | "SubagentStart" | "ToolActive" => EventKind::Working,
        "Stop" | "SubagentStop" => EventKind::Done,
        "SessionEnd" => EventKind::Ended,
        _ => EventKind::Neutral,
    }
}

fn beckon_text(event: &Event) -> String {
    let m = pstr(&event.payload, "message");
    if !m.is_empty() {
        return m;
    }
    event.detail.clone().unwrap_or_else(|| "waiting for your input".into())
}

fn failure_text(event: &Event) -> String {
    let p = &event.payload;
    for key in ["error_message", "tool_error", "error_type"] {
        let v = pstr(p, key);
        if !v.is_empty() {
            return v;
        }
    }
    event.detail.clone().unwrap_or_else(|| "a run failed".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(t: &str, payload: Value) -> Event {
        Event {
            r#type: t.into(),
            source: "claude-code".into(),
            detail: None,
            payload,
            term: Value::Null,
        }
    }

    #[test]
    fn notification_permission_prompt_beckons_and_notifies() {
        let s = AppState::new();
        let e = ev(
            "Notification",
            serde_json::json!({"session_id":"s1","cwd":"/r","notification_type":"permission_prompt","message":"Allow?"}),
        );
        let (_stored, mood, notify) = s.ingest(e, 100);
        assert_eq!(mood, Mood::Beckon);
        let n = notify.expect("beckon should propose a notification");
        assert_eq!(n.body, "Allow?");
        assert_eq!(n.dedupe_key, "s1:beckon");
    }

    #[test]
    fn stop_failure_concerns_and_notifies() {
        let s = AppState::new();
        let e = ev("StopFailure", serde_json::json!({"session_id":"s1","error_type":"rate_limit","error_message":"429"}));
        let (_stored, mood, notify) = s.ingest(e, 100);
        assert_eq!(mood, Mood::Concerned);
        assert_eq!(notify.unwrap().body, "429");
    }

    #[test]
    fn working_events_do_not_notify() {
        let s = AppState::new();
        let (_stored, mood, notify) = s.ingest(ev("PreToolUse", serde_json::json!({"session_id":"s1"})), 100);
        assert_eq!(mood, Mood::Focused);
        assert!(notify.is_none());
    }

    #[test]
    fn stored_event_is_redacted() {
        let s = AppState::new();
        let e = ev(
            "PreToolUse",
            serde_json::json!({"session_id":"s1","tool_input":{"command":"export K=sk-ABCDEFGHIJKLMNOP"}}),
        );
        let (stored, _mood, _n) = s.ingest(e, 100);
        assert!(!stored.event.payload.to_string().contains("sk-ABCDEFGHIJKLMNOP"));
    }

    #[test]
    fn governor_dedupes_and_mutes() {
        let s = AppState::new();
        assert!(s.governor_should_notify("s1:beckon", 1_000));
        // Same key within cooldown -> suppressed.
        assert!(!s.governor_should_notify("s1:beckon", 2_000));
        // Different key but within the global anti-burst cooldown -> suppressed.
        assert!(!s.governor_should_notify("s2:beckon", 2_500));
        // Past global cooldown, new key -> allowed.
        assert!(s.governor_should_notify("s2:beckon", 10_000));
        s.toggle_mute();
        assert!(!s.governor_should_notify("s3:beckon", 100_000));
    }

    #[test]
    fn worst_beckon_and_ack_flow() {
        let s = AppState::new();
        s.ingest(ev("Notification", serde_json::json!({"session_id":"s1","notification_type":"permission_prompt","message":"Allow?"})), 100);
        let t = s.worst_beckon().expect("a beckon target");
        assert_eq!(t.key, "s1");
        s.ack("s1", 200);
        assert!(s.worst_beckon().is_none());
    }
}
