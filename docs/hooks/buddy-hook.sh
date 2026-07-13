#!/usr/bin/env bash
# Forwards a Claude Code hook event to claude-desk-buddy.
# Usage in settings.json hooks: buddy-hook.sh <EVENT_TYPE>
# Reads the hook JSON on stdin (ignored for v1); sends a typed event.
TYPE="${1:-Unknown}"
PORT="${BUDDY_PORT:-4991}"
curl -s -m 1 -X POST "http://127.0.0.1:${PORT}/event" \
  -H 'content-type: application/json' \
  -d "{\"type\":\"${TYPE}\",\"source\":\"claude-code\"}" >/dev/null 2>&1 || true
