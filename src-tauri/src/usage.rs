//! Claude Code usage status for the panel. Reads `~/.claude/stats-cache.json` —
//! the aggregates Claude Code itself computes — so we show real numbers without
//! scraping transcripts: today's sessions / messages / tool calls, a 7-day token
//! trend, and the top model. (The plan-quota % that `/usage` shows is fetched from
//! Anthropic's servers, not stored locally, so it is intentionally not included.)

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Usage {
    /// `lastComputedDate` from the cache — the numbers are as-of this date.
    pub as_of: String,
    /// The most recent day present in the cache.
    pub today_date: String,
    pub sessions: u64,
    pub messages: u64,
    pub tools: u64,
    pub tokens: u64,
    pub week_sessions: u64,
    pub week_messages: u64,
    pub week_tokens: u64,
    /// Last (up to) 7 days of total tokens, oldest → newest, for a sparkline.
    pub spark: Vec<u64>,
    /// Raw model id with the most tokens on the latest day (frontend prettifies).
    pub top_model: String,
    /// True when the cache hasn't been recomputed today (numbers may lag).
    pub stale: bool,
}

fn stats_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude").join("stats-cache.json"))
}

pub fn read_usage() -> Usage {
    let Some(path) = stats_path() else {
        return Usage::default();
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Usage::default();
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(v) => parse_usage(&v),
        Err(_) => Usage::default(),
    }
}

/// Pure parse of the stats-cache JSON — unit-tested against a fixture.
fn parse_usage(v: &Value) -> Usage {
    let mut u = Usage::default();
    u.as_of = v.get("lastComputedDate").and_then(|x| x.as_str()).unwrap_or("").to_string();

    // date -> (messages, sessions, tools)
    let mut act: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
    if let Some(arr) = v.get("dailyActivity").and_then(|x| x.as_array()) {
        for d in arr {
            let date = d.get("date").and_then(|x| x.as_str()).unwrap_or("");
            if date.is_empty() {
                continue;
            }
            act.insert(
                date.to_string(),
                (
                    d.get("messageCount").and_then(|x| x.as_u64()).unwrap_or(0),
                    d.get("sessionCount").and_then(|x| x.as_u64()).unwrap_or(0),
                    d.get("toolCallCount").and_then(|x| x.as_u64()).unwrap_or(0),
                ),
            );
        }
    }

    // date -> (total tokens, top model)
    let mut toks: BTreeMap<String, u64> = BTreeMap::new();
    let mut top: BTreeMap<String, String> = BTreeMap::new();
    if let Some(arr) = v.get("dailyModelTokens").and_then(|x| x.as_array()) {
        for d in arr {
            let date = d.get("date").and_then(|x| x.as_str()).unwrap_or("");
            if date.is_empty() {
                continue;
            }
            let mut sum = 0u64;
            let mut best = ("", 0u64);
            if let Some(m) = d.get("tokensByModel").and_then(|x| x.as_object()) {
                for (model, t) in m {
                    let t = t.as_u64().unwrap_or(0);
                    sum += t;
                    if t > best.1 {
                        best = (model.as_str(), t);
                    }
                }
            }
            toks.insert(date.to_string(), sum);
            top.insert(date.to_string(), best.0.to_string());
        }
    }

    // All dates present, ascending; the latest is "today".
    let mut dates: Vec<String> = act.keys().chain(toks.keys()).cloned().collect();
    dates.sort();
    dates.dedup();
    let Some(latest) = dates.last().cloned() else {
        return u;
    };
    u.today_date = latest.clone();
    u.stale = !u.as_of.is_empty() && u.as_of != latest;
    if let Some((m, s, t)) = act.get(&latest) {
        u.messages = *m;
        u.sessions = *s;
        u.tools = *t;
    }
    u.tokens = toks.get(&latest).copied().unwrap_or(0);
    u.top_model = top.get(&latest).cloned().unwrap_or_default();

    for d in dates.iter().rev().take(7).rev() {
        if let Some((m, s, _)) = act.get(d) {
            u.week_messages += *m;
            u.week_sessions += *s;
        }
        let t = toks.get(d).copied().unwrap_or(0);
        u.week_tokens += t;
        u.spark.push(t);
    }
    u
}

/// Read usage off the UI thread (small file, but keep the pattern consistent).
#[tauri::command]
pub async fn get_usage() -> Usage {
    tauri::async_runtime::spawn_blocking(read_usage).await.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        serde_json::json!({
            "lastComputedDate": "2026-07-15",
            "dailyActivity": [
                {"date":"2026-07-13","messageCount":100,"sessionCount":4,"toolCallCount":50},
                {"date":"2026-07-14","messageCount":200,"sessionCount":6,"toolCallCount":120},
                {"date":"2026-07-15","messageCount":300,"sessionCount":8,"toolCallCount":210}
            ],
            "dailyModelTokens": [
                {"date":"2026-07-13","tokensByModel":{"claude-opus-4-8":1000,"claude-sonnet-5":500}},
                {"date":"2026-07-14","tokensByModel":{"claude-opus-4-8":3000}},
                {"date":"2026-07-15","tokensByModel":{"claude-opus-4-8":8000,"claude-sonnet-5":2000}}
            ]
        })
    }

    #[test]
    fn parses_today_and_week() {
        let u = parse_usage(&fixture());
        assert_eq!(u.today_date, "2026-07-15");
        assert!(!u.stale);
        assert_eq!(u.sessions, 8);
        assert_eq!(u.messages, 300);
        assert_eq!(u.tools, 210);
        assert_eq!(u.tokens, 10000); // 8000 + 2000
        assert_eq!(u.top_model, "claude-opus-4-8");
        assert_eq!(u.week_messages, 600);
        assert_eq!(u.week_sessions, 18);
        assert_eq!(u.week_tokens, 14500);
        assert_eq!(u.spark, vec![1500, 3000, 10000]);
    }

    #[test]
    fn detects_stale_and_handles_missing() {
        let mut f = fixture();
        f["lastComputedDate"] = Value::from("2026-07-10"); // older than latest day
        assert!(parse_usage(&f).stale);
        assert_eq!(parse_usage(&serde_json::json!({})), Usage::default());
    }
}
