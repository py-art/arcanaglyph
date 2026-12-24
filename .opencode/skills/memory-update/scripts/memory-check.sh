#!/usr/bin/env bash
# memory-check.sh — end-to-end self-test of Memanto memory through the CLI.
#
# Usage:
#   scripts/memory-check.sh --agent <agent-id>  # required unless --any-agent
#   scripts/memory-check.sh --any-agent          # explicitly allow the active agent
#   scripts/memory-check.sh --keep               # keep the probe memory and print its id
#
# Exit codes: 0 = every check passed, 1 = at least one check failed,
#             2 = memanto CLI is not available or bad arguments.
#
# Pinning the expected agent is the default because CLI calls use the GLOBAL
# active agent: with two or three projects open, an unpinned check can write to
# another project's namespace (memanto_agent_<agent_id>). --any-agent is an
# explicit opt-out for a single-project machine. No MCP calls are made.

set -uo pipefail

KEEP=0
ANY_AGENT=0
EXPECTED_AGENT="${MEMANTO_EXPECT_AGENT:-${MEMANTO_DEFAULT_AGENT_ID:-}}"
while [ $# -gt 0 ]; do
  case "$1" in
    --keep) KEEP=1 ;;
    --any-agent) ANY_AGENT=1 ;;
    --agent) EXPECTED_AGENT="${2:-}"; shift ;;
    *) echo "unknown option: $1 (use --keep, --agent <id> or --any-agent)" >&2; exit 2 ;;
  esac
  shift
done

if ! command -v memanto >/dev/null 2>&1; then
  echo "FAIL: memanto CLI not found in PATH" >&2
  exit 2
fi

MARKER="memory-check-$(date +%Y%m%d-%H%M%S)-$$"
TITLE="memory-check probe ${MARKER}"
CONTENT="memory-check probe ${MARKER}: temporary self-test record, safe to forget."
# Project slug from the git root, never hard-coded: this skill is portable.
PROJECT_SLUG="$(basename "$(git rev-parse --show-toplevel 2>/dev/null || pwd)" | tr '[:upper:]' '[:lower:]')"
TAGS="project_${PROJECT_SLUG},topic_memanto-setup,kind_test,memory-check"

FAILS=0
pass() { printf '[PASS] %s\n' "$1"; }
fail() { printf '[FAIL] %s\n' "$1"; FAILS=$((FAILS + 1)); }
info() { printf '[info] %s\n' "$1"; }

extract_id() { grep -oE 'Memory ID: [0-9a-f-]{36}' | head -1 | awk '{print $3}'; }
list_ids() { grep -oE 'ID: [0-9a-f-]{36}' | awk '{print $2}'; }

echo "=== Memanto memory check ==="

# 0. Environment: which agent and backend are active right now.
STATUS_OUT="$(memanto status 2>&1)"
AGENT="$(printf '%s\n' "$STATUS_OUT" | grep -oE 'Agent +[A-Za-z0-9._-]+' | head -1 | awk '{print $2}')"
BACKEND="$(printf '%s\n' "$STATUS_OUT" | grep -oE 'Backend +[A-Za-z0-9._-]+' | head -1 | awk '{print $2}')"
info "agent: ${AGENT:-unknown}"
info "backend: ${BACKEND:-unknown}"
info "project tag: project_${PROJECT_SLUG}"

if ! printf '%s\n' "$STATUS_OUT" | grep -qi 'online'; then
  fail "memanto backend is not reported online"
  echo "RESULT: FAIL"
  exit 1
fi

if [ -n "$EXPECTED_AGENT" ]; then
  if [ "$AGENT" = "$EXPECTED_AGENT" ]; then
    pass "active agent matches ${EXPECTED_AGENT}"
  else
    fail "active agent is '${AGENT:-unknown}', expected '${EXPECTED_AGENT}' (run: memanto agent activate ${EXPECTED_AGENT})"
    echo "RESULT: FAIL"
    exit 1
  fi
elif [ "$ANY_AGENT" -eq 1 ]; then
  info "--any-agent: writes go to the active agent '${AGENT:-unknown}'"
else
  fail "expected agent not set; pass --agent <id> (or --any-agent to allow the active one)"
  echo "RESULT: FAIL"
  exit 1
fi

# 1. Write.
REMEMBER_OUT="$(memanto remember "$CONTENT" --type fact --title "$TITLE" \
  --tags "$TAGS" --confidence 1.0 --provenance observed 2>&1)"
MEM_ID="$(printf '%s\n' "$REMEMBER_OUT" | extract_id)"
if [ -n "$MEM_ID" ]; then
  pass "remember -> ${MEM_ID}"
else
  fail "remember (no memory id in output)"
  printf '%s\n' "$REMEMBER_OUT" | tail -5
  echo "RESULT: FAIL"
  exit 1
fi

# 2. Read it back by the unique marker, with a recent-list fallback.
# Recall is eventually consistent: a just-written memory can take a few
# seconds to appear, so retry before declaring failure.
FOUND_HOW=""
for attempt in 1 2 3 4 5; do
  RECALL_OUT="$(memanto recall "$MARKER" --limit 10 2>&1)"
  if printf '%s\n' "$RECALL_OUT" | grep -q "$MEM_ID"; then
    FOUND_HOW="marker"
    break
  fi
  RECENT_OUT="$(memanto recall --recent --limit 10 2>&1)"
  if printf '%s\n' "$RECENT_OUT" | grep -q "$MEM_ID"; then
    FOUND_HOW="recent fallback, attempt ${attempt}"
    break
  fi
  sleep 2
done
if [ -n "$FOUND_HOW" ]; then
  pass "recall (${FOUND_HOW})"
else
  fail "recall (memory not found by marker or recent list after 5 attempts)"
fi

# 3. Delete (or keep on request).
if [ "$KEEP" -eq 1 ]; then
  info "--keep: probe kept as ${MEM_ID}"
else
  FORGET_OUT="$(memanto forget "$MEM_ID" --force 2>&1)"
  if printf '%s\n' "$FORGET_OUT" | grep -qiE 'deleted|forgot|removed|success'; then
    pass "forget"
  else
    # Some CLI versions are silent on success: judge by absence below.
    info "forget produced no explicit confirmation; verifying absence"
  fi

  # 4. Verify it is really gone. An empty recall list proves nothing: the
  # absence is only meaningful if recall still returns other memories.
  AFTER_OUT="$(memanto recall --recent --limit 20 2>&1)"
  AFTER_IDS="$(printf '%s\n' "$AFTER_OUT" | list_ids)"
  if [ -z "$AFTER_IDS" ]; then
    fail "cannot verify absence: recent recall returned no memories at all"
  elif printf '%s\n' "$AFTER_IDS" | grep -qx "$MEM_ID"; then
    fail "forget (memory still present in recent list)"
  else
    pass "absent after forget"
  fi
fi

if [ "$FAILS" -eq 0 ]; then
  echo "RESULT: PASS"
  exit 0
fi
echo "RESULT: FAIL (${FAILS} check(s))"
exit 1
