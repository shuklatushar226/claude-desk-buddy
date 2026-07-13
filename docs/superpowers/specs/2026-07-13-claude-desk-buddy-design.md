# claude-desk-buddy — Design

**Date:** 2026-07-13
**Status:** Approved (design phase)

## One-liner

A transparent, always-on-top animated Claude "spark" that lives on the macOS
desktop, reacts to Claude Code / dev activity via its own local hook listener,
expresses moods through idle animation, and surfaces a glanceable activity card
on click. It is an **ambient reactive pet, not a chatbot.**

## Goals & non-goals

**Goals**
- A living desktop presence that makes local dev activity feel tangible.
- Self-contained: no dependency on AI Watchman (:4990) or any external service.
- Retunable personality without touching the ingestion path.

**Non-goals (explicitly out)**
- No Claude API chat / conversation.
- No cloud, no account, no telemetry. Everything is local.
- Not a general system monitor; it reacts to a small, well-defined event set.

## Architecture

Tauri app with two halves sharing one process:

```
Claude Code hooks ──POST──►  Rust core (Tauri backend)
                             ├─ HTTP listener (axum) on 127.0.0.1:<port>
                             ├─ Event store (ring buffer, last N events)
                             ├─ Mood engine (events → mood state)
                             └─ emits Tauri events ──►  Webview (character)
                                                        ├─ SVG Claude spark + CSS anim
                                                        ├─ mood → animation mapping
                                                        └─ activity card (on click)
```

### Rust backend
- Owns a local HTTP server (`axum`) bound to `127.0.0.1` on a configurable port
  (default e.g. `4991`, distinct from AI Watchman's `4990`).
- Accepts `POST /event` with a small JSON envelope (see Event model).
- Maintains an in-memory ring buffer of the last N events (default N = 50).
- Runs the mood engine; on each new event (and on idle timer ticks) it
  recomputes mood and pushes state to the frontend via Tauri's event channel.
- Persists character window position and mute/pause flags to a small config file
  under the app data dir.

### Webview frontend
- Transparent, borderless, always-on-top, non-activating window (does not steal
  focus / does not appear in the app switcher or dock where avoidable).
- Renders the SVG Claude "spark" (sunburst/asterisk with eyes + expressions).
- **Hit-testing:** the window spans a larger rectangle than the character; JS
  computes whether the cursor is over the character and toggles
  `set_ignore_cursor_events` so clicks pass through empty space to the app below.
- Maps mood state → CSS animation + color.
- Renders the activity card on click.

### Why self-contained listener
The buddy is just another hook target. The user adds one Claude Code hook that
POSTs to the buddy's port. It coexists with the existing :4990 hook and does not
depend on it.

## Event model

Hook payload envelope (POST /event):

```json
{
  "type": "SessionStart | ToolActive | Stop | Error | Nudge | <other>",
  "source": "claude-code",
  "detail": "optional human string",
  "payload": { }        // optional, event-specific
}
```

- Unknown `type` values are accepted and produce a neutral acknowledgement blink;
  new hooks must never break ingestion.
- The ring buffer stores each event with a received timestamp (stamped by the
  backend, since wall-clock is available there).

## Mood engine

Small enum: `Idle | Focused | Happy | Concerned | Sleeping`.

The engine keeps short-term derived state (a light energy/valence notion) and
selects a mood from recent events + idle timing. Each mood maps to one CSS
animation + color in the frontend.

| Event | Reaction / mood |
|---|---|
| `SessionStart` | perks up, eyes open → `Focused` (alert) |
| `ToolActive` (tool running) | focused, gentle pulse → `Focused` |
| `Stop` (session done) | satisfied bounce + brief ✓ → `Happy` |
| `Error` / build fail (from payload) | droop + concerned color → `Concerned`; fires a native notification |
| Long idle (no events for N min) | dims, slow bob, "z z z" → `Sleeping` |
| `Nudge` timer (post-v1) | stretch + native notification |
| unknown type | neutral acknowledgement blink; mood unchanged |

Mood transitions decay back toward `Idle` after a cooldown, then to `Sleeping`
after the idle threshold.

## Interaction

- **Drag** the character to reposition; position persisted to disk.
- **Click** → activity card slides out: last ~5 events, current mood, and a small
  count or two (e.g. sessions today). Auto-dismiss on click-away.
- **Right-click / card menu** → pause reactions, mute nudges, quit.

## v1 scope

**In**
- Tauri app shell.
- Transparent, always-on-top character window with cursor hit-testing.
- SVG Claude spark with the 5 moods (Idle, Focused, Happy, Concerned, Sleeping).
- Local hook listener (`axum`, `POST /event`) + one documented Claude Code hook.
- Event ring buffer (last 50).
- Mood engine with the mapping above.
- Click → activity card.
- Drag-to-move with persisted position.
- Sleep-on-idle.
- Native notification for one important event class (`Error`).

**Out (later)**
- Pomodoro / break nudges (the `Nudge` event + timer).
- git / CI / PR polling.
- Sound.
- Multiple characters / skins.
- Chat.
- Full settings UI beyond the mini menu.

## Testing strategy

- **Rust unit tests** for the mood engine: feed event sequences, assert the
  derived mood and decay/idle transitions. This is the highest-value, purely
  deterministic core to cover.
- **Rust tests** for the ring buffer (capacity, eviction, ordering).
- **HTTP handler test**: POST a well-formed and a malformed/unknown event, assert
  ingestion behavior (accept + neutral for unknown; 400 only on unparseable body).
- **Manual/e2e**: launch the app, POST sample events with `curl`, visually
  confirm mood animation, drag persistence, activity card, and native
  notification. (Transparent-window hit-testing is inherently manual to verify.)

## Open implementation notes

- Confirm exact Tauri APIs for always-on-top + non-activating + ignore-cursor
  toggling on macOS at plan time.
- Default port `4991`; make it configurable via env/config to avoid collisions.
- App data dir via Tauri's path resolver for config + persisted position.
