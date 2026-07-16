//! Spotify "now playing" for the panel widget. macOS 26 locks down the generic
//! MediaRemote now-playing API, but Spotify is fully AppleScript-scriptable, so we
//! read state + control playback via `osascript` from Rust (same pattern as
//! `raise_terminal`). We first check `pgrep -x Spotify` so we never launch Spotify
//! (an AppleScript `tell` would auto-launch it) or trigger an Automation prompt for
//! a closed app. Control scripts are static — no interpolation, so injection-safe;
//! track text is only ever displayed, never fed back into osascript.

use std::process::Command;

use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct NowPlaying {
    /// "playing" | "paused" | "stopped" | "closed".
    pub status: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_url: String,
}

impl NowPlaying {
    fn simple(status: &str) -> Self {
        NowPlaying { status: status.into(), ..Default::default() }
    }
}

fn spotify_running() -> bool {
    Command::new("pgrep")
        .args(["-x", "Spotify"])
        .output()
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false)
}

/// One osascript that emits the player state and current-track fields joined by the
/// ASCII record separator (0x1e) — a byte track/artist text never contains — or a
/// bare "stopped". Guarded so it only scripts Spotify when Spotify is running.
const READ_SCRIPT: &str = r#"tell application "Spotify"
  set s to player state as text
  if s is "stopped" then return "stopped"
  set t to current track
  set d to (ASCII character 30)
  return s & d & (name of t) & d & (artist of t) & d & (album of t) & d & (artwork url of t)
end tell"#;

pub fn read_now_playing() -> NowPlaying {
    if !spotify_running() {
        return NowPlaying::simple("closed");
    }
    let out = match Command::new("osascript").args(["-e", READ_SCRIPT]).output() {
        Ok(o) if o.status.success() => o.stdout,
        // A non-zero exit here is typically the user denying the Automation prompt.
        _ => return NowPlaying::simple("closed"),
    };
    parse_now_playing(&String::from_utf8_lossy(&out))
}

/// Parse the record-separated osascript output. Pure, so it's unit-tested.
fn parse_now_playing(raw: &str) -> NowPlaying {
    let line = raw.trim();
    if line.is_empty() {
        return NowPlaying::simple("closed");
    }
    if line == "stopped" {
        return NowPlaying::simple("stopped");
    }
    let f: Vec<&str> = line.split('\u{1e}').collect();
    if f.len() < 4 {
        return NowPlaying::simple("stopped");
    }
    NowPlaying {
        status: f[0].trim().to_string(),
        title: f[1].to_string(),
        artist: f[2].to_string(),
        album: f[3].to_string(),
        art_url: f.get(4).map(|s| s.trim().to_string()).unwrap_or_default(),
    }
}

/// Run a static one-liner control command against Spotify (no-op if not running).
fn control(action: &str) {
    if !spotify_running() {
        return;
    }
    let script = format!("tell application \"Spotify\" to {action}");
    let _ = Command::new("osascript").args(["-e", &script]).status();
}

// ---- tauri commands (osascript is ~100-300ms → off the UI thread) ------------

#[tauri::command]
pub async fn spotify_state() -> NowPlaying {
    tauri::async_runtime::spawn_blocking(read_now_playing).await.unwrap_or_else(|_| NowPlaying::simple("closed"))
}

#[tauri::command]
pub async fn spotify_playpause() {
    let _ = tauri::async_runtime::spawn_blocking(|| control("playpause")).await;
}

#[tauri::command]
pub async fn spotify_next() {
    let _ = tauri::async_runtime::spawn_blocking(|| control("next track")).await;
}

#[tauri::command]
pub async fn spotify_prev() {
    let _ = tauri::async_runtime::spawn_blocking(|| control("previous track")).await;
}

/// Bring Spotify to the front (album-art click).
#[tauri::command]
pub async fn spotify_activate() {
    let _ = tauri::async_runtime::spawn_blocking(|| control("activate")).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_playing_track() {
        let raw = "playing\u{1e}Yeh Fitoor Mera\u{1e}Amit Trivedi, Arijit Singh\u{1e}Fitoor\u{1e}https://i.scdn.co/image/abc\n";
        let np = parse_now_playing(raw);
        assert_eq!(np.status, "playing");
        assert_eq!(np.title, "Yeh Fitoor Mera");
        assert_eq!(np.artist, "Amit Trivedi, Arijit Singh");
        assert_eq!(np.album, "Fitoor");
        assert_eq!(np.art_url, "https://i.scdn.co/image/abc");
    }

    #[test]
    fn handles_stopped_closed_and_missing_art() {
        assert_eq!(parse_now_playing("stopped").status, "stopped");
        assert_eq!(parse_now_playing("   ").status, "closed");
        // A field with no artwork still parses, art_url empty.
        let np = parse_now_playing("paused\u{1e}Song\u{1e}Artist\u{1e}Album\u{1e}");
        assert_eq!(np.status, "paused");
        assert_eq!(np.title, "Song");
        assert_eq!(np.art_url, "");
    }
}
