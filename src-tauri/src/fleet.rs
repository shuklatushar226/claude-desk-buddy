//! Per-session fleet state: the spark reflects the WORST unresolved state across
//! every Claude Code session/agent. Pure and deterministic — `now_ms` is always
//! injected, never read from the clock — so it is fully unit-tested.

use std::collections::HashMap;

use serde::Serialize;

use crate::mood::Mood;

/// A session decays from a transient status back to Idle after this long with no
/// events; an Idle session past `SLEEP_MS` is evicted and contributes to Sleeping.
const COOLDOWN_MS: u64 = 8_000;
const SLEEP_MS: u64 = 120_000;
/// Backstop for a dropped fail-open hook: a Beckoning/Failed session with no
/// further events for this long is auto-cleared so the spark never lies forever.
const STUCK_TTL_MS: u64 = 600_000; // 10 min

/// Terminal identity captured by the hook wrapper, used to raise the exact pane.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TermInfo {
    pub iterm: String,
    pub tmux: String,
    pub tty: String,
}

impl TermInfo {
    pub fn is_empty(&self) -> bool {
        self.iterm.is_empty() && self.tmux.is_empty() && self.tty.is_empty()
    }
}

/// What an incoming event means for a session, derived (in `state::ingest`) from
/// the hook `type` + `notification_type`. Kept as a primitive enum so the fleet
/// logic contains no JSON parsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// An agent needs the user right now (permission/input prompt).
    Beckon,
    /// A tool or the turn failed hard (PostToolUseFailure / StopFailure).
    Failure,
    /// The agent is actively working (a tool call, a prompt, session start).
    Working,
    /// The turn/subagent finished cleanly (Stop / SubagentStop).
    Done,
    /// The session ended entirely (SessionEnd) — remove it.
    Ended,
    /// Anything else — just liveness; keep current status.
    Neutral,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionStatus {
    Working,
    Beckoning,
    Failed,
    Done,
    Idle,
}

#[derive(Clone, Debug)]
struct Session {
    status: SessionStatus,
    cwd: String,
    term: TermInfo,
    pending: Option<String>,
    error: Option<String>,
    /// Synthesized "doing X" line (from the latest tool event); None until a tool runs.
    activity: Option<String>,
    #[allow(dead_code)] // reserved for session-age on the hero (follow-on)
    first_ms: u64,
    last_ms: u64,
}

/// The primitives `state::ingest` extracts from an event and hands to the fleet
/// (the `EventKind` is passed to `apply` separately).
#[derive(Clone, Debug, Default)]
pub struct FleetEvent {
    pub cwd: String,
    pub term: TermInfo,
    pub pending: Option<String>,
    pub error: Option<String>,
    /// Present only when the event carried a tool (so a tool-less Working event
    /// preserves the prior activity line instead of blanking it).
    pub activity: Option<String>,
}

/// A per-session row for the activity card (worst-first roster). Serializable
/// straight to the frontend; question/error are already redacted upstream.
#[derive(Clone, Debug, Serialize)]
pub struct SessionCard {
    pub key: String,
    pub repo: String,
    pub status: &'static str,
    pub activity: Option<String>,
    pub pending: Option<String>,
    pub error: Option<String>,
    pub age_ms: u64,
}

pub struct Fleet {
    sessions: HashMap<String, Session>,
}

/// A session that is currently asking for the user (worst-first target for beeline).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BeckonTarget {
    pub key: String,
    pub cwd: String,
    pub term: TermInfo,
    pub pending: Option<String>,
}

impl Fleet {
    pub fn new() -> Self {
        Self { sessions: HashMap::new() }
    }

