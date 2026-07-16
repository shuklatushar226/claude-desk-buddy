# claude-desk-buddy

A transparent, always-on-top animated desktop pet for macOS that watches your
Claude Code / dev activity — and your machine. It reacts with moods, **walks
around the screen on its own**, **talks** in little speech bubbles, levels up into
a **roster of unlockable characters**, and opens a companion panel with your
**battery**, **fleet activity**, and **Spotify now-playing** controls. It floats
over every Space, Stage Manager, and other apps' fullscreen.

It's an **ambient, reactive companion — not a chatbot.** It responds to what's
happening; it doesn't converse. Everything is **local-first**: no network, no
account, no telemetry.

![The pet and its activity card](docs/media/buddy-concerned-card.png)

## Features

**The pet**
- **Mood-reactive** — the character changes color + animation with the worst
  unresolved state across all your Claude sessions: `beckon` (an agent needs you —
  urgent violet lean), `concerned` (a failure), `focused` (working), `happy`
  (done), `idle` (bob), `sleeping` (dim, after a long quiet).
- **Walks on its own** — when "movable", it strolls smoothly around the screen
  (steered, eased, with a gentle gait) and pauses now and then. Toggle it to
  "immovable" to keep it still. You can always drag it, and it follows your cursor
  across multiple monitors either way.
- **Talks** — occasional witty speech bubbles grounded in your real activity
  ("👀 payments-api needs you", "💥 web broke", "🔥 3 agents cooking",
  "🔥 90-min flow", "☀️ back at it"). Cooldown-gated so it delights, not nags;
  silenceable from the tray.
- **Beeline** — when one agent is waiting on you, a single click jumps straight to
  the exact terminal pane it's blocked in (iTerm2 / Terminal / tmux).

**The game**
- **100 levels** earned by real usage — every Claude Code session that runs at
  least one prompt is XP. A front-loaded curve means the first unlocks come fast.
- **11 unlockable characters** — Spark, Blobby, Whiskers, Bolt, Boo, Rusty, Luna,
  Prism, Ember, Nova, Sovereign — each unlocking at a higher level. Pick any you've
  unlocked; every one animates through all the moods.

**The companion panel** (click the pet)
- **Now Playing** — Spotify album art, title, artist, and prev / play-pause / next
  controls (auto-hides when Spotify is closed).
- **Battery** — Apple-Watch-style rings for this Mac *and* every connected
  Bluetooth device (AirPods, mouse, keyboard…), charge-colored with a charging bolt.
- **Activity** — a worst-first roster of your live Claude sessions (which repo,
  what it's doing in plain English, blocked on what) plus git status, with a
  per-row "Go →" to jump to that terminal.
- **Characters** — the unlock grid; pick your character, see your level + progress.

**Awareness & etiquette**
- **Sees more than Claude** — an in-process **git watcher** (dirty / ahead) and
  **battery** feed the board too, capped so background signals never hijack the face.
- **Notification governor** — the one channel that pierces fullscreen is rationed
  (dedupe + cooldown + **Mute** / **Snooze**, persisted across relaunch).
- **Redaction** — secrets, tokens, PANs, and inline credentials are scrubbed from
  everything shown or notified.

**Window behavior**
- **Visible everywhere** — floats above all windows, across every Space, survives
  Stage Manager, and floats over other apps' native fullscreen (a non-activating
  `NSPanel`, the technique Spotlight / Raycast use).
- **Multi-monitor** — follows the screen your cursor is on; self-heals if it ever
  ends up off-screen.
