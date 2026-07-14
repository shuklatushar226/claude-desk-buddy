# claude-desk-buddy

A transparent, always-on-top animated "spark" desktop pet for macOS that reacts to Claude Code / dev activity. It shows moods, opens a click-to-reveal activity card, can be dragged around the screen, and fires a native notification on errors. It's an ambient reactive pet, not a chatbot.

## Run

Prerequisites: Rust toolchain, [pnpm](https://pnpm.io/), macOS.

```sh
pnpm install
pnpm tauri dev
```

Build a release binary:

```sh
pnpm tauri build
```

## How it works

A Rust (axum) HTTP listener runs on `127.0.0.1:4991` (override with the `BUDDY_PORT` env var) and accepts `POST /event` with a JSON body like:

```json
{ "type": "SessionStart", "source": "claude-code" }
```

Recognized `type` values drive the spark's mood:

- `SessionStart` / `ToolActive` — focused
- `Stop` — happy
- `Error` — concerned, and triggers a native macOS notification
- no recent activity — idle → sleeping

The last 50 received events are kept in an in-memory ring buffer and are what populate the click-to-open activity card in the UI.

## Hook wiring

To have Claude Code send lifecycle events to the buddy, see [`docs/hooks/README.md`](docs/hooks/README.md) and the wrapper script [`docs/hooks/buddy-hook.sh`](docs/hooks/buddy-hook.sh).

## Design docs

- Spec: [`docs/superpowers/specs/`](docs/superpowers/specs/)
- Plan: [`docs/superpowers/plans/`](docs/superpowers/plans/)

## Status

v1. Core logic (mood transitions, event ring buffer, HTTP listener) is unit-tested. GUI behavior — window transparency, drag-to-move, the activity card, and the notification banner — has not been automatically tested and should be smoke-tested by a human on macOS before wider use.
