use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;
use serde_json::Value;

use crate::config::Config;
use crate::events::{Event, RingBuffer, StoredEvent};
use crate::fleet::{basename, BeckonTarget, EventKind, Fleet, FleetEvent, SessionCard, Severity, TermInfo};
use crate::game::{self, Progress};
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
/// fullscreen — so a busy engineer never trains himself to ignore it. Mute/snooze
/// now live in the persisted `Config` (checked in `governor_should_notify`); the
/// governor holds only the volatile dedupe/cooldown/edge maps.
struct Governor {
    last_notified: HashMap<String, u64>,
    global_last: u64,
    /// Last-seen severity rank per latched channel key, for edge-triggering: a
    /// re-upserted channel (watchers poll on a timer) only proposes a notification
    /// when it becomes strictly MORE urgent than we last saw it.
    channel_rank: HashMap<String, u8>,
}

impl Governor {
    fn new() -> Self {
        Self { last_notified: HashMap::new(), global_last: 0, channel_rank: HashMap::new() }
    }
    fn should_notify(&mut self, dedupe_key: &str, now: u64) -> bool {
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

    /// Edge detector for latched channels: true only when `key` just became more
    /// urgent (rank strictly decreased) than last seen — or is seen for the first
    /// time. Records the new rank either way. Prevents a watcher that re-asserts
    /// the same critical status every poll from re-notifying on every poll.
    fn channel_escalated(&mut self, key: &str, rank: u8) -> bool {
        match self.channel_rank.insert(key.to_string(), rank) {
            Some(prev) => rank < prev,
            None => true,
        }
    }
}

/// How high a given source is allowed to drive the FACE — the identity guard that
/// keeps "see everything" from becoming a firehose. Anything capped at `Info`
/// shows only on the card and can never animate the spark or fire a notification.
fn source_cap(source: &str) -> Severity {
    match source {
        // Battery may reach Alert when critically low (a sanctioned face-driver).
        "battery" => Severity::Alert,
        // Git and every unknown/external source are board-only by default.
        _ => Severity::Info,
    }
}

// ---- reactions (the pet talks) ----------------------------------------------

/// A structured cue the backend emits (buddy://say); the frontend picks the wording
/// from per-kind phrase pools so copy is tunable without a recompile.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Reaction {
    pub kind: String,
    pub repo: String,
    pub count: u32,
    pub mins: u32,
}

/// Rate-limits bubbles so the pet delights instead of nags.
struct ReactionGovernor {
    last_ms: u64,
    last_kind: String,
}

impl ReactionGovernor {
    fn new() -> Self {
        Self { last_ms: 0, last_kind: String::new() }
    }
    /// High-priority cues (beckon/failure/recap) may pre-empt the ambient cooldown;
    /// the same cue never repeats within a minute; a small floor prevents double-fire.
    fn allow(&mut self, kind: &str, now: u64) -> bool {
        const COOLDOWN_MS: u64 = 28_000;
        const FLOOR_MS: u64 = 4_000;
        const SAME_MS: u64 = 60_000;
        let high = matches!(kind, "beckon" | "failure" | "recap");
        if self.last_ms != 0 {
            let since = now.saturating_sub(self.last_ms);
            if since < FLOOR_MS {
                return false;
            }
            if self.last_kind == kind && since < SAME_MS {
                return false;
            }
            if !high && since < COOLDOWN_MS {
                return false;
            }
        }
        self.last_ms = now;
        self.last_kind = kind.to_string();
        true
    }
}

const FLOW_GAP_MS: u64 = 12 * 60_000;
const FLOW_MILESTONES: [u32; 3] = [30, 60, 90];

/// Per-day activity pulse: powers flow reactions ("90-min flow"), the morning cue,
/// the evening recap prompt, and the recap's "longest flow". Days are UTC-day numbers
/// (now_ms / 86_400_000) — good enough for a fun daily reset.
struct Pulse {
    day: u64,
    last_event_ms: u64,
    flow_start_ms: u64,
    longest_flow_ms: u64,
    milestones: u8,
    events_today: u32,
    recap_offered: bool,
    started: bool,
}

