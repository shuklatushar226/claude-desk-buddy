# Claude Code Hook Wiring

This directory wires claude-desk-buddy into the **full Claude Code hook stream**, so the buddy can react to everything from a new session starting to a permission prompt needing your attention.

- `buddy-hook.sh` — the single command every hook event runs.
- `install-hooks.sh` — an idempotent installer that wires it into `~/.claude/settings.json`.

## How it works

Claude Code invokes the **same command** for every event:

```
/Users/tushar.shukla/claude-desk-buddy/docs/hooks/buddy-hook.sh
```

There is no positional argument anymore. Claude Code passes the event's full JSON on stdin (every hook payload includes `hook_event_name`, plus common fields like `session_id`, `cwd`, `transcript_path`), and the script derives the event type from that JSON itself:

1. Reads the whole hook payload: `input=$(cat)`.
2. Extracts `hook_event_name` with `jq` (falling back to `/usr/bin/python3` if `jq` isn't installed, and to `"Unknown"` if parsing fails for any reason — this never errors).
3. Captures terminal identity from the hook process's environment (`ITERM_SESSION_ID`, `TMUX_PANE`, `tty`), so the buddy can later support "jump to this terminal".
4. POSTs a JSON envelope to the buddy:

   ```json
   {
     "type": "Notification",
     "source": "claude-code",
     "term": { "iterm": "w0t0p0:...", "tmux": "", "tty": "/dev/ttys003" },
     "payload": { "hook_event_name": "Notification", "session_id": "...", "cwd": "...", "...": "..." }
   }
   ```

   `payload` is the **raw, untouched** hook JSON — nothing is dropped, so the buddy backend can key off any field Claude Code sends, now or in the future.

## Events wired

`install-hooks.sh` wires the same command into all of these:

`SessionStart`, `SessionEnd`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PostToolUseFailure`, `Notification`, `PermissionRequest`, `Stop`, `StopFailure`, `SubagentStart`, `SubagentStop`, `PreCompact`.

The buddy backend (changed separately from this hook script) is expected to bucket these roughly as:

| Bucket | Events | Buddy reaction |
|---|---|---|
| **Needs you** ("beckon") | `Notification`, `PermissionRequest` | Claude is waiting on you — the buddy should actively get your attention. |
| **Alert** | `PostToolUseFailure`, `StopFailure` | Something failed — the buddy should show a concerned/alert state. |
| **Status** | everything else (`SessionStart`, `SessionEnd`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Stop`, `SubagentStart`, `SubagentStop`, `PreCompact`) | Routine lifecycle/progress — the buddy updates its idle mood/animation. |

## Fail-open, non-blocking guarantee

`buddy-hook.sh` is designed so it can **never** slow down or break Claude Code:

- The `curl` call runs with a 1-second timeout (`-m 1`) inside a **backgrounded subshell**: `( curl ... & )`.
- The script calls `exit 0` immediately after backgrounding the request — it does not wait for the POST to finish or succeed.
- Any failure to parse the hook JSON, missing `jq`, or the buddy daemon being down/unreachable degrades gracefully (worst case: `type` is reported as `"Unknown"`, or the event is simply never delivered) — it never surfaces an error to Claude Code and never blocks a hook.

## Installing

```bash
./docs/hooks/install-hooks.sh
```

This requires `jq` (`brew install jq` if you don't have it) and will:

1. Back up your current `~/.claude/settings.json` to `~/.claude/settings.json.bak` (a fixed filename — each run overwrites it with the state from just before that run).
2. Merge in the hook wiring above for all 13 events, using the **absolute path** to `buddy-hook.sh` resolved from this repo.
3. **Preserve every other hook you already have** (e.g. an unrelated "AI Watchman" hook) — only groups whose command references `buddy-hook.sh` are touched.
4. **Replace stale buddy entries** — including the old positional-argument form (`buddy-hook.sh SessionStart`, `buddy-hook.sh ToolActive`, etc. from earlier versions of this wiring) — with the single new argument-free command.
5. Print a summary of what was added/updated and where the backup lives.

It's safe to run more than once: re-running produces byte-identical `settings.json` output (no duplicate hook groups pile up).

If `~/.claude/settings.json` doesn't exist yet, or has no `hooks` key, the installer creates what's needed from scratch.

## Port configuration

By default the hook POSTs to `http://127.0.0.1:4991/event`. Override with `BUDDY_PORT`:

```bash
BUDDY_PORT=5000 ./docs/hooks/buddy-hook.sh </path/to/some/hook-payload.json
```

Claude Code doesn't forward custom environment variables to hooks by default, so a non-default port generally needs to be exported in your shell profile (or baked into a wrapper you point the hook `command` at instead).

## Testing

**Fail-open, with the buddy down:**

```bash
echo '{"hook_event_name":"Notification"}' | BUDDY_PORT=59999 ./docs/hooks/buddy-hook.sh
echo "exit=$?"   # exit=0, returns instantly, no error
```

**Inspecting the emitted body:** point `BUDDY_PORT` at a throwaway local listener (e.g. `python3 -m http.server`, or a one-shot script that dumps the request body) and confirm with `jq .` that `.type`, `.term`, and `.payload` all look right.

**With the real buddy running:**

```bash
echo '{"hook_event_name":"Stop","session_id":"s1"}' | ./docs/hooks/buddy-hook.sh
```

You should see the buddy react. If it's not running, the script exits silently and successfully either way.

## Troubleshooting

**Hook fires but the buddy never reacts:**
- Check the buddy is listening: `lsof -i :4991`.
- Check the installed command's path matches this repo: `jq '.hooks' ~/.claude/settings.json`.
- Run the script manually with a sample payload (see Testing above) and check its exit code and, if needed, a local capture listener.

**Claude Code seems to hang on a hook:**
- This shouldn't happen — `buddy-hook.sh` backgrounds its network call and exits 0 immediately. If you suspect it anyway, verify you're running the committed script unmodified (no added blocking calls).

**Old per-event args (e.g. `SessionStart`, `ToolActive`) show up in logs / behavior looks stale:**
- Re-run `./docs/hooks/install-hooks.sh` — it detects and removes any hook group whose command references `buddy-hook.sh` with the old positional-argument form and replaces it with the current one.

**Permission denied running the scripts:**
- `chmod +x docs/hooks/buddy-hook.sh docs/hooks/install-hooks.sh`
