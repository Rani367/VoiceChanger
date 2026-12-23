#!/bin/bash
# Checks an app that bundle.sh made, without opening a window or using sound. Ends with 1 if anything
# is wrong.
#
#   ./check.sh [--no-models] [APP]
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=common.sh
. "$here/common.sh"
models=1
if [ "${1:-}" = --no-models ]; then models=0; shift; fi
app="${1:-$root/out/$NAME.app}"
inside="$app/Contents"
[ -d "$inside" ] || fail "no app at $app"
scratch="$(mktemp -d)"
trap 'rm -rf "${scratch:?}"' EXIT

wrong=0
# check "what should be true" command...
check() {
  local what="$1"
  shift
  if "$@" > /dev/null 2>&1; then echo "  ok     $what"; else echo "  WRONG  $what"; wrong=1; fi
}
is() { [ "$1" = "$2" ]; }
none() { [ -z "$1" ]; }
value() { plutil -extract "$1" raw -o - "${2:-$inside/Info.plist}" 2>/dev/null; }

echo "$app"
check "Info.plist is well formed" plutil -lint -s "$inside/Info.plist"
check "nothing in it was left to fill in" none "$(grep '@[A-Z]*@' "$inside/Info.plist")"
check "name: $NAME" is "$(value CFBundleDisplayName)" "$NAME"
check "identifier: $ID" is "$(value CFBundleIdentifier)" "$ID"
check "version: $version" is "$(value CFBundleShortVersionString)" "$version"
check "says why it needs the microphone" test -n "$(value NSMicrophoneUsageDescription)"
check "gives large memory back at once" is "$(value LSEnvironment.MallocLargeCache)" 0
check "never the default for sound files" is "$(value CFBundleDocumentTypes.0.LSHandlerRank)" Alternate

program="$inside/MacOS/$(value CFBundleExecutable)"
library="$inside/Frameworks/libonnxruntime.dylib"
check "program is there" test -x "$program"
check "program and library run on Apple chips" is "$(lipo -archs "$program" | tr ' ' '\n' | grep -c arm64)$(lipo -archs "$library" | tr ' ' '\n' | grep -c arm64)" 11
# Anything else would be missing on another Mac.
foreign="$(otool -L "$program" "$library" | grep '^	' | grep -vE '^	(/System/Library/|/usr/lib/|@rpath/libonnxruntime)')"
check "both need only what macOS has${foreign:+: $foreign}" none "$foreign"
least="$(otool -l "$program" | awk '/LC_BUILD_VERSION/ { found = 1 } found && /minos/ { print $2; exit }')"
check "program built for macOS $(value LSMinimumSystemVersion) (it says $least)" is "$least" "$(value LSMinimumSystemVersion)"
check "nothing in it reports to Microsoft" none "$(strings -a "$program" "$library" | grep -m1 -E 'events\.data\.microsoft|OneCollector')"
# tools/onnxruntime/folders.patch: without it, networks that open at the same moment can get each other's weights.
check "networks that open together keep their own weights" none "$(nm -u "$library" 2>/dev/null | grep -m1 '_dirname$')"
check "no path of a home folder in the program" none "$(strings -a "$program" | grep -m1 -F "$HOME/")"

check "icon can be read" iconutil -c iconset -o "$scratch/a.iconset" "$inside/Resources/AppIcon.icns"
check "icon has all ten sizes" is "$(find "$scratch/a.iconset" -name '*.png' | wc -l | tr -d ' ')" 10

driver="$inside/Resources/VoiceChangerMic.driver"
check "microphone is ours" is "$(value CFBundleIdentifier "$driver/Contents/Info.plist")" dev.voicechanger.audio.driver
check "microphone runs on Apple and Intel" is "$(lipo -archs "$driver/Contents/MacOS/VoiceChangerMic" | wc -w | tr -d ' ')" 2
check "microphone is signed" codesign --verify --strict "$driver"
check "app is signed, and nothing changed since" codesign --verify --strict --deep "$app"
check "signature carries the identifier" is "$(codesign -dv "$app" 2>&1 | sed -n 's/^Identifier=//p')" "$ID"

if [ "$models" -eq 1 ]; then
  damaged="$(model_files | while read -r engine file _ sum; do
    echo "$sum  $inside/Resources/models/$engine/$file" | shasum -a 256 --status -c - 2>/dev/null || echo "$engine/$file"
  done)"
  check "$(model_files | wc -l | tr -d ' ') model files are complete${damaged:+: $damaged}" none "$damaged"
  check "no other files among the models" is "$(find "$inside/Resources/models" -type f | wc -l)" "$(model_files | wc -l)"
  check "the app finds all its parts" "$program" --self-test --data "$scratch/data"
fi
if [ "$wrong" -eq 0 ]; then echo "all is well"; else echo "not ready"; fi
exit "$wrong"
