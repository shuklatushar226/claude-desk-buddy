//! In-process pollers that feed the universal board without any network hop —
//! they call `state.ingest_status()` directly (no loopback curl to /status). Each
//! mirrors `spawn_screen_follow`'s shape: a plain `std::thread` with a sleep loop.
//!
//! Both are CAPPED in `state::source_cap`, so they can never turn the pet into a
//! firehose: `git` is board-only (Info — shows on the card, never animates the
//! spark); `battery` may reach `Alert` only when critically low (a sanctioned
//! face-driver). Each respects its `enabled_sources` toggle in `Config`.

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;

use crate::fleet::{basename, Severity};
use crate::mood::Mood;
use crate::state::{AppState, Notify};

const BATTERY_POLL: Duration = Duration::from_secs(60);
const GIT_POLL: Duration = Duration::from_secs(15);
// Latched ttl > poll interval, so a thing stays put between refreshes but a
// watcher that dies (or a repo/session that goes away) lets it expire on its own.
const BATTERY_TTL_MS: u64 = 180_000;
const GIT_TTL_MS: u64 = 45_000;
const LOW_BATTERY_PCT: u32 = 20;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// Shared tail of a watcher tick: reflect the new mood on the spark and, if the
/// upsert proposed a notification, route it through the governor (mute/snooze/
/// cooldown) exactly like the HTTP handlers do.
fn deliver(handle: &AppHandle, state: &AppState, now: u64, mood: Mood, notify: Option<Notify>) {
    let _ = handle.emit("buddy://mood", mood);
    if let Some(n) = notify {
        if state.governor_should_notify(&n.dedupe_key, now) {
            let _ = handle.notification().builder().title(n.title).body(n.body).show();
        }
    }
}

/// Poll the internal battery and latch a "N% · state" status, escalating to Alert
/// (the one sanctioned face-driver) when critically low and unplugged.
pub fn spawn_battery(handle: AppHandle, state: Arc<AppState>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(BATTERY_POLL);
        if !state.source_enabled("battery") {
            continue;
        }
        let Some((pct, charging)) = read_battery() else {
            continue;
        };
        let (sev, line) = if !charging && pct < LOW_BATTERY_PCT {
            (Severity::Alert, format!("{pct}% \u{00b7} unplugged"))
        } else {
            let tag = if charging { "charging" } else { "on battery" };
            (Severity::Info, format!("{pct}% \u{00b7} {tag}"))
        };
        let now = now_ms();
        let (mood, notify) = state.ingest_status("battery", "internal", sev, &line, BATTERY_TTL_MS, now);
        deliver(&handle, &state, now, mood, notify);
    });
}

/// Parse `pmset -g batt` → (percent, is_plugged_in). Returns None if pmset is
/// unavailable or the output has no percentage (e.g. a desktop with no battery).
fn read_battery() -> Option<(u32, bool)> {
    let out = Command::new("pmset").args(["-g", "batt"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let pct = parse_pct(&text)?;
    // The header line reads "Now drawing from 'AC Power'" when plugged in.
    let charging = text.contains("AC Power");
    Some((pct, charging))
}

/// The battery percentage is the run of digits immediately preceding the first '%'.
fn parse_pct(text: &str) -> Option<u32> {
    let idx = text.find('%')?;
    let digits: String = text[..idx].chars().rev().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.chars().rev().collect::<String>().parse().ok()
}

/// Poll the git working tree of each live session's repo and latch a
/// "N dirty · M ahead" (or "clean") status, capped Info (board-only).
pub fn spawn_git(handle: AppHandle, state: Arc<AppState>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(GIT_POLL);
        if !state.source_enabled("git") {
            continue;
        }
        // session_cwds() is already de-duplicated to distinct repos.
        for cwd in state.session_cwds() {
            let Some(line) = git_status(&cwd) else {
                continue; // not a git repo, or git unavailable
            };
            let now = now_ms();
            let (mood, notify) =
                state.ingest_status("git", &basename(&cwd), Severity::Info, &line, GIT_TTL_MS, now);
            deliver(&handle, &state, now, mood, notify);
        }
    });
}

/// "N dirty · M ahead", or "clean". None if `cwd` is not a git work tree. Args go
/// straight to the git binary (no shell), so an unusual `cwd` carries no injection
/// risk. (A pathological repo could make `git status` slow; it runs on this
/// background thread only, so at worst it delays this watcher's next tick.)
fn git_status(cwd: &str) -> Option<String> {
    let st = Command::new("git").args(["-C", cwd, "status", "--porcelain"]).output().ok()?;
    if !st.status.success() {
        return None; // not a repo (or path gone)
    }
    let dirty = String::from_utf8_lossy(&st.stdout).lines().filter(|l| !l.is_empty()).count();
    let ahead = Command::new("git")
        .args(["-C", cwd, "rev-list", "--count", "@{u}..HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u32>().ok())
        .unwrap_or(0);
    if dirty == 0 && ahead == 0 {
        return Some("clean".into());
    }
    let mut parts = Vec::new();
    if dirty > 0 {
        parts.push(format!("{dirty} dirty"));
    }
    if ahead > 0 {
        parts.push(format!("{ahead} ahead"));
    }
    Some(parts.join(" \u{00b7} "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_percent_from_pmset_output() {
        let s = " -InternalBattery-0 (id=1234)\t87%; discharging; 3:21 remaining present: true";
        assert_eq!(parse_pct(s), Some(87));
    }

    #[test]
    fn parses_full_charge_and_no_battery() {
        assert_eq!(parse_pct("100%; charged; 0:00 remaining"), Some(100));
        assert_eq!(parse_pct("Now drawing from 'AC Power'\nno batteries"), None);
    }
}
