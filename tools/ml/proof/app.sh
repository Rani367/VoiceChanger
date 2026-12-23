#!/bin/bash
# The real app without a visible window: time to its first picture, then memory and processor at rest. No microphone.
#   app.sh "out/next/Voice Changer.app" SCRATCH [seconds at rest]
# The first of the starts has an empty data folder, as on a new computer; the others know the models already.
set -euo pipefail
program="$1/Contents/MacOS/voice-changer"; mkdir -p "$2"; scratch="$(cd "$2" && pwd -P)"; rest="${3:-60}"
export MallocLargeCache=0
now() { perl -MTime::HiRes=time -e 'printf "%.3f\n", time'; }
start() {
  before="$(now)"
  "$program" --background --quiet --data "$scratch/data" > "$scratch/out.txt" 2>&1 &
  app=$!
  until grep -qs "first picture" "$scratch/data/logs/log.txt"; do sleep 0.005; kill -0 $app || { cat "$scratch/out.txt"; exit 1; }; done
  line="$(grep -h "first picture" "$scratch/data/logs/log.txt" | tail -1)"
  echo "$1: $(echo "$(now) $before" | awk '{ printf "%.0f", 1000 * ($1 - $2) }') ms from the command to the first picture (${line#* the }), load average $(sysctl -n vm.loadavg | cut -d' ' -f2)"
}
# A program leaves its address behind (`name` in crates/app/src/platform/instance.rs). That costs the next start nothing any more;
# it is removed only to leave the folder as it was.
address="$(python3 -c '
import sys
h = 0xcbf29ce484222325
for b in sys.argv[1].encode(): h = (h ^ b) * 0x100000001b3 % 2**64
print(f"dev.voicechanger.app-{h:x}")' "$scratch/data")"
stop() { kill "$app"; wait "$app" 2>/dev/null || true; rm -f "${TMPDIR:-/tmp}/$address" "$scratch/data/logs/"log*.txt; }
rm -f "${TMPDIR:-/tmp}/$address"
rm -rf "${scratch:?}/data"
start "new computer"; stop
cpu() { ps -o cputime= -p "$app" | awk -F: '{ print $1 * 60 + $2 }'; }
settle() {
  sleep 5; quiet=0
  while [ "$quiet" -lt 3 ]; do a="$(cpu)"; sleep 4; quiet="$(echo "$a $(cpu) $quiet" | awk '{ print ($2 - $1 < 0.1) ? $3 + 1 : 0 }')"; done
  echo "  at rest $(echo "$(now) $before" | awk '{ printf "%.0f", $1 - $2 }') s after the start, $(cpu) s of processor time so far"
  a="$(cpu)"; sleep "$rest"; b="$(cpu)"
  echo "  $(echo "$a $b $rest" | awk '{ printf "%.2f s of processor time in %d s", $2 - $1, $3 }'), memory $(footprint -p "$app" 2>/dev/null | grep -m1 -i 'footprint:' | sed 's/.*Footprint: //; s/(.*//')"
}
# The start-up test of a new computer takes half a minute or so.
start "new computer again"; settle; stop
for i in 1 2 3; do start "known computer, start $i"; [ "$i" = 3 ] && settle || sleep 3; stop; done
