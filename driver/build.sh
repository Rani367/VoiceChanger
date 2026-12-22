#!/bin/bash
# Builds and ad-hoc signs build/VoiceChangerMic.driver. Needs only the Command Line Tools and changes
# nothing outside this folder.
#
#   ./build.sh                 universal release build
#   ./build.sh DIR FLAGS...    native build into DIR with extra compiler flags (used by test.sh)
set -euo pipefail
cd "$(dirname "$0")"

out="${1:-build}"
shift || true
if [ $# -eq 0 ]; then
  flags=(-O2 -arch arm64 -arch x86_64)
else
  flags=("$@")
fi

bundle="$out/VoiceChangerMic.driver"
# A fresh bundle every time: macOS kills processes that use a signed file changed in place.
rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS"
clang -std=c11 -Wall -Wextra -Werror -mmacosx-version-min=13.0 -fvisibility=hidden -fstack-protector-strong \
  "${flags[@]}" -bundle VoiceChangerMic.c -framework CoreAudio -framework CoreFoundation \
  -o "$bundle/Contents/MacOS/VoiceChangerMic"
cp Info.plist "$bundle/Contents/Info.plist"
plutil -lint -s "$bundle/Contents/Info.plist"
codesign --force --sign - "$bundle" 2>/dev/null
codesign --verify --strict "$bundle"
echo "built $PWD/$bundle ($(lipo -archs "$bundle/Contents/MacOS/VoiceChangerMic"), ad-hoc signed)"
