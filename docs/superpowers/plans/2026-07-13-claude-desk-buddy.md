# claude-desk-buddy Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a transparent, always-on-top animated Claude "spark" desktop pet for macOS that reacts to Claude Code / dev activity via its own local hook listener, expresses moods, and shows a glanceable activity card on click.

**Architecture:** A Tauri v2 app. The Rust backend runs an `axum` HTTP listener that Claude Code hooks POST events to; a pure `AppState::ingest` updates a ring buffer and a deterministic mood engine, then the thin handler emits Tauri events to the webview and fires native notifications. The webview renders an SVG spark whose animation is driven by the current mood, and a click grows the window to show recent events.

**Tech Stack:** Rust (Tauri v2, axum 0.7, tokio, serde), vanilla JS + Vite frontend, `tauri-plugin-notification`, pnpm.

## Global Constraints

- **Platform:** macOS only for v1.
- **Local-only:** no network egress, no account, no telemetry. HTTP listener binds to `127.0.0.1` exclusively.
- **Listener port:** default `4991` (distinct from AI Watchman's `4990`); configurable via env var `BUDDY_PORT`.
- **Ring buffer capacity:** 50 events.
- **Mood enum (exact):** `Idle`, `Focused`, `Happy`, `Concerned`, `Sleeping`; serialized lowercase (`"idle"`, `"focused"`, `"happy"`, `"concerned"`, `"sleeping"`).
- **Tauri events (exact names):** `buddy://event` (payload: `StoredEvent`), `buddy://mood` (payload: mood string).
- **Determinism rule:** all time-dependent core logic (`MoodEngine`, `ingest`) takes `now_ms: u64` as a parameter. Only the outermost production layer reads the wall clock. Never call `SystemTime::now()` inside the mood engine or ring buffer.
- **Time thresholds:** mood cooldown-to-Idle = `8_000` ms; idle-to-Sleeping = `120_000` ms.

## File Structure

```
claude-desk-buddy/
├─ src-tauri/
│  ├─ Cargo.toml
│  ├─ tauri.conf.json          # transparent, always-on-top, small window
│  ├─ capabilities/default.json
│  └─ src/
│     ├─ main.rs               # entrypoint, builder, setup hook, server+tick spawn, commands
│     ├─ events.rs            # Event, StoredEvent, RingBuffer
│     ├─ mood.rs              # Mood, MoodEngine
│     ├─ state.rs            # AppState + ingest (pure core)
│     └─ server.rs           # axum router + POST /event handler (thin Tauri shell)
├─ src/                       # frontend
│  ├─ index.html
│  ├─ main.js                # event listeners, mood→anim, drag, card
│  ├─ spark.js               # builds the SVG spark
│  └─ styles.css             # per-mood animations
├─ package.json
└─ docs/hooks/README.md       # Claude Code hook wiring
```

**Design refinement vs spec:** the spec described transparent-background hit-testing via `setIgnoreCursorEvents`. That API cannot self-toggle on hover (once the OS ignores clicks the webview receives no mouse events to re-enable them). v1 therefore uses a **small window sized to the character** (160×160), so the window *is* the buddy and every click is intended; the activity card temporarily grows the window. The corner dead-zones of a square window around a round-ish spark are negligible.

---

### Task 1: Scaffold Tauri v2 app with a transparent always-on-top window

**Files:**
- Create: `package.json`, `src/index.html`, `src/main.js`, `vite.config.js`
- Create: `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, `src-tauri/src/main.rs`, `src-tauri/build.rs`, `src-tauri/capabilities/default.json`

**Interfaces:**
- Produces: a runnable Tauri app (`pnpm tauri dev`) showing a transparent, borderless, always-on-top 160×160 window with a visible placeholder dot.

- [ ] **Step 1: Scaffold with create-tauri-app (vanilla JS)**

Run:
```bash
cd ~/claude-desk-buddy
pnpm create tauri-app@latest . --template vanilla --manager pnpm --yes
pnpm install
```
If the directory-not-empty prompt appears, keep existing files (the `docs/` and git are already present).

- [ ] **Step 2: Configure the window in `src-tauri/tauri.conf.json`**

Set the `app` block so macOS transparency is enabled and the window is a small, borderless, always-on-top overlay:
```json
{
  "app": {
    "macOSPrivateApi": true,
    "windows": [
      {
        "label": "main",
        "title": "claude-desk-buddy",
        "width": 160,
        "height": 160,
        "resizable": false,
        "decorations": false,
        "transparent": true,
        "alwaysOnTop": true,
        "shadow": false,
        "skipTaskbar": true
      }
    ],
    "security": { "csp": null }
  }
}
```

- [ ] **Step 3: Make the page background transparent**

Replace `src/index.html` body content and add to `src/main.js` / inline styles:
```html
<!doctype html>
<html>
  <head><meta charset="UTF-8" /><link rel="stylesheet" href="styles.css" /></head>
  <body>
    <div id="stage"><div id="placeholder"></div></div>
    <script type="module" src="main.js"></script>
  </body>
</html>
```
Create `src/styles.css`:
```css
html, body { margin: 0; height: 100%; background: transparent; overflow: hidden; }
#stage { display: flex; align-items: center; justify-content: center; height: 100vh; }
#placeholder { width: 80px; height: 80px; border-radius: 50%; background: #d97757; }
```

- [ ] **Step 4: Run the app and verify the transparent window**

Run: `pnpm tauri dev`
Expected: a small borderless window with an orange dot floating over your desktop, no titlebar, staying above other windows. The area around the dot is see-through.

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat: scaffold Tauri v2 app with transparent always-on-top window"
```

---

### Task 2: Event model and ring buffer

**Files:**
- Create: `src-tauri/src/events.rs`
- Modify: `src-tauri/src/main.rs` (add `mod events;`)

**Interfaces:**
- Produces:
  - `Event { r#type: String, source: String, detail: Option<String>, payload: serde_json::Value }` (Deserialize/Serialize/Clone).
  - `StoredEvent { event: Event, received_ms: u64 }` (Serialize/Clone).
  - `RingBuffer::new(cap: usize)`, `push(&mut self, StoredEvent)`, `recent(&self, n: usize) -> Vec<StoredEvent>` (most-recent first), `len(&self) -> usize`.

- [ ] **Step 1: Add serde deps to `src-tauri/Cargo.toml`**

Under `[dependencies]` ensure:
```toml
serde = { version = "1", features = ["derive"] }
serde_json = "1"
```

- [ ] **Step 2: Write the failing test**

Create `src-tauri/src/events.rs`:
```rust
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Event {
    pub r#type: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub payload: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct StoredEvent {
    pub event: Event,
    pub received_ms: u64,
}

pub struct RingBuffer {
    cap: usize,
    items: VecDeque<StoredEvent>,
}

impl RingBuffer {
    pub fn new(cap: usize) -> Self {
        Self { cap, items: VecDeque::with_capacity(cap) }
    }
    pub fn push(&mut self, e: StoredEvent) {
        if self.items.len() == self.cap {
            self.items.pop_front();
        }
        self.items.push_back(e);
    }
    pub fn recent(&self, n: usize) -> Vec<StoredEvent> {
        self.items.iter().rev().take(n).cloned().collect()
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(t: &str, ms: u64) -> StoredEvent {
        StoredEvent {
            event: Event { r#type: t.into(), source: "test".into(), detail: None, payload: serde_json::Value::Null },
            received_ms: ms,
        }
    }

    #[test]
    fn evicts_oldest_beyond_capacity() {
        let mut b = RingBuffer::new(2);
        b.push(ev("a", 1));
        b.push(ev("b", 2));
        b.push(ev("c", 3));
        assert_eq!(b.len(), 2);
        let r = b.recent(10);
        assert_eq!(r[0].event.r#type, "c");
        assert_eq!(r[1].event.r#type, "b");
    }

    #[test]
    fn recent_is_most_recent_first_and_limited() {
        let mut b = RingBuffer::new(50);
        b.push(ev("a", 1));
        b.push(ev("b", 2));
        b.push(ev("c", 3));
        let r = b.recent(2);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].event.r#type, "c");
        assert_eq!(r[1].event.r#type, "b");
    }

    #[test]
    fn event_deserializes_with_defaults() {
        let e: Event = serde_json::from_str(r#"{"type":"Stop"}"#).unwrap();
        assert_eq!(e.r#type, "Stop");
        assert_eq!(e.source, "");
        assert!(e.detail.is_none());
    }
}
```
Add `mod events;` to the top of `src-tauri/src/main.rs`.

- [ ] **Step 3: Run tests to verify they pass**

Run: `cd src-tauri && cargo test events::`
Expected: 3 tests pass. (The implementation is written alongside the tests above; if compilation fails, fix before proceeding.)

- [ ] **Step 4: Commit**

```bash
git add -A
git commit -m "feat: add Event/StoredEvent model and RingBuffer"
```

---

### Task 3: Mood engine

**Files:**
- Create: `src-tauri/src/mood.rs`
- Modify: `src-tauri/src/main.rs` (add `mod mood;`)

**Interfaces:**
- Produces:
  - `enum Mood { Idle, Focused, Happy, Concerned, Sleeping }` (Copy, Serialize lowercase).
  - `MoodEngine::new(now_ms: u64)`, `mood(&self) -> Mood`, `apply(&mut self, event_type: &str, now_ms: u64) -> Mood`, `tick(&mut self, now_ms: u64) -> Mood`.
- Constants: cooldown-to-Idle 8_000 ms, idle-to-Sleeping 120_000 ms.

- [ ] **Step 1: Write the failing tests and implementation**

Create `src-tauri/src/mood.rs`:
```rust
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
}
```
Add `mod mood;` to `src-tauri/src/main.rs`.

- [ ] **Step 2: Run tests to verify they pass**

Run: `cd src-tauri && cargo test mood::`
Expected: 6 tests pass.

- [ ] **Step 3: Commit**

```bash
git add -A
git commit -m "feat: add deterministic MoodEngine"
```

---

### Task 4: AppState and the pure `ingest` core

**Files:**
- Create: `src-tauri/src/state.rs`
- Modify: `src-tauri/src/main.rs` (add `mod state;`)

**Interfaces:**
- Consumes: `events::{Event, StoredEvent, RingBuffer}`, `mood::{Mood, MoodEngine}`.
- Produces:
  - `AppState { buffer: Mutex<RingBuffer>, mood: Mutex<MoodEngine> }`.
  - `AppState::new(now_ms: u64) -> Self` (buffer cap 50).
  - `AppState::ingest(&self, event: Event, now_ms: u64) -> (StoredEvent, Mood)` — pushes to buffer, applies to mood, returns what to emit.
  - `AppState::tick(&self, now_ms: u64) -> Mood`.
  - `AppState::recent(&self, n: usize) -> Vec<StoredEvent>`.

- [ ] **Step 1: Write the failing test and implementation**

Create `src-tauri/src/state.rs`:
```rust
use std::sync::Mutex;

use crate::events::{Event, RingBuffer, StoredEvent};
use crate::mood::{Mood, MoodEngine};

pub struct AppState {
    pub buffer: Mutex<RingBuffer>,
    pub mood: Mutex<MoodEngine>,
}

impl AppState {
    pub fn new(now_ms: u64) -> Self {
        Self {
            buffer: Mutex::new(RingBuffer::new(50)),
            mood: Mutex::new(MoodEngine::new(now_ms)),
        }
    }

    pub fn ingest(&self, event: Event, now_ms: u64) -> (StoredEvent, Mood) {
        let stored = StoredEvent { event: event.clone(), received_ms: now_ms };
        self.buffer.lock().unwrap().push(stored.clone());
        let mood = self.mood.lock().unwrap().apply(&event.r#type, now_ms);
        (stored, mood)
    }

    pub fn tick(&self, now_ms: u64) -> Mood {
        self.mood.lock().unwrap().tick(now_ms)
    }

    pub fn recent(&self, n: usize) -> Vec<StoredEvent> {
        self.buffer.lock().unwrap().recent(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(t: &str) -> Event {
        Event { r#type: t.into(), source: "test".into(), detail: None, payload: serde_json::Value::Null }
    }

    #[test]
    fn ingest_stores_and_returns_mood() {
        let s = AppState::new(0);
        let (stored, mood) = s.ingest(event("Stop"), 500);
        assert_eq!(stored.received_ms, 500);
        assert_eq!(stored.event.r#type, "Stop");
        assert_eq!(mood, Mood::Happy);
        assert_eq!(s.recent(10).len(), 1);
    }

    #[test]
    fn recent_reflects_ingest_order() {
        let s = AppState::new(0);
        s.ingest(event("SessionStart"), 1);
        s.ingest(event("Stop"), 2);
        let r = s.recent(5);
        assert_eq!(r[0].event.r#type, "Stop");
        assert_eq!(r[1].event.r#type, "SessionStart");
    }
}
```
Add `mod state;` to `src-tauri/src/main.rs`.

- [ ] **Step 2: Run tests to verify they pass**

Run: `cd src-tauri && cargo test state::`
Expected: 2 tests pass.

- [ ] **Step 3: Commit**

```bash
git add -A
git commit -m "feat: add AppState with pure ingest core"
```

---

### Task 5: axum listener wired into Tauri, emitting events + notifications

**Files:**
- Create: `src-tauri/src/server.rs`
- Modify: `src-tauri/src/main.rs` (builder, setup hook, plugin, spawn server + tick loop, commands)
- Modify: `src-tauri/Cargo.toml` (axum, tokio, notification plugin)
- Modify: `src-tauri/capabilities/default.json` (notification permission)

**Interfaces:**
- Consumes: `state::AppState`.
- Produces:
  - `server::run(handle: tauri::AppHandle, state: std::sync::Arc<AppState>)` — async, serves `POST /event` on `127.0.0.1:$BUDDY_PORT`.
  - Tauri command `recent_events(state, n) -> Vec<StoredEvent>`.
  - Emits `buddy://event` and `buddy://mood`; fires a notification when `event.type == "Error"`.

- [ ] **Step 1: Add deps to `src-tauri/Cargo.toml`**

```toml
[dependencies]
tauri = { version = "2", features = [] }
tauri-plugin-notification = "2"
axum = "0.7"
tokio = { version = "1", features = ["net", "rt-multi-thread", "macros", "time"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
```

- [ ] **Step 2: Grant notification permission in `src-tauri/capabilities/default.json`**

Add `"notification:default"` to the `permissions` array.

- [ ] **Step 3: Write `src-tauri/src/server.rs`**

```rust
use std::sync::Arc;

use axum::{extract::State, routing::post, Json, Router};
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;

use crate::events::Event;
use crate::state::AppState;

#[derive(Clone)]
struct Ctx {
    handle: AppHandle,
    state: Arc<AppState>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

async fn post_event(State(ctx): State<Ctx>, Json(event): Json<Event>) -> &'static str {
    let (stored, mood) = ctx.state.ingest(event.clone(), now_ms());
    let _ = ctx.handle.emit("buddy://event", &stored);
    let _ = ctx.handle.emit("buddy://mood", mood);
    if event.r#type == "Error" {
        let _ = ctx
            .handle
            .notification()
            .builder()
            .title("claude-desk-buddy")
            .body(event.detail.clone().unwrap_or_else(|| "Something errored".into()))
            .show();
    }
    "ok"
}

pub async fn run(handle: AppHandle, state: Arc<AppState>) {
    let port: u16 = std::env::var("BUDDY_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(4991);
    let ctx = Ctx { handle, state };
    let app = Router::new().route("/event", post(post_event)).with_state(ctx);
    let addr = format!("127.0.0.1:{port}");
    match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => {
            eprintln!("claude-desk-buddy listening on http://{addr}");
            let _ = axum::serve(listener, app).await;
        }
        Err(e) => eprintln!("claude-desk-buddy: failed to bind {addr}: {e}"),
    }
}
```

- [ ] **Step 4: Wire the setup hook in `src-tauri/src/main.rs`**

Replace the generated `run()` body so it manages state, registers the notification plugin, spawns the server and a 1-second idle tick loop, and exposes `recent_events`:
```rust
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod events;
mod mood;
mod server;
mod state;

use std::sync::Arc;
use tauri::{Emitter, Manager};
use events::StoredEvent;
use state::AppState;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[tauri::command]
fn recent_events(state: tauri::State<'_, Arc<AppState>>, n: usize) -> Vec<StoredEvent> {
    state.recent(n)
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let shared = Arc::new(AppState::new(now_ms()));
            app.manage(shared.clone());

            let handle = app.handle().clone();
            let server_state = shared.clone();
            tauri::async_runtime::spawn(server::run(handle, server_state));

            let tick_handle = app.handle().clone();
            let tick_state = shared.clone();
            tauri::async_runtime::spawn(async move {
                let mut last = None;
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    let mood = tick_state.tick(now_ms());
                    if last != Some(mood) {
                        let _ = tick_handle.emit("buddy://mood", mood);
                        last = Some(mood);
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![recent_events])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
```

- [ ] **Step 5: Verify it builds and the whole core test suite passes**

Run: `cd src-tauri && cargo build && cargo test`
Expected: build succeeds; all events/mood/state tests pass.

- [ ] **Step 6: Manually verify ingestion end-to-end**

Run `pnpm tauri dev`, then in another terminal:
```bash
curl -s -X POST http://127.0.0.1:4991/event -H 'content-type: application/json' -d '{"type":"Error","detail":"build failed"}'
```
Expected: returns `ok`; a macOS notification "claude-desk-buddy / build failed" appears (grant permission if prompted). Console shows the listening line.

- [ ] **Step 7: Commit**

```bash
git add -A
git commit -m "feat: axum listener emitting mood/events and Error notifications"
```

---

### Task 6: SVG spark character driven by mood

**Files:**
- Create: `src/spark.js`
- Modify: `src/main.js`, `src/styles.css`, `src/index.html`

**Interfaces:**
- Consumes: Tauri events `buddy://mood` (string), `buddy://event` (StoredEvent).
- Produces: `buildSpark(): SVGElement` in `spark.js`; `main.js` sets `document.body.dataset.mood` from `buddy://mood`.

- [ ] **Step 1: Build the SVG spark in `src/spark.js`**

```js
// Returns an SVG "spark": a Claude-style sunburst with two eyes.
export function buildSpark() {
  const NS = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("viewBox", "0 0 100 100");
  svg.setAttribute("id", "spark");

  const burst = document.createElementNS(NS, "path");
  // 8-pointed star / sunburst
  burst.setAttribute("id", "burst");
  burst.setAttribute(
    "d",
    "M50 6 L58 38 L86 22 L64 46 L94 50 L64 54 L86 78 L58 62 L50 94 L42 62 L14 78 L36 54 L6 50 L36 46 L14 22 L42 38 Z"
  );
  svg.appendChild(burst);

  for (const cx of [42, 58]) {
    const eye = document.createElementNS(NS, "circle");
    eye.setAttribute("class", "eye");
    eye.setAttribute("cx", cx);
    eye.setAttribute("cy", 50);
    eye.setAttribute("r", 3.2);
    svg.appendChild(eye);
  }
  return svg;
}
```

- [ ] **Step 2: Mount it and wire mood events in `src/main.js`**

```js
import { listen } from "@tauri-apps/api/event";
import { buildSpark } from "./spark.js";

const stage = document.getElementById("stage");
stage.innerHTML = "";
stage.appendChild(buildSpark());

document.body.dataset.mood = "idle";

await listen("buddy://mood", (e) => {
  document.body.dataset.mood = e.payload;
});
```
Remove the `#placeholder` div from `index.html`.

- [ ] **Step 3: Add per-mood styles/animations in `src/styles.css`**

```css
html, body { margin: 0; height: 100%; background: transparent; overflow: hidden; }
#stage { display: flex; align-items: center; justify-content: center; height: 100vh; }
#spark { width: 96px; height: 96px; transition: transform .3s ease; }
#burst { fill: #d97757; transition: fill .4s ease; transform-origin: 50% 50%; }
.eye { fill: #1a1a1a; }

/* Idle: gentle bob */
body[data-mood="idle"] #spark { animation: bob 3s ease-in-out infinite; }
/* Focused: steady pulse, cooler tint */
body[data-mood="focused"] #burst { fill: #c96442; animation: pulse 1.2s ease-in-out infinite; }
/* Happy: quick spin-bounce */
body[data-mood="happy"] #spark { animation: hop .5s ease; }
body[data-mood="happy"] #burst { fill: #e8a04d; }
/* Concerned: droop + desaturate */
body[data-mood="concerned"] #spark { transform: translateY(6px) rotate(-6deg); }
body[data-mood="concerned"] #burst { fill: #8a8f98; }
/* Sleeping: dim, slow bob */
body[data-mood="sleeping"] #spark { animation: bob 5s ease-in-out infinite; opacity: .5; }

@keyframes bob { 0%,100% { transform: translateY(0); } 50% { transform: translateY(-6px); } }
@keyframes pulse { 0%,100% { transform: scale(1); } 50% { transform: scale(1.08); } }
@keyframes hop { 0% { transform: translateY(0) rotate(0); } 40% { transform: translateY(-14px) rotate(20deg); } 100% { transform: translateY(0) rotate(0); } }
```

- [ ] **Step 4: Verify moods animate**

Run `pnpm tauri dev`, then POST each event type and watch the spark:
```bash
for t in SessionStart Stop Error ToolActive; do
  curl -s -X POST http://127.0.0.1:4991/event -H 'content-type: application/json' -d "{\"type\":\"$t\"}"; sleep 2;
done
```
Expected: color/animation changes per event (Focused pulse → Happy hop → Concerned droop → Focused). After ~8s of no events it returns to the idle bob.

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat: SVG spark character driven by mood"
```

---

### Task 7: Drag-to-move with persisted position

**Files:**
- Modify: `src/main.js`
- Modify: `src-tauri/src/main.rs` (add `save_position` / `load_position` commands)
- Modify: `src-tauri/capabilities/default.json` (core window permissions for dragging/positioning if needed)

**Interfaces:**
- Consumes: `@tauri-apps/api/window` `getCurrentWindow().startDragging()`, `.setPosition()`, `.onMoved()`.
- Produces: Rust commands `save_position(x: i32, y: i32)` and `load_position() -> Option<(i32,i32)>` persisting to `app_config_dir()/position.json`.

- [ ] **Step 1: Add persistence commands in `src-tauri/src/main.rs`**

```rust
use std::path::PathBuf;
use tauri::Manager;

fn position_path(app: &tauri::AppHandle) -> PathBuf {
    let dir = app.path().app_config_dir().unwrap();
    std::fs::create_dir_all(&dir).ok();
    dir.join("position.json")
}

#[tauri::command]
fn save_position(app: tauri::AppHandle, x: i32, y: i32) {
    let _ = std::fs::write(position_path(&app), format!("[{x},{y}]"));
}

#[tauri::command]
fn load_position(app: tauri::AppHandle) -> Option<(i32, i32)> {
    let raw = std::fs::read_to_string(position_path(&app)).ok()?;
    serde_json::from_str::<(i32, i32)>(&raw).ok()
}
```
Add both to `generate_handler![recent_events, save_position, load_position]`.

- [ ] **Step 2: Implement drag + click discrimination in `src/main.js`**

Append:
```js
import { getCurrentWindow, PhysicalPosition } from "@tauri-apps/api/window";
import { invoke } from "@tauri-apps/api/core";

const win = getCurrentWindow();

// Restore saved position
const saved = await invoke("load_position");
if (saved) await win.setPosition(new PhysicalPosition(saved[0], saved[1]));

// Persist on move
await win.onMoved(({ payload }) => {
  invoke("save_position", { x: payload.x, y: payload.y });
});

// Drag vs click: dragging starts once the pointer moves while pressed.
let pressed = false;
let dragged = false;
const spark = document.getElementById("spark");
spark.addEventListener("mousedown", () => { pressed = true; dragged = false; });
spark.addEventListener("mousemove", () => {
  if (pressed && !dragged) { dragged = true; win.startDragging(); }
});
window.addEventListener("mouseup", () => {
  if (pressed && !dragged) onSparkClick(); // defined in Task 8
  pressed = false;
});
```
For now stub `function onSparkClick() {}` until Task 8 replaces it.

- [ ] **Step 3: Verify drag and persistence**

Run `pnpm tauri dev`. Drag the spark to a new spot. Quit (Cmd-Q) and relaunch.
Expected: the spark reappears where you left it. `~/Library/Application Support/<bundle-id>/position.json` contains the coordinates.

- [ ] **Step 4: Commit**

```bash
git add -A
git commit -m "feat: drag-to-move with persisted window position"
```

---

### Task 8: Activity card on click

**Files:**
- Modify: `src/main.js`, `src/styles.css`, `src/index.html`
- Consumes: Tauri command `recent_events`; window resize via `setSize`.

**Interfaces:**
- Consumes: `invoke("recent_events", { n: 5 })`, `getCurrentWindow().setSize(new LogicalSize(w,h))`.
- Produces: `onSparkClick()` that grows the window and renders the card; click-away shrinks it back.

- [ ] **Step 1: Add a card container to `index.html`**

```html
<div id="card" hidden></div>
```

- [ ] **Step 2: Implement the card in `src/main.js`** (replace the Task 7 stub)

```js
import { LogicalSize } from "@tauri-apps/api/window";

const card = document.getElementById("card");
let cardOpen = false;
const MOOD = () => document.body.dataset.mood;

async function onSparkClick() {
  if (cardOpen) return closeCard();
  const events = await invoke("recent_events", { n: 5 });
  card.innerHTML =
    `<div class="card-head">mood: ${MOOD()}</div>` +
    (events.length
      ? events.map((s) => `<div class="row">${s.event.type}${s.event.detail ? " — " + s.event.detail : ""}</div>`).join("")
      : `<div class="row muted">no activity yet</div>`);
  await win.setSize(new LogicalSize(300, 260));
  card.hidden = false;
  cardOpen = true;
}

async function closeCard() {
  card.hidden = true;
  cardOpen = false;
  await win.setSize(new LogicalSize(160, 160));
}

// Click-away: clicking outside the card (and not on the spark) closes it.
document.addEventListener("mousedown", (e) => {
  if (cardOpen && !card.contains(e.target) && !spark.contains(e.target)) closeCard();
});
```

- [ ] **Step 3: Style the card in `src/styles.css`**

```css
#card {
  position: fixed; left: 8px; bottom: 8px; right: 8px;
  background: rgba(28,28,30,.92); color: #eee; border-radius: 12px;
  padding: 10px 12px; font: 12px -apple-system, system-ui, sans-serif;
  box-shadow: 0 8px 24px rgba(0,0,0,.35); backdrop-filter: blur(8px);
}
#card[hidden] { display: none; }
.card-head { font-weight: 600; margin-bottom: 6px; color: #d97757; text-transform: capitalize; }
.row { padding: 3px 0; border-top: 1px solid rgba(255,255,255,.08); }
.row.muted { color: #888; border: 0; }
```
Keep `#stage` anchored so the spark stays put when the window grows (add `justify-content: flex-start; padding-top: 32px;` if the spark should stay near the top while the card fills the bottom — verify visually).

- [ ] **Step 4: Verify the card**

Run `pnpm tauri dev`. POST a couple of events, then click the spark.
Expected: window grows, card lists the recent events and current mood; clicking outside the card shrinks the window back.

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat: activity card on click with recent events"
```

---

### Task 9: Claude Code hook wiring + docs

**Files:**
- Create: `docs/hooks/README.md`
- Create: `docs/hooks/buddy-hook.sh`

**Interfaces:**
- Produces: a documented hook that POSTs Claude Code lifecycle events to `http://127.0.0.1:4991/event`.

- [ ] **Step 1: Write the hook script `docs/hooks/buddy-hook.sh`**

```bash
#!/usr/bin/env bash
# Forwards a Claude Code hook event to claude-desk-buddy.
# Usage in settings.json hooks: buddy-hook.sh <EVENT_TYPE>
# Reads the hook JSON on stdin (ignored for v1); sends a typed event.
TYPE="${1:-Unknown}"
PORT="${BUDDY_PORT:-4991}"
curl -s -m 1 -X POST "http://127.0.0.1:${PORT}/event" \
  -H 'content-type: application/json' \
  -d "{\"type\":\"${TYPE}\",\"source\":\"claude-code\"}" >/dev/null 2>&1 || true
```
Make executable: `chmod +x docs/hooks/buddy-hook.sh`.

- [ ] **Step 2: Document wiring in `docs/hooks/README.md`**

Explain adding these to `~/.claude/settings.json` (paths absolute), mapping Claude Code hook events to buddy event types:
```json
{
  "hooks": {
    "SessionStart": [{ "hooks": [{ "type": "command", "command": "/Users/tushar.shukla/claude-desk-buddy/docs/hooks/buddy-hook.sh SessionStart" }] }],
    "PreToolUse":   [{ "hooks": [{ "type": "command", "command": "/Users/tushar.shukla/claude-desk-buddy/docs/hooks/buddy-hook.sh ToolActive" }] }],
    "Stop":         [{ "hooks": [{ "type": "command", "command": "/Users/tushar.shukla/claude-desk-buddy/docs/hooks/buddy-hook.sh Stop" }] }]
  }
}
```
Note: the `-m 1` timeout and `|| true` mean the hook never blocks or fails Claude Code if the buddy isn't running (unlike the AI Watchman hook). Document that `Error` events are intended to be POSTed by whatever produces build/test failures (out of v1 hook scope; can be sent manually or by a future PostToolUse matcher).

- [ ] **Step 3: Verify the hook end-to-end**

With `pnpm tauri dev` running:
```bash
./docs/hooks/buddy-hook.sh Stop
```
Expected: the spark hops (Happy). Confirm no error when the app is stopped and the script is run (should exit silently).

- [ ] **Step 4: Commit**

```bash
git add -A
git commit -m "docs: Claude Code hook script and wiring guide"
```

---

## Self-Review

**Spec coverage:**
- Tauri (Rust+web), transparent always-on-top → Task 1. ✓
- Own hook listener (axum, 127.0.0.1:4991) → Task 5. ✓
- Event ring buffer (50) → Task 2. ✓
- Mood engine (5 moods, mapping, sleep-on-idle, decay) → Task 3. ✓
- Pure ingest core / determinism → Task 4. ✓
- SVG Claude spark + mood animations → Task 6. ✓
- Drag-to-move + persisted position → Task 7. ✓
- Click → activity card (recent ~5 + mood) → Task 8. ✓
- Native notification for `Error` → Task 5. ✓
- Unknown event → neutral/no-break → Task 3 (`apply` default arm) + Task 5 (accepts any JSON). ✓
- One documented Claude Code hook → Task 9. ✓
- Out-of-scope (nudges, git/CI polling, sound, chat, multi-char) → not implemented. ✓

**Deviation from spec (flagged):** transparent-background hit-testing via `setIgnoreCursorEvents` replaced with a small character-sized window (see "Design refinement" above), because the API cannot self-toggle on hover.

**Placeholder scan:** no TBD/TODO; every code step shows complete code. The Task 7 `onSparkClick` stub is explicitly replaced in Task 8.

**Type consistency:** `Event`/`StoredEvent` fields (`r#type`→JSON `type`, `received_ms`), `Mood` variants (lowercase serialize), event names (`buddy://event`, `buddy://mood`), command names (`recent_events`, `save_position`, `load_position`), and port `4991` are consistent across all tasks.
