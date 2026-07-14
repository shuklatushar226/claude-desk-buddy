# Claude Code Hook Wiring

This directory contains `buddy-hook.sh`, a small shell script that forwards Claude Code lifecycle events to the claude-desk-buddy daemon.

## Overview

The buddy runs an HTTP listener on `127.0.0.1:4991` (port configurable via `BUDDY_PORT` env var) that accepts `POST /event` with a JSON body:

```json
{
  "type": "SessionStart|ToolActive|Stop|Unknown|...",
  "source": "claude-code"
}
```

The hook script wraps this interface so Claude Code's built-in hooks can send events without maintaining a separate client library.

## Installation

Add the following to your `~/.claude/settings.json` in the `hooks` section, using the **absolute path** to the script:

```json
{
  "hooks": {
    "SessionStart": [{ "hooks": [{ "type": "command", "command": "/Users/tushar.shukla/claude-desk-buddy/docs/hooks/buddy-hook.sh SessionStart" }] }],
    "PreToolUse":   [{ "hooks": [{ "type": "command", "command": "/Users/tushar.shukla/claude-desk-buddy/docs/hooks/buddy-hook.sh ToolActive" }] }],
    "Stop":         [{ "hooks": [{ "type": "command", "command": "/Users/tushar.shukla/claude-desk-buddy/docs/hooks/buddy-hook.sh Stop" }] }]
  }
}
```

## Event Mapping

| Claude Code Hook | Buddy Event Type | Meaning |
|---|---|---|
| `SessionStart` | `SessionStart` | A new Claude Code session began |
| `PreToolUse` | `ToolActive` | Claude Code is about to call a tool |
| `Stop` | `Stop` | Claude Code session ended |

## Fail-Open Behavior

The hook uses `curl -s -m 1 ... || true` to ensure it **never blocks or fails Claude Code**, even if:

- The buddy daemon is not running
- The buddy is listening on a different port
- The network is unreachable

The `-m 1` flag times out after 1 second, and `|| true` suppresses any error. Claude Code will continue normally whether the POST succeeds or not.

## Port Configuration

By default, the script POSTs to `http://127.0.0.1:4991/event`. To use a different port, set the `BUDDY_PORT` environment variable:

```bash
# Run buddy on a different port
BUDDY_PORT=5000 ./buddy-hook.sh Stop
```

Claude Code does not pass environment variables to hooks by default, so if you need a custom port, you must either:
1. Export it globally in your shell profile, or
2. Create a wrapper script that sets `BUDDY_PORT` before calling `buddy-hook.sh`

## Error Events

Error events (e.g., build/test failures) are intended to be POSTed by the component that detects them (e.g., a CI integration, test runner, or editor build watcher). They are **out of v1 hook scope** because Claude Code has no built-in hook for errors—only for lifecycle events (SessionStart/PreToolUse/Stop).

Future versions may add a PostToolUse hook or a matcher pattern to emit Error events automatically; for now, error forwarding must be:
- Sent manually via `curl` by the user or script, or
- Integrated by a separate tool with access to your build/test output

## Testing

To verify the hook works, first start the buddy (e.g., `pnpm tauri dev` if running from source), then:

```bash
./docs/hooks/buddy-hook.sh Stop
```

You should see the buddy's mood animation change (spark hops to happy). If the buddy is not running, the script exits silently with no error (fail-open behavior).

## Troubleshooting

**Hook is called but buddy doesn't receive events:**
- Verify the buddy is running on the expected port: `lsof -i :4991` or `netstat -an | grep 4991`
- Check that the absolute path in `~/.claude/settings.json` matches the location of `buddy-hook.sh`
- Try running the hook manually: `/path/to/buddy-hook.sh SessionStart`
- Check the buddy's logs for POST request logs

**Claude Code is hanging after adding hooks:**
- This should not happen due to the `-m 1` timeout and `|| true`. If it does, verify you're using the script from this directory (not a modified version).
- Remove the hook from `~/.claude/settings.json` and restart Claude Code.

**Hook script permission denied:**
- Ensure the script is executable: `chmod +x /Users/tushar.shukla/claude-desk-buddy/docs/hooks/buddy-hook.sh`
