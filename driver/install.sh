#!/bin/bash
# Installs the virtual microphone "Voice Changer Mic". Run ./uninstall.sh to remove it.
#
#   ./install.sh             explains, asks, then installs
#   ./install.sh --dry-run   only prints what it would do
set -euo pipefail
cd "$(dirname "$0")"
# shellcheck source=common.sh
. ./common.sh

cat <<TEXT
This installs "$mic_name", a virtual microphone that Discord, Zoom and other apps can select.

What happens:
  * the driver is built from source here and copied to
      $target
  * that is the only file location touched; other audio drivers are left alone
  * the Mac's audio server restarts, so all sound stops for a few seconds.
    Finish calls and recordings first.

macOS asks for your password because this folder belongs to the system.

TEXT
check_target
confirm

./build.sh
source_bundle="$PWD/build/$bundle"
is_ours "$source_bundle" || fail "the build has the wrong identifier"

# Copy next to the old version and swap: changing a loaded driver in place gets its host killed.
# coreaudiod ignores names that do not end in .driver.
staged="$target.new"
if exists "$staged" && ! is_ours "$staged"; then fail "$staged is in the way and not ours"; fi
echo "Administrator commands:"
admin mkdir -p "$hal"
admin rm -rf "$staged"
admin ditto "$source_bundle" "$staged"
[ -n "${VC_TEST_ROOT:-}" ] || admin chown -R root:wheel "$staged"
admin chmod -R u+rwX,go+rX,go-w "$staged"
if exists "$target"; then admin rm -rf "$target"; fi
admin mv "$staged" "$target"
restart_audio

if [ "$dry_run" -eq 1 ]; then exit 0; fi
codesign --verify --strict "$target" || fail "the installed copy is damaged; run ./install.sh again"
[ -n "${VC_TEST_ROOT:-}" ] && { echo "Test installation done."; exit 0; }

echo -n "Waiting for the microphone to appear "
for _ in $(seq 20); do
  if mic_visible; then
    echo
    echo "\"$mic_name\" is ready."
    exit 0
  fi
  echo -n "."
  sleep 1
done
cat <<TEXT

"$mic_name" has not appeared. Restart the Mac and look again; some systems load drivers only then.
If it is still missing, macOS may have refused it. This shows why:
  log show --last 5m --predicate 'eventMessage CONTAINS "VoiceChangerMic"'
./uninstall.sh removes it again.
TEXT
exit 1