    /// Apply an event to a session and return the new aggregate mood.
    pub fn apply(&mut self, key: String, kind: EventKind, ev: FleetEvent, now_ms: u64) -> Mood {
        if kind == EventKind::Ended {
            self.sessions.remove(&key);
            return self.fold(now_ms);
        }
        let s = self.sessions.entry(key).or_insert_with(|| Session {
            status: SessionStatus::Idle,
            cwd: String::new(),
            term: TermInfo::default(),
            pending: None,
            error: None,
            activity: None,
            first_ms: now_ms,
            last_ms: now_ms,
        });
        s.last_ms = now_ms;
        if !ev.cwd.is_empty() {
            s.cwd = ev.cwd;
        }
        if !ev.term.is_empty() {
            s.term = ev.term;
        }
        match kind {
            EventKind::Beckon => {
                s.status = SessionStatus::Beckoning;
                s.pending = ev.pending;
            }
            EventKind::Failure => {
                s.status = SessionStatus::Failed;
                s.error = ev.error;
            }
            EventKind::Working => {
                // The agent proceeded — any prior block/failure is resolved.
                s.status = SessionStatus::Working;
                s.pending = None;
                s.error = None;
                // Only update the activity line when this event carried a tool;
                // a tool-less Working event (UserPromptSubmit/SessionStart/
                // SubagentStart) must NOT blank the last real line.
                if ev.activity.is_some() {
                    s.activity = ev.activity;
                }
            }
            EventKind::Done => {
                s.status = SessionStatus::Done;
                s.pending = None;
            }
            EventKind::Neutral => { /* liveness only */ }
            EventKind::Ended => unreachable!(),
        }
        self.fold(now_ms)
    }

    /// Advance time with no new event: decay transient statuses, auto-clear stuck
    /// (phantom) beckons/failures, and evict long-idle sessions.
    pub fn tick(&mut self, now_ms: u64) -> Mood {
        self.sessions.retain(|_, s| {
            let age = now_ms.saturating_sub(s.last_ms);
            match s.status {
                SessionStatus::Working | SessionStatus::Done if age >= COOLDOWN_MS => {
                    s.status = SessionStatus::Idle;
                }
                SessionStatus::Beckoning | SessionStatus::Failed if age >= STUCK_TTL_MS => {
                    // Dropped "unblock"/recovery hook — clear the phantom state.
                    s.status = SessionStatus::Idle;
                    s.pending = None;
                    s.error = None;
                }
                _ => {}
            }
            // Evict fully-idle sessions once they've slept, to bound the map.
            !(s.status == SessionStatus::Idle && age >= SLEEP_MS)
        });
        self.fold(now_ms)
    }

    /// The user acknowledged a beckon (clicked / beelined): it's no longer asking.
    /// Refreshes the liveness clock so a same-instant `tick` shows Focused rather
    /// than decaying/evicting the just-acknowledged session.
    pub fn ack(&mut self, key: &str, now_ms: u64) {
        if let Some(s) = self.sessions.get_mut(key) {
            if s.status == SessionStatus::Beckoning {
                s.status = SessionStatus::Working;
                s.pending = None;
                s.last_ms = now_ms;
            }
        }
    }

    /// The longest-waiting beckoning session — the target for a click-to-beeline.
    pub fn worst_beckon(&self) -> Option<BeckonTarget> {
        self.sessions
            .iter()
            .filter(|(_, s)| s.status == SessionStatus::Beckoning)
            .min_by_key(|(_, s)| s.last_ms)
            .map(|(k, s)| BeckonTarget {
                key: k.clone(),
                cwd: s.cwd.clone(),
                term: s.term.clone(),
                pending: s.pending.clone(),
            })
    }

    // Used by tests; kept for the deferred roster ("Go →" by explicit session).
    #[allow(dead_code)]
    pub fn term_for(&self, key: &str) -> Option<TermInfo> {
        self.sessions.get(key).map(|s| s.term.clone())
    }

    /// The beeline target for any session (per-row "Go →"), not just the worst beckon.
    pub fn target_for(&self, key: &str) -> Option<BeckonTarget> {
        self.sessions.get(key).map(|s| BeckonTarget {
            key: key.to_string(),
            cwd: s.cwd.clone(),
            term: s.term.clone(),
            pending: s.pending.clone(),
        })
    }

    /// The whole fleet as worst-first card rows (status tier, then longest-waiting).
    pub fn roster(&self, now_ms: u64) -> Vec<SessionCard> {
        let mut rows: Vec<SessionCard> = self
            .sessions
            .iter()
            .map(|(k, s)| SessionCard {
                key: k.clone(),
                repo: basename(&s.cwd),
                status: status_str(s.status),
                activity: s.activity.clone(),
                pending: s.pending.clone(),
                error: s.error.clone(),
                age_ms: now_ms.saturating_sub(s.last_ms),
            })
            .collect();
        // Tier ascending (beckon first); within a tier, longest-waiting first.
        rows.sort_by(|a, b| tier(a.status).cmp(&tier(b.status)).then(b.age_ms.cmp(&a.age_ms)));
        rows
    }

