//! The leveling game. Progress is driven by real usage: every Claude Code session
//! that runs at least one prompt is one unit of XP (counted in `state::record_prompt`).
//! The curve is FRONT-LOADED — early levels take a handful of sessions, ramping to
//! ~100/level near the top — so the first character unlocks land within days while a
//! long prestige tail remains. Pure and deterministic, so it's fully unit-tested.

use serde::Serialize;

/// Total levels in the game.
pub const MAX_LEVEL: u32 = 100;

/// Cumulative prompted-sessions needed to *reach* `level`. Level 1 starts at 0.
/// `threshold(L) = round(0.5·(L-1)² + 9.5·(L-1))` → L2 at 10, L3 at 21, L11 at 145,
/// L100 at ~5,841; per-level cost rises from ~10 early to ~107 at the top.
pub fn threshold(level: u32) -> u64 {
    if level <= 1 {
        return 0;
    }
    let x = (level - 1) as f64;
    (0.5 * x * x + 9.5 * x).round() as u64
}

/// The level a lifetime session count maps to — the highest L whose threshold is
/// met — capped at `MAX_LEVEL`. Exact integer comparison (no float boundary bugs);
/// at most 100 cheap iterations, and only called on a level-up or a panel open.
pub fn level_for(sessions: u64) -> u32 {
    let mut level = 1;
    while level < MAX_LEVEL && threshold(level + 1) <= sessions {
        level += 1;
    }
    level
}

/// If advancing from `before` to `after` sessions crossed into a new level, the new
/// level; otherwise None. (One session never spans two levels — thresholds are ≥10
/// apart even at the fast early end — so at most one level-up per increment.)
pub fn level_up(before: u64, after: u64) -> Option<u32> {
    let now = level_for(after);
    if now > level_for(before) {
        Some(now)
    } else {
        None
    }
}

/// A snapshot for the frontend: current level plus how far into it / how far to the
/// next. `span`/`to_next` are 0 at the max level.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Progress {
    pub level: u32,
    pub sessions: u64,
    pub into_level: u64,
    pub span: u64,
    pub to_next: u64,
    pub maxed: bool,
}

impl Progress {
    pub fn for_sessions(sessions: u64) -> Self {
        let level = level_for(sessions);
        let maxed = level >= MAX_LEVEL;
        let base = threshold(level);
        let next = if maxed { base } else { threshold(level + 1) };
        let into_level = sessions.saturating_sub(base);
        let span = next.saturating_sub(base);
        Progress {
            level,
            sessions,
            into_level,
            span,
            to_next: span.saturating_sub(into_level),
            maxed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_are_front_loaded_and_monotonic() {
        assert_eq!(threshold(1), 0);
        assert_eq!(threshold(2), 10);
        assert_eq!(threshold(3), 21);
        assert_eq!(threshold(11), 145);
        assert_eq!(threshold(100), 5841);
        // Strictly increasing across the whole ladder.
        for l in 1..MAX_LEVEL {
            assert!(threshold(l + 1) > threshold(l), "not increasing at {l}");
        }
    }

    #[test]
    fn level_for_maps_sessions_and_caps() {
        assert_eq!(level_for(0), 1);
        assert_eq!(level_for(9), 1);
        assert_eq!(level_for(10), 2);
        assert_eq!(level_for(20), 2);
        assert_eq!(level_for(21), 3);
        assert_eq!(level_for(threshold(100)), 100);
        assert_eq!(level_for(1_000_000), 100); // capped
    }

    #[test]
    fn level_up_only_on_boundary_crossing() {
        assert_eq!(level_up(9, 10), Some(2));
        assert_eq!(level_up(10, 11), None);
        assert_eq!(level_up(20, 21), Some(3));
        assert_eq!(level_up(0, 1), None); // still level 1
        assert_eq!(level_up(threshold(100) - 1, threshold(100)), Some(100));
    }

    #[test]
    fn progress_reports_into_and_to_next() {
        let p = Progress::for_sessions(10); // exactly level 2
        assert_eq!(p.level, 2);
        assert_eq!(p.into_level, 0);
        assert_eq!(p.span, threshold(3) - threshold(2)); // 11
        assert_eq!(p.to_next, 11);
        assert!(!p.maxed);

        let p2 = Progress::for_sessions(15); // level 2, 5 into it
        assert_eq!(p2.level, 2);
        assert_eq!(p2.into_level, 5);
        assert_eq!(p2.to_next, 6);

        let maxed = Progress::for_sessions(999_999);
        assert_eq!(maxed.level, 100);
        assert!(maxed.maxed);
        assert_eq!(maxed.to_next, 0);
        assert_eq!(maxed.span, 0);
    }
}
