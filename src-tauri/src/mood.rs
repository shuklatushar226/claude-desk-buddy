use serde::Serialize;

/// The visual state of the spark. Serialized lowercase to drive
/// `body[data-mood="…"]` in the frontend. `Beckon` is the urgent
/// "an agent needs you right now" state (highest priority).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mood {
    Beckon,
    Concerned,
    Focused,
    Happy,
    Idle,
    Sleeping,
}