- **Menu-bar app** — no Dock icon (that's what enables the fullscreen overlay).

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

To keep it running at login and grant notification permission, see
**[`docs/autostart/README.md`](docs/autostart/README.md)**.

## Tray menu

The buddy is an **accessory app — no Dock icon** (that's what lets it float over
fullscreen and survive Stage Manager). Everything lives in its **menu-bar icon**:

- **Character & Level…** — open the companion panel.
- **Hide pet / Show pet** — hide the pet off-screen while the app keeps running.
- **Make immovable / Make movable** — stop or resume the autonomous walking.
- **Quiet the pet** — toggle the speech bubbles.
- **Mute / unmute notifications**, **Snooze notifications 30 min**.
- **Quit**. (If it's ever unresponsive: `pkill -f "MacOS/tauri-app"`.)

## Wiring it to Claude Code

Install the hooks so Claude Code streams lifecycle events to the buddy:

```sh
./docs/hooks/install-hooks.sh
```

It idempotently wires a fail-open forwarder
([`docs/hooks/buddy-hook.sh`](docs/hooks/buddy-hook.sh)) into `~/.claude/settings.json`
for all lifecycle events (`SessionStart`, `UserPromptSubmit`, `PreToolUse`,
`PostToolUse`, `PostToolUseFailure`, `Notification`, `PermissionRequest`, `Stop`,
`StopFailure`, `SubagentStart/Stop`, `PreCompact`, `SessionEnd`). See
[`docs/hooks/README.md`](docs/hooks/README.md).

You can also drive it manually from anything:

```sh
# a transient Claude-style event
curl -s -XPOST 127.0.0.1:4991/event -H 'content-type: application/json' \
  -d '{"type":"Notification","payload":{"session_id":"s1","cwd":"'"$PWD"'","notification_type":"permission_prompt","message":"Allow Bash?"}}'

# a latched status "thing" (git/CI/system/…)
curl -s -XPOST 127.0.0.1:4991/status -H 'content-type: application/json' \
  -d '{"source":"ci","key":"main","line":"build red","severity":"alert","ttl_ms":60000}'
```

## How it works

A Rust [`axum`](https://github.com/tokio-rs/axum) HTTP listener runs on
`127.0.0.1:4991` (override with `BUDDY_PORT`) with two verbs:

- **`POST /event`** — the dense, transient Claude stream. Each event is classified
  (`Notification/permission_prompt → beckon`, `PostToolUseFailure/StopFailure →
  concerned`, tool events → focused, `Stop → happy`, …), redacted, and folded into
  a **per-session, worst-first** view that drives the face and the activity roster.
  `UserPromptSubmit` also counts toward the level game.
- **`POST /status`** — latched "things" from any source (git, battery, CI, …),
  keyed by `source:key` and living until their `ttl` expires. Each source is capped
  on a shared severity ladder so background signals inform without hijacking the pet.

Settings (character, name, level, mute/snooze, movable, talks, hidden) persist to
`config.json` in the app config dir. Battery comes from `pmset` + `system_profiler`,
Spotify from AppleScript (`osascript`), git from the repos of your live sessions.
The core (mood fold, level curve, redaction, parsers, walk math) is pure and
unit-tested; native window behavior lives in `src-tauri/src/lib.rs`.

## Permissions

macOS will prompt once, the first time each is used:
- **Notifications** — click **Allow** (or System Settings → Notifications).
- **Automation → Spotify** — to read/control now-playing.
- **Automation → your terminal** — for click-to-beeline.

## Troubleshooting

- **Not floating over a fullscreen app?** Run the **built `.app`**, not `pnpm tauri
  dev` — the overlay relies on the bundled accessory app.
- **Pet not visible?** It self-recovers within ~1s if off-screen; otherwise use the
  menu-bar **Show pet**, or check it isn't hidden. A relaunch always re-centers it.
- **No Spotify widget?** It only appears while Spotify is running and playing; allow
  the Automation prompt the first time.
- **Gatekeeper blocks first launch** (unsigned) — right-click the app → Open, or run
  the `xattr -dr com.apple.quarantine …` line above.
- **Can't find it to quit** — use the **menu-bar icon**, not the Dock.

## Development

```sh
pnpm tauri dev                 # fast iteration (notifications unreliable in dev)
cd src-tauri && cargo test     # 62 unit tests for the core logic
pnpm build                     # bundle the frontend (src/, vanilla JS + Vite)
```

Frontend lives in `src/`; the Rust backend in `src-tauri/src/` (`state`, `fleet`,
`game`, `battery`, `spotify`, `watchers`, `redact`, `server`, `config`).

## Design docs

- Specs: [`docs/superpowers/specs/`](docs/superpowers/specs/)
- Plans: [`docs/superpowers/plans/`](docs/superpowers/plans/)

## Status

Actively evolving. Core logic is unit-tested (62 tests) and frontend rendering is
verified with Playwright; native window behavior (transparency, fullscreen overlay,
walking, drag, notifications) is macOS-specific and best confirmed by running the app.
