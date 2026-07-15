use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;

use crate::events::{Event, RingBuffer, StoredEvent};
use crate::fleet::{basename, BeckonTarget, EventKind, Fleet, FleetEvent, SessionCard, TermInfo};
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

        // Synthesized "doing X" line — only when the event carried a tool, so a
        // tool-less Working event preserves the prior line. Derive from the RAW
        // payload, then redact, so basenames/verbs survive masking.
        let activity = if pstr(&event.payload, "tool_name").is_empty() {
            None
        } else {
            Some(redact_str(&activity_line(&event.payload)))
        };

        let fe = FleetEvent { cwd, term, pending: pending.clone(), error: error.clone(), activity };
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

    pub fn roster(&self, now_ms: u64) -> Vec<SessionCard> {
        self.fleet.lock().unwrap().roster(now_ms)
    }

    pub fn beeline_target(&self, key: &str) -> Option<BeckonTarget> {
        self.fleet.lock().unwrap().target_for(key)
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

// ---- activity synthesis: raw event -> short "doing X" line (no LLM) ----------

fn activity_line(p: &Value) -> String {
    let tool = pstr(p, "tool_name");
    let ti = p.get("tool_input").cloned().unwrap_or(Value::Null);
    let field = |k: &str| pstr(&ti, k);
    let base = |k: &str| basename(&pstr(&ti, k));
    match tool.as_str() {
        "Edit" => phrase("editing", &base("file_path")),
        "NotebookEdit" => phrase("editing", &base("notebook_path")),
        "MultiEdit" => {
            let n = ti.get("edits").and_then(|e| e.as_array()).map(|a| a.len()).unwrap_or(0);
            let b = base("file_path");
            if b.is_empty() {
                "editing files".into()
            } else if n > 0 {
                format!("editing {b} (+{n})")
            } else {
                format!("editing {b}")
            }
        }
        "Write" => phrase("writing", &base("file_path")),
        "Read" => phrase("reading", &base("file_path")),
        "Grep" => quoted("searching", &field("pattern")),
        "Glob" => quoted("globbing", &field("pattern")),
        "LS" => phrase("listing", &base("path")),
        "WebFetch" => {
            let h = host(&field("url"));
            if h.is_empty() { "fetching a url".into() } else { format!("fetching {h}") }
        }
        "WebSearch" => quoted("searching web", &field("query")),
        "TodoWrite" => {
            let n = ti.get("todos").and_then(|t| t.as_array()).map(|a| a.len()).unwrap_or(0);
            format!("planning ({n} todos)")
        }
        "Task" => {
            let s = strip_plugin(&field("subagent_type"));
            if s.is_empty() { "delegating".into() } else { format!("delegating \u{2192} {s}") }
        }
        "Bash" => classify_bash(&field("command")),
        t if t.starts_with("mcp__") => {
            let parts: Vec<&str> = t.splitn(3, "__").collect();
            let srv = parts.get(1).copied().unwrap_or("mcp");
            let m = parts.get(2).copied().unwrap_or("");
            if m.is_empty() { srv.to_string() } else { format!("{}: {}", srv, humanize(m)) }
        }
        other => format!("running {}", humanize(other)),
    }
}

fn phrase(verb: &str, base: &str) -> String {
    if base.is_empty() { format!("{verb}\u{2026}") } else { format!("{verb} {base}") }
}

fn quoted(verb: &str, s: &str) -> String {
    let t = truncate20(s);
    if t.is_empty() { format!("{verb}\u{2026}") } else { format!("{verb} \"{t}\"") }
}

fn truncate20(s: &str) -> String {
    if s.chars().count() <= 20 {
        s.to_string()
    } else {
        s.chars().take(20).collect::<String>() + "\u{2026}"
    }
}

fn host(url: &str) -> String {
    url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or("").to_string()
}

fn strip_plugin(s: &str) -> String {
    s.rsplit(':').next().unwrap_or(s).trim().to_string()
}

fn humanize(s: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for c in s.chars() {
        if c == '_' || c == '-' {
            out.push(' ');
            prev_lower = false;
        } else if c.is_ascii_uppercase() {
            if prev_lower {
                out.push(' ');
            }
            out.push(c.to_ascii_lowercase());
            prev_lower = false;
        } else {
            out.push(c);
            prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_runner(a: &str) -> bool {
    matches!(a, "npm" | "pnpm" | "yarn" | "cargo" | "bun" | "deno")
}

fn is_env_assign(w: &str) -> bool {
    match w.find('=') {
        Some(eq) => {
            let n = &w[..eq];
            !n.is_empty() && n.chars().all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit())
        }
        None => false,
    }
}

fn classify_bash(command: &str) -> String {
    let words: Vec<&str> = command.split_whitespace().collect();
    let wrappers = ["sudo", "time", "nice", "env", "xargs"];
    // Command separators — skipped so a leading `cd /r &&` doesn't hide the real
    // command, and we classify the FIRST real command in a chain/pipe.
    let seps = ["&&", "||", ";", "|", "&"];
    let mut i = 0;
    while let Some(&w) = words.get(i) {
        if w == "cd" {
            i += 2;
        } else if wrappers.contains(&w) || is_env_assign(w) || seps.contains(&w) {
            i += 1;
        } else {
            break;
        }
    }
    let a = words.get(i).copied().unwrap_or("");
    let b = words.get(i + 1).copied().unwrap_or("");
    let ab = format!("{a} {b}");

    if ["cargo test", "cargo nextest", "nextest", "pytest", "go test", "jest", "vitest", "npm test", "pnpm test", "yarn test"]
        .iter().any(|p| ab.starts_with(p)) || (is_runner(a) && b == "test")
    {
        return "running tests".into();
    }
    if ["cargo build", "cargo check", "tsc", "make", "go build", "vite", "webpack"]
        .iter().any(|p| ab.starts_with(p)) || (is_runner(a) && b == "build")
    {
        return "building".into();
    }
    if ["cargo clippy", "clippy", "cargo fmt", "rustfmt", "eslint", "prettier", "ruff", "black"]
        .iter().any(|p| ab.starts_with(p))
    {
        return "linting".into();
    }
    if a == "git" {
        return match b {
            "commit" => "committing",
            "push" => "pushing",
            "pull" | "fetch" => "syncing git",
            "checkout" | "switch" => "switching branch",
            "status" | "diff" | "log" => "checking git",
            "rebase" | "merge" => "merging",
            _ => "running git",
        }
        .into();
    }
    if ab.contains("install") || b == "add" || a == "brew" || a == "bundle" {
        return "installing deps".into();
    }
    if ["cargo run", "node", "python", "python3", "uvicorn"].iter().any(|p| ab.starts_with(p))
        || (is_runner(a) && (b == "dev" || b == "start"))
    {
        return "running the app".into();
    }
    match a {
        "cat" | "head" | "tail" | "bat" | "less" => {
            let f = basename(b);
            if f.is_empty() { "reading a file".into() } else { format!("reading {f}") }
        }
        "ls" | "find" | "fd" | "tree" => "listing files".into(),
        "grep" | "rg" | "ag" => "grepping".into(),
        "mkdir" | "touch" | "mv" | "cp" | "rm" | "chmod" => "managing files".into(),
        "curl" | "wget" | "http" | "https" => "making a request".into(),
        "docker" => "running docker".into(),
        "kubectl" => "kubectl".into(),
        "psql" | "mysql" | "sqlite3" => "querying db".into(),
        "" => "running a command".into(),
        other => format!("running {other}"),
    }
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

    #[test]
    fn activity_line_maps_tools() {
        let p = |t: &str, ti: Value| serde_json::json!({"tool_name": t, "tool_input": ti});
        assert_eq!(activity_line(&p("Edit", serde_json::json!({"file_path":"/a/b/config.rs"}))), "editing config.rs");
        assert_eq!(activity_line(&p("Write", serde_json::json!({"file_path":"/x/new.rs"}))), "writing new.rs");
        assert_eq!(activity_line(&p("Bash", serde_json::json!({"command":"cd /r && cargo test -p x"}))), "running tests");
        assert_eq!(activity_line(&p("Bash", serde_json::json!({"command":"git commit -m x"}))), "committing");
        // classify BEFORE redaction sees the real command past the env-assign.
        assert_eq!(activity_line(&p("Bash", serde_json::json!({"command":"PGPASSWORD=x psql -h db"}))), "querying db");
        assert_eq!(activity_line(&p("Task", serde_json::json!({"subagent_type":"pr-review:code-reviewer"}))), "delegating \u{2192} code-reviewer");
        assert_eq!(activity_line(&p("Grep", serde_json::json!({"pattern":"fn main"}))), "searching \"fn main\"");
        assert_eq!(activity_line(&serde_json::json!({"tool_name":"mcp__github__create_pr"})), "github: create pr");
        assert_eq!(activity_line(&serde_json::json!({"tool_name":"SomethingWeird"})), "running something weird");
    }

    #[test]
    fn activity_line_degrades_on_missing_field() {
        assert_eq!(activity_line(&serde_json::json!({"tool_name":"Edit","tool_input":{}})), "editing\u{2026}");
    }

    #[test]
    fn ingest_populates_roster_activity() {
        let s = AppState::new();
        s.ingest(ev("PreToolUse", serde_json::json!({"session_id":"s1","cwd":"/home/u/web","tool_name":"Bash","tool_input":{"command":"cargo test"}})), 100);
        let r = s.roster(100);
        assert_eq!(r[0].repo, "web");
        assert_eq!(r[0].status, "working");
        assert_eq!(r[0].activity.as_deref(), Some("running tests"));
    }
}