    // Used by tests; kept for deferred notification coalescing ("N agents waiting").
    #[allow(dead_code)]
    pub fn beckon_count(&self) -> usize {
        self.sessions.values().filter(|s| s.status == SessionStatus::Beckoning).count()
    }

    /// Worst-first fold across the whole fleet. Scans ALL sessions before
    /// deciding, so a beckon always wins over a failure regardless of map order.
    fn fold(&self, now_ms: u64) -> Mood {
        let mut any_beckon = false;
        let mut any_failed = false;
        let mut any_working = false;
        let mut any_done = false;
        let mut newest_idle = 0u64;
        let mut has_session = false;
        for s in self.sessions.values() {
            has_session = true;
            match s.status {
                SessionStatus::Beckoning => any_beckon = true,
                SessionStatus::Failed => any_failed = true,
                SessionStatus::Working => any_working = true,
                SessionStatus::Done => any_done = true,
                SessionStatus::Idle => newest_idle = newest_idle.max(s.last_ms),
            }
        }
        if any_beckon {
            Mood::Beckon
        } else if any_failed {
            Mood::Concerned
        } else if any_working {
            Mood::Focused
        } else if any_done {
            Mood::Happy
        } else if !has_session {
            Mood::Sleeping
        } else if now_ms.saturating_sub(newest_idle) >= SLEEP_MS {
            Mood::Sleeping
        } else {
            Mood::Idle
        }
    }
}

fn status_str(s: SessionStatus) -> &'static str {
    match s {
        SessionStatus::Beckoning => "beckon",
        SessionStatus::Failed => "failed",
        SessionStatus::Working => "working",
        SessionStatus::Done => "done",
        SessionStatus::Idle => "idle",
    }
}

fn tier(status: &str) -> u8 {
    match status {
        "beckon" => 0,
        "failed" => 1,
        "working" => 2,
        "done" => 3,
        _ => 4,
    }
}

