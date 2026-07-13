use serde::Serialize;

const COOLDOWN_MS: u64 = 8_000;
const SLEEP_MS: u64 = 120_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mood {
    Idle,
    Focused,
    Happy,
    Concerned,
    Sleeping,
}

pub struct MoodEngine {
    mood: Mood,
    last_event_ms: u64,
}

impl MoodEngine {
    pub fn new(now_ms: u64) -> Self {
        Self { mood: Mood::Idle, last_event_ms: now_ms }
    }

    // Getter used in tests; kept for future frontend mood-sync.
    #[allow(dead_code)]
    pub fn mood(&self) -> Mood {
        self.mood
    }

    /// Apply an incoming event. Known types set a mood; unknown types keep the
    /// current mood but still count as activity (so the pet wakes / stays awake).
    pub fn apply(&mut self, event_type: &str, now_ms: u64) -> Mood {
        self.last_event_ms = now_ms;
        self.mood = match event_type {
            "SessionStart" | "ToolActive" => Mood::Focused,
            "Stop" => Mood::Happy,
            "Error" => Mood::Concerned,
            _ => {
                // Unknown event: wake from sleep to Idle, otherwise keep mood.
                if self.mood == Mood::Sleeping { Mood::Idle } else { self.mood }
            }
        };
        self.mood
    }

    /// Advance time with no new event. Decays transient moods to Idle after the
    /// cooldown, then to Sleeping after the longer idle threshold.
    pub fn tick(&mut self, now_ms: u64) -> Mood {
        let elapsed = now_ms.saturating_sub(self.last_event_ms);
        if elapsed >= SLEEP_MS {
            self.mood = Mood::Sleeping;
        } else if elapsed >= COOLDOWN_MS && self.mood != Mood::Sleeping {
            self.mood = Mood::Idle;
        }
        self.mood
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_events_map_to_moods() {
        let mut m = MoodEngine::new(0);
        assert_eq!(m.apply("SessionStart", 100), Mood::Focused);
        assert_eq!(m.apply("Stop", 200), Mood::Happy);
        assert_eq!(m.apply("Error", 300), Mood::Concerned);
        assert_eq!(m.apply("ToolActive", 400), Mood::Focused);
    }

    #[test]
    fn unknown_event_keeps_mood_but_records_activity() {
        let mut m = MoodEngine::new(0);
        m.apply("Stop", 100);
        assert_eq!(m.apply("SomethingNew", 200), Mood::Happy);
    }

    #[test]
    fn decays_to_idle_after_cooldown() {
        let mut m = MoodEngine::new(0);
        m.apply("Stop", 1_000);
        assert_eq!(m.tick(1_000 + 7_999), Mood::Happy);
        assert_eq!(m.tick(1_000 + 8_000), Mood::Idle);
    }

    #[test]
    fn sleeps_after_idle_threshold() {
        let mut m = MoodEngine::new(0);
        m.apply("Stop", 1_000);
        assert_eq!(m.tick(1_000 + 120_000), Mood::Sleeping);
    }

    #[test]
    fn event_wakes_from_sleep() {
        let mut m = MoodEngine::new(0);
        m.apply("Stop", 0);
        m.tick(120_000);
        assert_eq!(m.mood(), Mood::Sleeping);
        assert_eq!(m.apply("SessionStart", 130_000), Mood::Focused);
    }

    #[test]
    fn unknown_event_wakes_from_sleep_to_idle() {
        let mut m = MoodEngine::new(0);
        m.apply("Stop", 0);
        m.tick(120_000);
        assert_eq!(m.apply("Weird", 130_000), Mood::Idle);
    }

    #[test]
    fn unknown_event_rebases_activity_clock() {
        let mut m = MoodEngine::new(0);
        m.apply("Stop", 100);
        // An unknown event at t=5_000 must reset the decay clock to 5_000.
        m.apply("Weird", 5_000);
        // 7_999ms after the unknown event: still within cooldown -> stays Happy.
        assert_eq!(m.tick(5_000 + 7_999), Mood::Happy);
        // 8_000ms after the unknown event: cooldown elapsed -> Idle.
        // (If the clock had NOT rebased off the unknown event, this would already
        // be Idle at 7_999 and the assertion above would have failed.)
        assert_eq!(m.tick(5_000 + 8_000), Mood::Idle);
    }
}
