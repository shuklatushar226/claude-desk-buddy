#!/usr/bin/env bash
# buddy-hook.sh — forwards every wired Claude Code hook event to claude-desk-buddy.
#
# Wired by install-hooks.sh as the SAME command for every hook event (no
# positional argument). The event type is derived from `hook_event_name` in
# the hook's own stdin JSON payload.
#
# Fail-open, non-blocking: this script must never delay or fail Claude Code,
# even if the buddy daemon is not running. The POST is fired in a backgrounded
# subshell and the script exits 0 immediately without waiting for it.

input="$(cat)"
[ -n "$input" ] || input='{}'

HAVE_JQ=0
command -v jq >/dev/null 2>&1 && HAVE_JQ=1

# --- derive TYPE from hook_event_name --------------------------------------
TYPE=""
if [ "$HAVE_JQ" = "1" ]; then
  TYPE="$(printf '%s' "$input" | jq -r '.hook_event_name // "Unknown"' 2>/dev/null)"
elif command -v /usr/bin/python3 >/dev/null 2>&1; then
  TYPE="$(printf '%s' "$input" | /usr/bin/python3 -c '
import sys, json
try:
    data = json.load(sys.stdin)
    print(data.get("hook_event_name", "Unknown"))
except Exception:
    print("Unknown")
' 2>/dev/null)"
fi
[ -n "$TYPE" ] || TYPE="Unknown"

# --- capture terminal identity, for a later "jump to this terminal" -------
# The hook's own stdin is the JSON pipe (consumed by `cat` above), so `tty`
# would just report "not a tty". Read the controlling terminal of the parent
# (the shell/process running Claude Code) instead — yields e.g. /dev/ttys003,
# matching Terminal.app's tty.
TTY_VAL="$(ps -o tty= -p "$PPID" 2>/dev/null | tr -d '[:space:]')"
case "$TTY_VAL" in
  ""|"?"|"??"|"-") TTY_VAL="" ;;
  /dev/*) ;;
  *) TTY_VAL="/dev/$TTY_VAL" ;;
esac

if [ "$HAVE_JQ" = "1" ]; then
  TERM_JSON="$(jq -cn --arg iterm "${ITERM_SESSION_ID:-}" --arg tmux "${TMUX_PANE:-}" --arg tty "$TTY_VAL" \
    '{iterm: $iterm, tmux: $tmux, tty: $tty}' 2>/dev/null)"
  TYPE_JSON="$(jq -cn --arg t "$TYPE" '$t' 2>/dev/null)"
else
  # Minimal JSON string escaping without jq/python (backslash, quote, newline).
  esc() { printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' | tr '\n' ' '; }
  TERM_JSON="{\"iterm\":\"$(esc "${ITERM_SESSION_ID:-}")\",\"tmux\":\"$(esc "${TMUX_PANE:-}")\",\"tty\":\"$(esc "$TTY_VAL")\"}"
  TYPE_JSON="\"$(esc "$TYPE")\""
fi
[ -n "$TERM_JSON" ] || TERM_JSON='{"iterm":"","tmux":"","tty":""}'
[ -n "$TYPE_JSON" ] || TYPE_JSON='"Unknown"'

# --- build the POST body, embedding the raw stdin JSON verbatim as payload -
# $input is passed as an *argument* to the %s placeholder (never interpolated
# into the format string itself), so any literal `%` in the hook JSON can't
# be misread as a printf conversion.
BODY="$(printf '{"type":%s,"source":"claude-code","term":%s,"payload":%s}' "$TYPE_JSON" "$TERM_JSON" "$input")"

# --- fail-open, non-blocking dispatch ---------------------------------------
( curl -s -m 1 -X POST "http://127.0.0.1:${BUDDY_PORT:-4991}/event" \
    -H 'content-type: application/json' \
    -d "$BODY" >/dev/null 2>&1 & )
exit 0