/// Last path segment — repo name from a cwd, filename from a path. Empty in → "".
pub(crate) fn basename(p: &str) -> String {
    p.trim_end_matches('/').rsplit('/').next().unwrap_or(p).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beckon(cwd: &str, q: &str) -> (EventKind, FleetEvent) {
        (
            EventKind::Beckon,
            FleetEvent { cwd: cwd.into(), pending: Some(q.into()), ..Default::default() },
        )
    }
    fn working() -> (EventKind, FleetEvent) {
        (EventKind::Working, FleetEvent::default())
    }
    fn failure(e: &str) -> (EventKind, FleetEvent) {
        (EventKind::Failure, FleetEvent { error: Some(e.into()), ..Default::default() })
    }

    #[test]
    fn worst_first_beckon_beats_working() {
        let mut f = Fleet::new();
        let (k, e) = working();
        f.apply("a".into(), k, e, 100);
        let (k, e) = beckon("/repo", "Allow?");
        assert_eq!(f.apply("b".into(), k, e, 200), Mood::Beckon);
    }

    #[test]
    fn ack_drops_beckon_to_working() {
        let mut f = Fleet::new();
        let (k, e) = beckon("/r", "q");
        assert_eq!(f.apply("s".into(), k, e, 100), Mood::Beckon);
        f.ack("s", 100);
        assert_eq!(f.tick(100), Mood::Focused);
    }

    #[test]
    fn working_clears_failure() {
        let mut f = Fleet::new();
        let (k, e) = failure("rate_limit");
        assert_eq!(f.apply("s".into(), k, e, 100), Mood::Concerned);
        let (k, e) = working();
        assert_eq!(f.apply("s".into(), k, e, 200), Mood::Focused);
    }

    #[test]
    fn stuck_beckon_auto_clears_after_ttl() {
        let mut f = Fleet::new();
        let (k, e) = beckon("/r", "q");
        f.apply("s".into(), k, e, 1_000);
        assert_eq!(f.tick(1_000 + STUCK_TTL_MS - 1), Mood::Beckon);
        // At the TTL the phantom beckon clears; since it's been silent far longer
        // than the sleep threshold, the session is evicted → Sleeping.
        assert_eq!(f.tick(1_000 + STUCK_TTL_MS), Mood::Sleeping);
        assert!(f.worst_beckon().is_none());
    }

    #[test]
    fn done_shows_happy_then_decays_to_idle() {
        let mut f = Fleet::new();
        f.apply("s".into(), EventKind::Done, FleetEvent::default(), 1_000);
        assert_eq!(f.tick(1_000 + COOLDOWN_MS - 1), Mood::Happy);
        assert_eq!(f.tick(1_000 + COOLDOWN_MS), Mood::Idle);
    }

    #[test]
    fn empty_fleet_sleeps_and_idle_decays_to_sleep() {
        let mut f = Fleet::new();
        assert_eq!(f.tick(0), Mood::Sleeping);
        f.apply("s".into(), EventKind::Working, FleetEvent::default(), 1_000);
        // Working -> Idle after cooldown, then Idle -> Sleeping (and eviction) after SLEEP_MS.
        assert_eq!(f.tick(1_000 + SLEEP_MS), Mood::Sleeping);
    }

    #[test]
    fn subagents_keyed_separately() {
        let mut f = Fleet::new();
        let (k, e) = working();
        f.apply("s1".into(), k, e, 100);
        let (k, e) = beckon("/r", "q");
        // A subagent of s1 blocks — keyed distinctly so it doesn't overwrite the parent.
        assert_eq!(f.apply("s1:agentX".into(), k, e, 200), Mood::Beckon);
        assert_eq!(f.beckon_count(), 1);
        assert_eq!(f.worst_beckon().unwrap().key, "s1:agentX");
    }

    #[test]
    fn ended_removes_session() {
        let mut f = Fleet::new();
        f.apply("s".into(), EventKind::Working, FleetEvent::default(), 100);
        assert_eq!(f.apply("s".into(), EventKind::Ended, FleetEvent::default(), 200), Mood::Sleeping);
    }

    #[test]
    fn worst_beckon_is_longest_waiting_and_carries_term() {
        let mut f = Fleet::new();
        let term = TermInfo { iterm: "abc".into(), ..Default::default() };
        f.apply(
            "old".into(),
            EventKind::Beckon,
            FleetEvent { cwd: "/r1".into(), term: term.clone(), pending: Some("q1".into()), ..Default::default() },
            100,
        );
        f.apply(
            "new".into(),
            EventKind::Beckon,
            FleetEvent { cwd: "/r2".into(), pending: Some("q2".into()), ..Default::default() },
            200,
        );
        let t = f.worst_beckon().unwrap();
        assert_eq!(t.key, "old");
        assert_eq!(t.term.iterm, "abc");
        assert_eq!(f.term_for("old").unwrap(), term);
    }

    #[test]
    fn roster_is_worst_first_with_activity_and_repo() {
        let mut f = Fleet::new();
        f.apply("sA".into(), EventKind::Working, FleetEvent { cwd: "/home/u/web".into(), activity: Some("editing checkout.tsx".into()), ..Default::default() }, 100);
        f.apply("sC".into(), EventKind::Failure, FleetEvent { cwd: "/home/u/auth-svc".into(), error: Some("build failed".into()), ..Default::default() }, 90);
        f.apply("sB".into(), EventKind::Beckon, FleetEvent { cwd: "/home/u/payments-api".into(), pending: Some("Allow Bash?".into()), ..Default::default() }, 80);
        let r = f.roster(200);
        assert_eq!(r[0].status, "beckon");
        assert_eq!(r[0].repo, "payments-api");
        assert_eq!(r[1].status, "failed");
        assert_eq!(r[2].status, "working");
        assert_eq!(r[2].activity.as_deref(), Some("editing checkout.tsx"));
    }

    #[test]
    fn tool_less_working_preserves_activity() {
        let mut f = Fleet::new();
        f.apply("s".into(), EventKind::Working, FleetEvent { activity: Some("running tests".into()), ..Default::default() }, 100);
        // A tool-less Working event (e.g. SubagentStart) must NOT blank the line.
        f.apply("s".into(), EventKind::Working, FleetEvent::default(), 200);
        assert_eq!(f.roster(200)[0].activity.as_deref(), Some("running tests"));
    }

    #[test]
    fn target_for_any_session() {
        let mut f = Fleet::new();
        f.apply("s".into(), EventKind::Working, FleetEvent { cwd: "/r".into(), term: TermInfo { tmux: "%2".into(), ..Default::default() }, ..Default::default() }, 100);
        let t = f.target_for("s").unwrap();
        assert_eq!(t.cwd, "/r");
        assert_eq!(t.term.tmux, "%2");
        assert!(f.target_for("nope").is_none());
    }
}
