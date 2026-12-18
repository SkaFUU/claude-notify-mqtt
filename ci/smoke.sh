#!/usr/bin/env bash
# Smoke test on Linux/macOS against the local test broker:
#   1. hook-only mode: `test done` without tray program
#   2. hook-only mode: hook event -> detached sender
#   3. tray program (if built with tray): test via the Unix socket, quit
# usage: ci/smoke.sh <binary> <testbroker binary> [tray]
set -euo pipefail
BIN="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
BROKER="$2"
TRAY="${3:-}"
WORK="$(mktemp -d)"
export CLAUDE_NOTIFY_DIR="$WORK/cfg"
export CLAUDE_NOTIFY_INSTANCE=ci
export CLAUDE_NOTIFY_PCNAME=CI
export LANG=en_US.UTF-8
LOG="$WORK/broker.log"

"$BROKER" 18830 > "$LOG" 2>&1 &
BPID=$!
trap 'kill $BPID 2>/dev/null || true; [ -n "${TPID:-}" ] && kill $TPID 2>/dev/null || true' EXIT
sleep 1

"$BIN" config set host=127.0.0.1 port=18830 user=test direct=true done_min=0 > /dev/null
echo -n "test123" | "$BIN" config password
"$BIN" config show > "$WORK/show.txt"
grep -q '"password": "\*\*\*\*\*\*\*\*"' "$WORK/show.txt"
# a closed pipe must not crash the program
"$BIN" config show | head -n 1 > /dev/null
[ "$(stat -c %a "$CLAUDE_NOTIFY_DIR/config.json" 2>/dev/null || stat -f %Lp "$CLAUDE_NOTIFY_DIR/config.json")" = "600" ]

fail() { echo "FAIL: $*"; echo "--- broker log"; cat "$LOG"; exit 1; }

# 1) test message without tray program
"$BIN" test done | tee "$WORK/out1.txt"
grep -q '^OK:' "$WORK/out1.txt" || fail "test (direct)"
grep -q 'claude_notify_mqtt/ci_ci/event .*"event_type":"done"' "$LOG" || fail "no event (direct test)"
grep -q 'homeassistant/event/claude_notify_mqtt_ci_ci/event/config' "$LOG" || fail "no discovery"

# 2) hook event -> detached direct sender
echo '{"session_id":"s1","cwd":"/tmp/my-project","last_assistant_message":"Smoke test finished. More."}' | "$BIN" hook stop
for _ in $(seq 1 50); do grep -q '"text":"Smoke test finished."' "$LOG" && break; sleep 0.2; done
grep -q 'event .*"project":"my-project".*"text":"Smoke test finished."' "$LOG" || fail "hook-only event"

# 2b) permission hook: no output when not away; when away: request, then away off -> closed, no decision
PJ='{"session_id":"s2","cwd":"/tmp/my-project","tool_name":"Bash","tool_input":{"command":"ls"}}'
"$BIN" config set remote_answer=true away=false answer_wait_s=30 > /dev/null
[ -z "$(echo "$PJ" | "$BIN" hook permission)" ] || fail "permission hook answered while not away"
QJ='{"session_id":"s2","cwd":"/tmp/my-project","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Q?","header":"H","multiSelect":false,"options":[{"label":"A","description":""},{"label":"B","description":""}]}]}}'
[ -z "$(echo "$QJ" | "$BIN" hook question)" ] || fail "question hook answered while not away"
[ -z "$(echo '{"session_id":"s2","cwd":"/tmp/my-project","last_assistant_message":"x"}' | "$BIN" hook continue)" ] || fail "continue hook answered while not away"
"$BIN" config set away=true > /dev/null
echo "$PJ" | "$BIN" hook permission > "$WORK/perm.txt" &
PPID2=$!
for _ in $(seq 1 50); do grep -q '/request .*"kind":"permission"' "$LOG" && break; sleep 0.2; done
grep -q 'ci_ci/request .*"kind":"permission".*"actions"' "$LOG" || fail "no permission request"
"$BIN" config set away=false > /dev/null
wait $PPID2
[ -s "$WORK/perm.txt" ] && fail "permission hook decided without an answer"
for _ in $(seq 1 25); do grep -q '/request .*"kind":"closed"' "$LOG" && break; sleep 0.2; done
grep -q 'ci_ci/request .*"kind":"closed"' "$LOG" || fail "no closed message"
"$BIN" config set remote_answer=false > /dev/null

# 3) tray program
if [ "$TRAY" = "tray" ]; then
  "$BIN" > "$WORK/tray.log" 2>&1 &
  TPID=$!
  sleep 4 # start, connect, discovery
  kill -0 $TPID || { cat "$WORK/tray.log"; fail "tray program exited"; }
  "$BIN" test waiting | tee "$WORK/out2.txt"
  grep -q 'running tray program' "$WORK/out2.txt" || { cat "$WORK/tray.log"; fail "test did not go through the tray program"; }
  # slow runners: the tray may still be connecting – wait up to 15 s
  for _ in $(seq 1 75); do grep -q 'event .*"event_type":"waiting"' "$LOG" && break; sleep 0.2; done
  grep -q 'event .*"event_type":"waiting"' "$LOG" || { cat "$WORK/tray.log"; fail "tray event"; }
  "$BIN" quit
  for _ in $(seq 1 25); do kill -0 $TPID 2>/dev/null || break; sleep 0.2; done
  kill -0 $TPID 2>/dev/null && fail "tray did not quit"
  grep -q 'ci_ci/availability offline' "$LOG" || fail "no offline on quit"
  TPID=
fi
echo "SMOKE OK"
