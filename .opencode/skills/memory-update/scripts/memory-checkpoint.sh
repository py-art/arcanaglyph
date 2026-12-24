#!/usr/bin/env bash
# memory-checkpoint.sh — record where the memory scan reached in this session.
#
# Usage:
#   scripts/memory-checkpoint.sh [--agent <agent-id>] [--session <session-id>]
#                                [--harness <name>] [--message <message-id>]
#
# Writes (atomically) the checkpoint JSON described in SKILL.md:
#   ${XDG_STATE_HOME:-$HOME/.local/state}/memanto/checkpoints
#     /<harness>/<project_slug>/<agent_id>/<session_id>.json
#
# project_slug = <git-root basename, lowercase>-<first 8 hex of sha256(abs path)>
# schema_version = 1
#
# Exit codes: 0 = written, 1 = agent/session unresolved or write failed,
#             2 = bad arguments.
set -uo pipefail

AGENT="${MEMANTO_DEFAULT_AGENT_ID:-}"
SESSION="${OPENCODE_SESSION_ID:-}"
HARNESS="opencode"
MESSAGE=""
while [ $# -gt 0 ]; do
  case "$1" in
    --agent) AGENT="${2:-}"; shift ;;
    --session) SESSION="${2:-}"; shift ;;
    --harness) HARNESS="${2:-}"; shift ;;
    --message) MESSAGE="${2:-}"; shift ;;
    *) echo "unknown option: $1 (use --agent/--session/--harness/--message)" >&2; exit 2 ;;
  esac
  shift
done

if [ -z "$AGENT" ] && command -v memanto >/dev/null 2>&1; then
  AGENT="$(memanto status 2>/dev/null | grep -oE 'Agent +[A-Za-z0-9._-]+' | head -1 | awk '{print $2}')"
fi
if [ -z "$AGENT" ] || [ -z "$SESSION" ]; then
  echo "FAIL: agent/session unresolved (pass --agent <id> / --session <id>)" >&2
  exit 1
fi

# Last message id: newest by creation time, so we do not depend on API order.
if [ -z "$MESSAGE" ] && command -v opencode >/dev/null 2>&1; then
  MESSAGE="$(opencode api get "/api/session/${SESSION}/message" 2>/dev/null \
    | jq -r '[.data[]] | sort_by(.time.created) | last | .id // empty' 2>/dev/null)"
fi

ROOT="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
NAME="$(basename "$ROOT" | tr '[:upper:]' '[:lower:]')"
if command -v sha256sum >/dev/null 2>&1; then
  HASH="$(printf '%s' "$ROOT" | sha256sum | cut -c1-8)"
else
  HASH="$(printf '%s' "$ROOT" | shasum -a 256 | cut -c1-8)"
fi
PROJECT_SLUG="${NAME}-${HASH}"

STATE="${XDG_STATE_HOME:-$HOME/.local/state}"
DIR="${STATE}/memanto/checkpoints/${HARNESS}/${PROJECT_SLUG}/${AGENT}"
FILE="${DIR}/${SESSION}.json"
NOW="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

# A failed message-id lookup must not erase progress: keep the previous id.
PREV_MSG=""
if [ -z "$MESSAGE" ] && [ -f "$FILE" ]; then
  PREV_MSG="$(jq -r '.last_message_id // empty' "$FILE" 2>/dev/null)"
fi
if [ -z "$MESSAGE" ]; then
  if [ -n "$PREV_MSG" ]; then
    echo "WARN: last message id unavailable; keeping previous ${PREV_MSG}" >&2
  else
    echo "WARN: last message id unavailable; writing null (next scan starts from the beginning)" >&2
  fi
fi

if ! mkdir -p "$DIR"; then
  echo "FAIL: cannot create ${DIR}" >&2
  exit 1
fi
TMP="${FILE}.tmp.$$"
if ! jq -n \
  --arg harness "$HARNESS" \
  --arg project "$ROOT" \
  --arg agent "$AGENT" \
  --arg session "$SESSION" \
  --arg msg "$MESSAGE" \
  --arg prev "$PREV_MSG" \
  --arg at "$NOW" \
  '{schema_version: 1, harness: $harness, project: $project, agent_id: $agent,
    session_id: $session,
    last_message_id: (if $msg != "" then $msg elif $prev != "" then $prev else null end),
    last_trigger_at: $at}' > "$TMP"; then
  rm -f "$TMP"
  echo "FAIL: cannot serialize checkpoint (jq)" >&2
  exit 1
fi
mv "$TMP" "$FILE" || { rm -f "$TMP"; echo "FAIL: cannot write ${FILE}" >&2; exit 1; }

echo "$FILE"
cat "$FILE"
