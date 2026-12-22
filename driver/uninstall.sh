#!/bin/bash
# Removes the virtual microphone "Voice Changer Mic".
#
#   ./uninstall.sh             explains, asks, then removes
#   ./uninstall.sh --dry-run   only prints what it would do
set -euo pipefail
cd "$(dirname "$0")"
# shellcheck source=common.sh
. ./common.sh

staged="$target.new" # left behind only by an interrupted installation
check_target
if ! is_ours "$target" && ! is_ours "$staged"; then
  echo "\"$mic_name\" is not installed. Nothing to do."
  exit 0
fi

cat <<TEXT
This removes "$mic_name" by deleting
  $target
and nothing else. The Mac's audio server restarts, so all sound stops for a few seconds.
macOS asks for your password because the folder belongs to the system.

TEXT
confirm

echo "Administrator commands:"
if is_ours "$staged"; then admin rm -rf "$staged"; fi
if is_ours "$target"; then admin rm -rf "$target"; fi
restart_audio

if [ "$dry_run" -eq 1 ]; then exit 0; fi
if exists "$target"; then fail "$target is still there"; fi
if [ -n "${VC_TEST_ROOT:-}" ]; then echo "Test removal done."; exit 0; fi
for _ in $(seq 10); do
  sleep 1
  if ! mic_visible; then
    echo "\"$mic_name\" is gone."
    exit 0
  fi
done
echo "The files are gone, but \"$mic_name\" still shows. It disappears when the Mac restarts."