impl Pulse {
    fn new(day: u64) -> Self {
        Self {
            day,
            last_event_ms: 0,
            flow_start_ms: 0,
            longest_flow_ms: 0,
            milestones: 0,
            events_today: 0,
            recap_offered: false,
            started: false,
        }
    }
}

pub struct AppState {
    pub buffer: Mutex<RingBuffer>,
    fleet: Mutex<Fleet>,
    governor: Mutex<Governor>,
    reactions: Mutex<ReactionGovernor>,
    pulse: Mutex<Pulse>,
    config: Mutex<Config>,
    /// Session ids already counted toward the level game this run — dedupes so a
    /// session is XP once no matter how many prompts it sends. In-memory (per run):
    /// the only miss is a session prompting across an app restart, which is rare and
    /// harmless for a fun stat.
    counted: Mutex<HashSet<String>>,
    /// Where `config.json` lives; `None` in unit tests (persistence becomes a no-op).
    config_dir: Option<PathBuf>,
}

impl AppState {
    /// In-memory state with default config and no persistence — used by unit tests.
    #[cfg(test)]
    pub fn new() -> Self {
        Self {
            buffer: Mutex::new(RingBuffer::new(50)),
            fleet: Mutex::new(Fleet::new()),
            governor: Mutex::new(Governor::new()),
            reactions: Mutex::new(ReactionGovernor::new()),
            pulse: Mutex::new(Pulse::new(0)),
            config: Mutex::new(Config::default()),
            counted: Mutex::new(HashSet::new()),
            config_dir: None,
        }
    }

    /// Production constructor: load persisted `Config` from `dir` and remember it
    /// so mute/snooze/character changes are written back there.
    pub fn with_dir(dir: PathBuf) -> Self {
        let config = Config::load(&dir);
        Self {
            buffer: Mutex::new(RingBuffer::new(50)),
            fleet: Mutex::new(Fleet::new()),
            governor: Mutex::new(Governor::new()),
            reactions: Mutex::new(ReactionGovernor::new()),
            pulse: Mutex::new(Pulse::new(0)),
            config: Mutex::new(config),
            counted: Mutex::new(HashSet::new()),
            config_dir: Some(dir),
        }
    }

    fn persist_config(&self, cfg: &Config) {
        if let Some(dir) = &self.config_dir {
            cfg.save(dir);
        }
    }

