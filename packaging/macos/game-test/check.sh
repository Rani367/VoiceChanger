#!/bin/bash
# Tries "Game Mode Test.app" without a person: a small window behind the others, no full screen, no sound. It checks that
# the test comes to its end, that Escape and Command-Q work, and that nothing goes on afterwards, whatever is stopped or
# killed on the way. About three minutes. Ends with 1 if anything is wrong.
#
#   ./check.sh [APP]
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
app="${1:-$(cd "$here/../../.." && pwd)/out/game-test/Game Mode Test.app}"
[ -d "$app" ] || { echo "no app at $app; run build.sh" >&2; exit 1; }
result="$(dirname "$app")/Game Mode Test rehearsal.txt"
window="$app/Contents/MacOS/game-mode-test"
behind="$app/Contents/Helpers/Voice Behind Game.app/Contents/MacOS/voice-behind-game"
wrong=0

pid_of() { ps -axo pid=,command= | awk -v p="$1" 'substr($0, index($0, $2), length(p)) == p { print $1; exit }'; }
gone() { [ -z "$(pid_of "$window")" ] && [ -z "$(pid_of "$behind")" ]; }
# within SECONDS command...
within() {
  local end=$((SECONDS + $1))
  shift
  until "$@"; do [ "$SECONDS" -lt "$end" ] || return 1; sleep 0.2; done
}
check() {
  local what="$1"
  shift
  if "$@"; then echo "  ok     $what"; else echo "  WRONG  $what"; wrong=1; fi
}
start() {
  # It would take time from the game, and measure something else.
  [ "$(notifyutil -g com.apple.system.console_mode_changed | awk '{ print $2 }')" = 0 ] || { echo "somebody plays a game in full screen; not now" >&2; exit 1; }
  rm -f "$result"
  open -g -n "$app" --args --rehearse "$@"
}
says() { tail -1 "$result" 2>/dev/null | grep -q "$1"; }
rows() { [ "$(grep ' of [0-9]* .*%' "$result" 2>/dev/null | wc -l)" -ge "$1" ]; }
measuring() { rows 2; }
no_behind() { [ -z "$(pid_of "$behind")" ]; }

gone || { echo "it is running already" >&2; exit 1; }

echo "Escape in the middle"
start --press escape@14
check "it began to measure" within 40 rows 1
check "nothing is left" within 30 gone

echo "Command-Q in the middle"
start --press quit@14
check "it began to measure" within 40 rows 1
check "nothing is left" within 30 gone

echo "the window is killed"
start
check "it measures" within 60 measuring
kill -9 "$(pid_of "$window")"
check "the program behind it ends as well" within 3 gone

echo "the program behind the game hangs"
start
check "it measures" within 60 measuring
kill -STOP "$(pid_of "$behind")"
check "it is ended" within 9 no_behind
check "the file says so" within 5 grep -q "hung and was stopped" "$result"
check "nothing is left" within 25 gone

echo "the whole test"
began=$SECONDS
start
check "it comes to an end" within 130 gone
took=$((SECONDS - began))
check "in two minutes ($took s)" [ "$took" -le 120 ]
check "every way was measured" rows 11
check "the last line is the answer" says "^RESULT: "
cat "$result"
exit "$wrong"
