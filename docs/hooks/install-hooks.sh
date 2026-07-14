#!/usr/bin/env bash
# install-hooks.sh — idempotently wires claude-desk-buddy's buddy-hook.sh
# into every Claude Code hook event in ~/.claude/settings.json.
#
# - Preserves every hook group that is NOT a buddy-hook.sh command (e.g. the
#   AI Watchman hook, or anything else already configured).
# - Removes any stale/old-form buddy-hook.sh entry (including the previous
#   positional-argument form, e.g. "buddy-hook.sh SessionStart") and replaces
#   it with exactly one up-to-date, argument-free entry per event.
# - Backs up the existing settings.json before writing anything.
# - Safe to run repeatedly: a second run produces byte-identical output.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
HOOK_CMD="${SCRIPT_DIR}/buddy-hook.sh"

SETTINGS_FILE="$HOME/.claude/settings.json"
BACKUP_FILE="${SETTINGS_FILE}.bak"

if ! command -v jq >/dev/null 2>&1; then
  echo "error: jq is required to install claude-desk-buddy's hooks." >&2
  echo "       Install it (e.g. 'brew install jq') and re-run this script." >&2
  exit 1
fi

if [ ! -x "$HOOK_CMD" ]; then
  echo "warning: $HOOK_CMD is not executable yet; run: chmod +x $HOOK_CMD" >&2
fi

# Every hook event the buddy reacts to.
EVENTS=(
  SessionStart
  SessionEnd
  UserPromptSubmit
  PreToolUse
  PostToolUse
  PostToolUseFailure
  Notification
  PermissionRequest
  Stop
  StopFailure
  SubagentStart
  SubagentStop
  PreCompact
)
EVENTS_JSON="$(printf '%s\n' "${EVENTS[@]}" | jq -R . | jq -s .)"

mkdir -p "$(dirname "$SETTINGS_FILE")"

if [ ! -f "$SETTINGS_FILE" ]; then
  echo "{}" > "$SETTINGS_FILE"
fi

cp "$SETTINGS_FILE" "$BACKUP_FILE"

MERGED="$(jq \
  --arg cmd "$HOOK_CMD" \
  --argjson events "$EVENTS_JSON" \
  '
  .hooks = (.hooks // {})
  | .hooks as $h
  | .hooks = (
      reduce $events[] as $ev ($h;
        .[$ev] = (
          # Strip ONLY buddy-hook.sh commands (old positional-arg form or a
          # previously-installed copy) from each group, then drop a group only
          # if it has no commands left — so a non-buddy command co-located in
          # the same group is preserved.
          ( ($h[$ev] // [])
            | map(.hooks = ((.hooks // []) | map(select((.command // "") | test("buddy-hook\\.sh") | not))))
            | map(select((.hooks | length) > 0))
          )
          + [
              if ($ev == "PreToolUse" or $ev == "PostToolUse" or $ev == "PostToolUseFailure")
              then { matcher: ".*", hooks: [ { type: "command", command: $cmd } ] }
              else { hooks: [ { type: "command", command: $cmd } ] }
              end
            ]
        )
      )
    )
  ' "$SETTINGS_FILE")"

printf '%s\n' "$MERGED" > "$SETTINGS_FILE"

echo "claude-desk-buddy hooks installed/updated in $SETTINGS_FILE"
echo "  command wired to all events: $HOOK_CMD"
echo "  events:  ${EVENTS[*]}"
echo "  backup written to: $BACKUP_FILE"
echo "  (all other existing hooks, e.g. AI Watchman, were left untouched)"