    /// Count a session toward the level game the first time it submits a prompt.
    /// Returns the new level iff this increment crossed a level boundary. Called by
    /// `server::post_event` before `ingest` consumes the event.
    pub fn record_prompt(&self, event: &Event) -> Option<u32> {
        if event.r#type != "UserPromptSubmit" {
            return None;
        }
        // First prompt for this session id only.
        if !self.counted.lock().unwrap().insert(session_key(event)) {
            return None;
        }
        let mut cfg = self.config.lock().unwrap();
        let before = cfg.lifetime_prompt_sessions;
        cfg.lifetime_prompt_sessions = before.saturating_add(1);
        let after = cfg.lifetime_prompt_sessions;
        self.persist_config(&cfg);
        game::level_up(before, after)
    }

    /// Current leveling snapshot for the picker/progress panel.
    pub fn progress(&self) -> Progress {
        Progress::for_sessions(self.config.lock().unwrap().lifetime_prompt_sessions)
    }

    pub fn pet_talks(&self) -> bool {
        self.config.lock().unwrap().pet_talks
    }

    /// Returns the new pet_talks state, persisted.
    pub fn toggle_pet_talks(&self) -> bool {
        let mut cfg = self.config.lock().unwrap();
        cfg.pet_talks = !cfg.pet_talks;
        self.persist_config(&cfg);
        cfg.pet_talks
    }

    /// Longest continuous flow (minutes) today — for the recap.
    pub fn longest_flow_min(&self) -> u32 {
        (self.pulse.lock().unwrap().longest_flow_ms / 60_000) as u32
    }

    /// Record activity at `now`, advancing the flow tracker. Returns the flow
    /// milestones just crossed and whether this is the first activity of a new day.
    fn note_activity(&self, now: u64) -> (Vec<u32>, bool) {
        let mut p = self.pulse.lock().unwrap();
        let day = now / 86_400_000;
        let mut morning = false;
        if p.day != day {
            let had_prior_day = p.started;
            *p = Pulse::new(day);
            morning = had_prior_day;
        }
        // A gap longer than FLOW_GAP_MS starts a fresh flow.
        if !p.started || now.saturating_sub(p.last_event_ms) > FLOW_GAP_MS {
            p.flow_start_ms = now;
            p.milestones = 0;
        }
        p.started = true;
        p.last_event_ms = now;
        p.events_today = p.events_today.saturating_add(1);
        let flow_len = now.saturating_sub(p.flow_start_ms);
        p.longest_flow_ms = p.longest_flow_ms.max(flow_len);
        let mut crossed = Vec::new();
        for (i, &m) in FLOW_MILESTONES.iter().enumerate() {
            let bit = 1u8 << i;
            if flow_len >= (m as u64) * 60_000 && p.milestones & bit == 0 {
                p.milestones |= bit;
                crossed.push(m);
            }
        }
        (crossed, morning)
    }

    /// Decide an optional spoken reaction for an incoming event (called from
    /// `server::post_event` before `ingest` consumes it). Always advances the flow
    /// tracker; the ReactionGovernor gates how often the pet actually speaks.
    pub fn react_to_event(&self, event: &Event, now: u64) -> Option<Reaction> {
        // Still track flow, but stay silent when quieted or hidden off-screen.
        if !self.pet_talks() || self.is_pet_hidden() {
            self.note_activity(now);
            return None;
        }
        let (crossed, morning) = self.note_activity(now);
        let repo = basename(&pstr(&event.payload, "cwd"));
        let flow = crossed.last().map(|&m| Reaction { kind: "flow".into(), repo: String::new(), count: 0, mins: m });
        let morning_cue = || Reaction { kind: "morning".into(), repo: String::new(), count: 0, mins: 0 };
        let candidate = match classify(event) {
            EventKind::Beckon => Some(Reaction { kind: "beckon".into(), repo, count: 0, mins: 0 }),
            EventKind::Failure => Some(Reaction { kind: "failure".into(), repo, count: 0, mins: 0 }),
            EventKind::Done => Some(Reaction { kind: "done".into(), repo, count: 0, mins: 0 }),
            EventKind::Working => {
                let n = self.fleet.lock().unwrap().working_count();
                if morning {
                    Some(morning_cue())
                } else if n >= 3 {
                    Some(Reaction { kind: "fleet".into(), repo: String::new(), count: n as u32, mins: 0 })
                } else {
                    flow
                }
            }
            _ => {
                if morning {
                    Some(morning_cue())
                } else {
                    flow
                }
            }
        };
        let c = candidate?;
        if self.reactions.lock().unwrap().allow(&c.kind, now) {
            Some(c)
        } else {
            None
        }
    }

    /// Time-driven reactions (called from the 1s tick loop): once per active day,
    /// when the fleet has gone quiet, offer the evening recap.
    pub fn tick_reactions(&self, now: u64) -> Option<Reaction> {
        if !self.pet_talks() || self.is_pet_hidden() {
            return None;
        }
        let (offer, flow_min) = {
            let mut p = self.pulse.lock().unwrap();
            let quiet = p.last_event_ms != 0 && now.saturating_sub(p.last_event_ms) > 5 * 60_000;
            let active_day = p.events_today >= 20;
            let offer = quiet && active_day && !p.recap_offered;
            if offer {
                p.recap_offered = true;
            }
            (offer, (p.longest_flow_ms / 60_000) as u32)
        };
        if offer && self.reactions.lock().unwrap().allow("recap", now) {
            return Some(Reaction { kind: "recap".into(), repo: String::new(), count: 0, mins: flow_min });
        }
        None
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
        // Mute / snooze are persisted policy (Config); dedupe / cooldown are volatile
        // (Governor). Check policy first so a muted app never even consults the maps.
        {
            let cfg = self.config.lock().unwrap();
            if cfg.muted || now_ms < cfg.snooze_until {
                return false;
            }
        }
        self.governor.lock().unwrap().should_notify(dedupe_key, now_ms)
    }

    /// Upsert a latched status from a universal source (watcher or POST /status):
    /// redact the line, apply the per-source cap, update the board, and — only on a
    /// genuine severity *escalation* to a notable level — propose a notification.
    /// Returns the new aggregate mood plus that optional candidate (the caller still
    /// routes it through `governor_should_notify`, exactly like `ingest`).
    pub fn ingest_status(
        &self,
        source: &str,
        key: &str,
        severity: Severity,
        line: &str,
        ttl_ms: u64,
        now_ms: u64,
    ) -> (Mood, Option<Notify>) {
        let capped = severity.cap(source_cap(source));
        let line = redact_str(line);
        let mood = self.fleet.lock().unwrap().upsert_status(
            source.to_string(),
            key.to_string(),
            capped,
            line.clone(),
            ttl_ms,
            now_ms,
        );

        let ck = format!("{source}:{key}");
        let escalated = self.governor.lock().unwrap().channel_escalated(&ck, capped.rank());
        let notify = if escalated && capped.notable() {
            Some(Notify {
                title: status_title(source),
                body: if line.is_empty() { "needs attention".into() } else { line },
                dedupe_key: format!("{ck}:status"),
            })
        } else {
            None
        };
        (mood, notify)
    }

    pub fn source_enabled(&self, source: &str) -> bool {
        self.config.lock().unwrap().source_enabled(source)
    }

    /// Distinct repo cwds of live sessions — the set the git watcher polls.
    pub fn session_cwds(&self) -> Vec<String> {
        self.fleet.lock().unwrap().session_cwds()
    }

    pub fn config_snapshot(&self) -> Config {
        self.config.lock().unwrap().clone()
    }

    pub fn is_pet_hidden(&self) -> bool {
        self.config.lock().unwrap().pet_hidden
    }

    /// Persist whether the pet is hidden, so it survives relaunch.
    pub fn set_pet_hidden(&self, hidden: bool) {
        let mut cfg = self.config.lock().unwrap();
        cfg.pet_hidden = hidden;
        self.persist_config(&cfg);
    }

    pub fn set_config(&self, new: Config) {
        let mut cfg = self.config.lock().unwrap();
        *cfg = new;
        self.persist_config(&cfg);
    }

    /// Returns the new muted state, persisted to `Config` so it survives relaunch.
    pub fn toggle_mute(&self) -> bool {
        let mut cfg = self.config.lock().unwrap();
        cfg.muted = !cfg.muted;
        self.persist_config(&cfg);
        cfg.muted
    }

    pub fn snooze(&self, until_ms: u64) {
        let mut cfg = self.config.lock().unwrap();
        cfg.snooze_until = until_ms;
        self.persist_config(&cfg);
    }
}

