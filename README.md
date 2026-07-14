# claude-desk-buddy

A transparent, always-on-top animated **"spark"** desktop pet for macOS that
reacts to your Claude Code / dev activity. It shows moods, opens a click-to-reveal
activity card, can be dragged anywhere, floats over **every** Space, Stage Manager,
and even other apps' fullscreen, and fires a native notification on errors.

It's an **ambient reactive pet, not a chatbot** — it responds to events, it doesn't converse.

![The spark character and its activity card](docs/media/buddy-concerned-card.png)

## Features

- **Mood-reactive spark** — an SVG Claude sunburst that changes color + animation
  with your activity: `idle` (bob), `focused` (pulse), `happy` (hop), `concerned`
  (grey droop), `sleeping` (dim, after a long idle).
- **Activity card** — click the spark to reveal the last few events + current mood;
  it live-refreshes as new events arrive. Click away to dismiss.
- **Drag to move** — drag the spark anywhere; its position is remembered across restarts.
- **Native notification** on `Error` events.
- **Visible everywhere** — floats above all windows, follows you across every
  Space / virtual desktop, survives Stage Manager, and floats over other apps'
  native fullscreen (via a non-activating `NSPanel` — the same technique Spotlight /
  Raycast use).
- **Multi-monitor** — with several displays connected, the buddy follows the screen
  your cursor is on.
- **Menu-bar icon** with a **Quit** item (the app has no Dock icon — see below).

## Install & run

**Prerequisites:** [Rust](https://rustup.rs/) toolchain, [pnpm](https://pnpm.io/), macOS.

Build and run the real app (recommended — notifications and correct window
behavior need the bundled `.app`, not dev mode):

```sh
pnpm install
pnpm tauri build --bundles app
xattr -dr com.apple.quarantine \
  src-tauri/target/release/bundle/macos/claude-desk-buddy.app   # unsigned build
open src-tauri/target/release/bundle/macos/claude-desk-buddy.app
```

To install it, keep it running at login, and grant notification permission, see
**[`docs/autostart/README.md`](docs/autostart/README.md)**.

## Quitting it

The buddy is an **accessory (agent) app — it has no Dock icon** (that's what lets
it float over fullscreen and survive Stage Manager). Quit it from its **menu-bar
icon → Quit claude-desk-buddy**. If it's ever unresponsive: `pkill -f "MacOS/tauri-app"`.

## Wiring it to Claude Code

To have Claude Code send lifecycle events to the buddy, add the hooks described in
**[`docs/hooks/README.md`](docs/hooks/README.md)** (which use the fail-open wrapper
[`docs/hooks/buddy-hook.sh`](docs/hooks/buddy-hook.sh)). In short, it maps
`SessionStart → focused`, `PreToolUse → focused`, `Stop → happy`.

You can also drive it manually from anything:

```sh
curl -s -XPOST 127.0.0.1:4991/event \
  -H 'content-type: application/json' \
  -d '{"type":"Error","detail":"tests failed"}'
```

## How it works

A Rust [`axum`](https://github.com/tokio-rs/axum) HTTP listener runs on
`127.0.0.1:4991` (override with `BUDDY_PORT`) and accepts `POST /event`:

```json
{ "type": "SessionStart", "source": "claude-code", "detail": "optional" }
```

Recognized `type` values drive the mood:

| Event | Mood |
|---|---|
| `SessionStart`, `ToolActive` | focused |
| `Stop` | happy |
| `Error` | concerned + native notification |
| (no activity for a while) | idle → sleeping |
| anything else | accepted, keeps current mood |

The last **50** events live in an in-memory ring buffer and populate the activity
card. The core (mood engine, ring buffer, ingest) is pure and unit-tested; the
native window behavior lives in a thin `src-tauri/src/lib.rs` layer.

## Troubleshooting

- **Not floating over a fullscreen app?** Make sure you're running the **built
  `.app`** (not `pnpm tauri dev`). The overlay relies on the app being a bundled
  accessory app.
- **No notification on `Error`?** Notifications only fire from the **bundled app**,
  and macOS prompts for permission the first time — click **Allow** (or System
  Settings → Notifications → claude-desk-buddy).
- **Gatekeeper blocks first launch** (unsigned build) — right-click the app → Open,
  or run the `xattr -dr com.apple.quarantine …` line above.
- **Can't find it to quit** — use the **menu-bar icon**, not the Dock (there's no
  Dock icon).

## Development

```sh
pnpm tauri dev                 # fast iteration (note: notifications unreliable in dev)
cd src-tauri && cargo test     # 12 unit tests for the core logic
```

Frontend lives in `src/` (vanilla JS + Vite); the Rust backend in `src-tauri/src/`.

## Design docs

- Spec: [`docs/superpowers/specs/`](docs/superpowers/specs/)
- Plan: [`docs/superpowers/plans/`](docs/superpowers/plans/)

## Status

v1. Core logic is unit-tested; frontend rendering is verified; native window
behavior (transparency, fullscreen overlay, drag, notifications) is macOS-specific
and best confirmed by running the app.
