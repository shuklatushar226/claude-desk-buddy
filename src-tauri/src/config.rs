//! Persisted user/app settings — the buddy's first real config store. Lives in
//! `app_config_dir()/config.json`, beside the legacy `position.json` (which still
//! holds only the window offset). This is what makes Mute/Snooze survive a
//! relaunch (they used to live in memory on the Governor and reset every launch)
//! and what will later carry the character/name/accent for non-dev users.
//!
//! Forward-compatible by construction: every field is `#[serde(default)]`, so a
//! `config.json` written by an older build (missing newer keys) loads cleanly with
//! defaults filled in — that IS the migration. `schema_version` is normalized to
//! the current version on load so a future breaking change has a hook to branch on.

use std::path::Path;

use serde::{Deserialize, Serialize};

const SCHEMA_VERSION: u32 = 1;
const CONFIG_FILE: &str = "config.json";

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}
fn default_true() -> bool {
    true
}
fn default_character() -> String {
    "spark".into()
}
fn default_pet_name() -> String {
    "Spark".into()
}
fn default_accent() -> String {
    // The spark's default burst color (see styles.css #burst).
    "#d97757".into()
}
fn default_sources() -> Vec<String> {
    vec!["claude".into(), "git".into(), "battery".into()]
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Config {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default = "default_character")]
    pub character_id: String,
    #[serde(default = "default_pet_name")]
    pub pet_name: String,
    #[serde(default = "default_accent")]
    pub accent: String,
    /// Notifications muted entirely (tray "Mute"). Persisted so it survives relaunch.
    #[serde(default)]
    pub muted: bool,
    /// Epoch-ms until which notifications are snoozed (tray "Snooze 30 min").
    #[serde(default)]
    pub snooze_until: u64,
    #[serde(default)]
    pub onboarding_completed: bool,
    /// Pet window hidden off-screen (app keeps running). Persisted so it survives relaunch.
    #[serde(default)]
    pub pet_hidden: bool,
    /// Whether the pet emits reaction speech bubbles. Default on.
    #[serde(default = "default_true")]
    pub pet_talks: bool,
    /// Whether the pet autonomously wanders around the screen. Default on. (Dragging
    /// and screen-follow are always on regardless.)
    #[serde(default = "default_true")]
    pub pet_movable: bool,
    /// BYOK AI unlock — a Phase 2 concern; hard-defaulted off here.
    #[serde(default)]
    pub ai_enabled: bool,
    /// Lifetime count of Claude sessions that ran ≥1 prompt — the leveling game's
    /// XP. `level = game::level_for(this)`. Only ever increases.
    #[serde(default)]
    pub lifetime_prompt_sessions: u64,
    /// Which universal sources may feed the board (identity guard is separate: even
    /// an enabled source is capped in `state::source_cap`).
    #[serde(default = "default_sources")]
    pub enabled_sources: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            character_id: default_character(),
            pet_name: default_pet_name(),
            accent: default_accent(),
            muted: false,
            snooze_until: 0,
            onboarding_completed: false,
            pet_hidden: false,
            pet_talks: true,
            pet_movable: true,
            ai_enabled: false,
            lifetime_prompt_sessions: 0,
            enabled_sources: default_sources(),
        }
    }
}

impl Config {
    /// Load `config.json` from `dir`, falling back to defaults if it's missing or
    /// unparseable (never panics — a corrupt config must not brick the app). The
    /// schema version is normalized so future migrations have a place to branch.
    pub fn load(dir: &Path) -> Self {
        let mut cfg = match std::fs::read_to_string(dir.join(CONFIG_FILE)) {
            Ok(raw) => serde_json::from_str::<Config>(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        };
        cfg.schema_version = SCHEMA_VERSION;
        cfg
    }

    /// Atomically-ish persist to `config.json` (best-effort: a failed write must
    /// not crash a notification toggle). Creates the dir if needed.
    pub fn save(&self, dir: &Path) {
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        if let Ok(raw) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(dir.join(CONFIG_FILE), raw);
        }
    }

    pub fn source_enabled(&self, source: &str) -> bool {
        self.enabled_sources.iter().any(|s| s == source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A throwaway unique dir under the OS temp root (no Date/rand available in
    // this env, so key the name off the test's own const).
    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("buddy-cfg-test-{tag}"));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn defaults_are_sane() {
        let c = Config::default();
        assert_eq!(c.character_id, "spark");
        assert!(c.pet_movable);
        assert!(!c.ai_enabled);
        assert!(c.source_enabled("git"));
        assert!(c.source_enabled("battery"));
        assert!(!c.source_enabled("weather"));
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tmp("roundtrip");
        let mut c = Config::default();
        c.muted = true;
        c.snooze_until = 42;
        c.pet_name = "Nova".into();
        c.save(&dir);
        let back = Config::load(&dir);
        assert_eq!(back, c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_yields_defaults() {
        let dir = tmp("missing");
        assert_eq!(Config::load(&dir), Config::default());
    }

    #[test]
    fn partial_json_migrates_with_defaults() {
        let dir = tmp("partial");
        std::fs::create_dir_all(&dir).unwrap();
        // An "old" config with only muted set — every newer field must default in.
        std::fs::write(dir.join(CONFIG_FILE), r#"{"muted":true}"#).unwrap();
        let c = Config::load(&dir);
        assert!(c.muted);
        assert_eq!(c.schema_version, SCHEMA_VERSION);
        assert_eq!(c.character_id, "spark");
        assert!(c.source_enabled("git"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
