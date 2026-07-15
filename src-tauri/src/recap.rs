//! Daily dev recap — a private, local end-of-day summary the pet offers and the
//! panel shows. Combines Claude Code usage (from `usage::read_usage`) with git
//! commits made today across the repos the fleet is touching, plus the longest flow.

use std::collections::HashSet;
use std::process::Command;
use std::sync::Arc;

use serde::Serialize;

use crate::state::AppState;
use crate::usage::{self, Usage};

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Recap {
    pub date: String,
    pub sessions: u64,
    pub messages: u64,
    pub tools: u64,
    pub tokens: u64,
    pub commits: u32,
    pub repos: Vec<String>,
    pub flow_min: u32,
    pub summary: String,
}

fn commits_today(cwd: &str) -> u32 {
    Command::new("git")
        .args(["-C", cwd, "log", "--since=midnight", "--oneline"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.is_empty()).count() as u32)
        .unwrap_or(0)
}

fn plural(n: u64, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn summarize(u: &Usage, commits: u32, repos: usize, flow_min: u32) -> String {
    if u.sessions == 0 && u.messages == 0 {
        return "No Claude activity logged yet today.".into();
    }
    let lead = if u.sessions >= 10 {
        "Big day"
    } else if u.sessions >= 4 {
        "Solid day"
    } else {
        "Steady day"
    };
    let mut parts = vec![plural(u.sessions, "session")];
    if repos > 0 {
        parts.push(plural(repos as u64, "repo"));
    }
    if commits > 0 {
        parts.push(plural(commits as u64, "commit"));
    }
    if flow_min >= 15 {
        parts.push(format!("{flow_min}-min flow"));
    }
    format!("{lead} — {}.", parts.join(", "))
}

fn build_recap(cwds: Vec<String>, flow_min: u32) -> Recap {
    let u = usage::read_usage();
    let mut commits = 0u32;
    let mut repos = Vec::new();
    let mut seen = HashSet::new();
    for cwd in cwds {
        if cwd.is_empty() {
            continue;
        }
        let base = crate::fleet::basename(&cwd);
        if seen.insert(base.clone()) {
            repos.push(base);
        }
        commits += commits_today(&cwd);
    }
    let summary = summarize(&u, commits, repos.len(), flow_min);
    Recap {
        date: u.today_date,
        sessions: u.sessions,
        messages: u.messages,
        tools: u.tools,
        tokens: u.tokens,
        commits,
        repos,
        flow_min,
        summary,
    }
}

#[tauri::command]
pub async fn get_recap(state: tauri::State<'_, Arc<AppState>>) -> Result<Recap, String> {
    // Extract everything owned before the blocking git work — don't hold State across await.
    let cwds = state.session_cwds();
    let flow_min = state.longest_flow_min();
    Ok(tauri::async_runtime::spawn_blocking(move || build_recap(cwds, flow_min))
        .await
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage_with(sessions: u64, messages: u64) -> Usage {
        Usage { sessions, messages, ..Default::default() }
    }

    #[test]
    fn plural_pluralizes() {
        assert_eq!(plural(1, "repo"), "1 repo");
        assert_eq!(plural(3, "repo"), "3 repos");
    }

    #[test]
    fn summarize_reads_naturally() {
        let s = summarize(&usage_with(8, 100), 2, 3, 95);
        assert!(s.starts_with("Solid day"), "{s}");
        assert!(s.contains("8 sessions") && s.contains("3 repos") && s.contains("2 commits") && s.contains("95-min flow"), "{s}");
        assert!(summarize(&usage_with(12, 200), 0, 1, 0).starts_with("Big day"));
        assert!(summarize(&usage_with(2, 10), 0, 1, 0).starts_with("Steady day"));
        assert!(summarize(&Usage::default(), 0, 0, 0).contains("No Claude activity"));
    }
}