/// Notification title for a status escalation, per source.
fn status_title(source: &str) -> String {
    match source {
        "battery" => "Battery low".into(),
        other => format!("{other} needs attention"),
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
        assert_eq!(r[0].status, "active");
        assert_eq!(r[0].activity.as_deref(), Some("running tests"));
    }

    #[test]
    fn status_cap_keeps_git_board_only() {
        let s = AppState::new();
        // Even if a git upsert *asks* for Alert, the per-source cap forces Info:
        // the face stays Idle and no notification is proposed.
        let (mood, notify) = s.ingest_status("git", "web", Severity::Alert, "3 dirty · 2 ahead", 60_000, 100);
        assert_eq!(mood, Mood::Idle);
        assert!(notify.is_none());
        let r = s.roster(100);
        assert_eq!(r[0].source, "git");
        assert_eq!(r[0].status, "info");
    }

    #[test]
    fn battery_low_escalates_and_notifies_once() {
        let s = AppState::new();
        let (mood, notify) = s.ingest_status("battery", "internal", Severity::Alert, "12% \u{00b7} unplugged", 60_000, 100);
        assert_eq!(mood, Mood::Concerned);
        assert_eq!(notify.expect("battery alert proposes a notification").title, "Battery low");
        // Re-asserting the same Alert on the next poll must NOT re-propose (edge-trigger).
        let (_m, n2) = s.ingest_status("battery", "internal", Severity::Alert, "11% \u{00b7} unplugged", 60_000, 160);
        assert!(n2.is_none());
    }

    #[test]
    fn status_line_is_redacted() {
        let s = AppState::new();
        s.ingest_status("git", "web", Severity::Info, "token sk-ABCDEFGHIJKLMNOP dirty", 60_000, 100);
        assert!(!s.roster(100)[0].activity.as_deref().unwrap().contains("sk-ABCDEFGHIJKLMNOP"));
    }

    #[test]
    fn mute_persists_via_config_and_gates_notify() {
        let s = AppState::new();
        assert!(!s.config_snapshot().muted);
        s.toggle_mute();
        assert!(s.config_snapshot().muted);
        assert!(!s.governor_should_notify("x:beckon", 1_000));
    }

    #[test]
    fn record_prompt_counts_first_per_session_and_dedupes() {
        let s = AppState::new();
        let up = |sid: &str| ev("UserPromptSubmit", serde_json::json!({"session_id": sid, "prompt": "hi"}));
        assert_eq!(s.record_prompt(&up("s1")), None); // count 1 → still level 1
        assert_eq!(s.progress().sessions, 1);
        // Same session again does not re-count.
        assert_eq!(s.record_prompt(&up("s1")), None);
        assert_eq!(s.progress().sessions, 1);
        // A distinct session counts.
        s.record_prompt(&up("s2"));
        assert_eq!(s.progress().sessions, 2);
        // Non-prompt events never count.
        s.record_prompt(&ev("PreToolUse", serde_json::json!({"session_id": "s3"})));
        assert_eq!(s.progress().sessions, 2);
    }

    #[test]
    fn reaction_governor_cooldown_dedupe_priority() {
        let mut g = ReactionGovernor::new();
        assert!(g.allow("beckon", 10_000)); // first ever
        assert!(!g.allow("beckon", 12_000)); // < 4s floor
        assert!(!g.allow("beckon", 40_000)); // same kind within 60s
        assert!(g.allow("failure", 40_000)); // high-priority, different kind, past floor
        assert!(!g.allow("fleet", 50_000)); // ambient within 28s cooldown
        assert!(g.allow("fleet", 80_000)); // ambient past cooldown
    }

    #[test]
    fn react_beckon_and_pet_talks_toggle() {
        let s = AppState::new();
        let e = ev(
            "Notification",
            serde_json::json!({"session_id":"s1","cwd":"/home/u/payments-api","notification_type":"permission_prompt","message":"Allow?"}),
        );
        let r = s.react_to_event(&e, 100).expect("beckon reaction");
        assert_eq!(r.kind, "beckon");
        assert_eq!(r.repo, "payments-api");
        // Quiet the pet → no reactions.
        s.toggle_pet_talks();
        assert!(s.react_to_event(&e, 200).is_none());
    }

    #[test]
    fn react_flow_milestone_at_30_min() {
        let s = AppState::new();
        let work = || ev("PreToolUse", serde_json::json!({"session_id":"s1","cwd":"/r"}));
        // Continuous activity (gaps < 12 min) so one flow reaches 30 min.
        for t in [0u64, 8, 16, 24] {
            assert!(s.react_to_event(&work(), t * 60_000).is_none());
        }
        let r = s.react_to_event(&work(), 30 * 60_000).expect("flow reaction");
        assert_eq!(r.kind, "flow");
        assert_eq!(r.mins, 30);
        assert_eq!(s.longest_flow_min(), 30);
    }

    #[test]
    fn record_prompt_reports_level_up_on_boundary() {
        let s = AppState::new();
        for i in 0..9 {
            let e = ev("UserPromptSubmit", serde_json::json!({"session_id": format!("s{i}")}));
            assert_eq!(s.record_prompt(&e), None); // sessions 1..9 stay level 1
        }
        assert_eq!(s.progress().level, 1);
        // The 10th distinct prompted session crosses into level 2.
        let tenth = ev("UserPromptSubmit", serde_json::json!({"session_id": "s9"}));
        assert_eq!(s.record_prompt(&tenth), Some(2));
        assert_eq!(s.progress().level, 2);
    }
}
