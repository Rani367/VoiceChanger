#!/bin/bash
# Builds "out/game-test/Game Mode Test.app", which a person starts to see whether the live voice survives behind a game.
# docs/games.md tells what it does. Installs nothing. The app contains the voice models: never upload it.
#
#   ./build.sh
#
# OUT=dir           where it goes, instead of out/game-test
# PROGRAM_FILE=x    pack this program instead of building one
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../common.sh
. "$here/../common.sh"
out="${OUT:-$root/out/game-test}"
name="Game Mode Test"

if [ -n "${PROGRAM_FILE:-}" ]; then
  program="$PROGRAM_FILE"
else
  # The folder and the flags of ../bundle.sh: they keep the path of your home folder out of the program.
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target/bundle}" MACOSX_DEPLOYMENT_TARGET=14.0
  export RUSTFLAGS="--remap-path-prefix=$HOME=home --remap-path-prefix=$root=app" VC_PACKED=1
  (cd "$root" && cargo build --release --locked ${JOBS:+-j "$JOBS"} --package voice-changer --example game_mode)
  program="$CARGO_TARGET_DIR/release/examples/game_mode"
fi
[ -x "$program" ] || fail "no program at $program"
library="$root/vendor/onnxruntime/macos-arm64/libonnxruntime.dylib"
[ -f "$library" ] || fail "no ONNX Runtime library; run tools/onnxruntime/build-macos.sh"

stage="$(mktemp -d "${TMPDIR:-/tmp}/game-mode-test.XXXXXX")"
trap 'rm -rf "${stage:?}"' EXIT
app="$stage/$name.app"
behind="$app/Contents/Helpers/Voice Behind Game.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$behind/Contents/MacOS" "$behind/Contents/Frameworks" "$behind/Contents/Resources/models/rvc"
cp "$here/Info.plist" "$app/Contents/Info.plist"
cp "$here/Behind.plist" "$behind/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist" "$behind/Contents/Info.plist"
cp "$here/../AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
cp "$program" "$app/Contents/MacOS/game-mode-test"
cp "$program" "$behind/Contents/MacOS/voice-behind-game"
cp "$library" "$behind/Contents/Frameworks/libonnxruntime.dylib"
chmod 755 "$behind/Contents/Frameworks/libonnxruntime.dylib"
model_files | while read -r engine file bytes _; do
  [ "$engine" = rvc ] || continue
  from="$root/models/app/$engine/$file"
  [ "$(stat -f %z "$from" 2>/dev/null)" = "$bytes" ] || fail "$from is missing or has another size"
  # On the same disk a clone takes no space and no time.
  cp -c "$from" "$behind/Contents/Resources/models/$engine/$file" 2>/dev/null || cp "$from" "$behind/Contents/Resources/models/$engine/$file"
done
xattr -cr "$app"
codesign --force --sign - "$behind/Contents/Frameworks/libonnxruntime.dylib" 2>/dev/null
codesign --force --sign - "$behind" 2>/dev/null
codesign --force --sign - "$app" 2>/dev/null
codesign --verify --strict --deep "$app"
if strings -a "$app/Contents/MacOS/game-mode-test" | grep -qF "$HOME/"; then fail "the program contains the path of your home folder"; fi

mkdir -p "$out"
rm -rf "${out:?}/$name.app"
mv "$app" "$out/$name.app"

# The graphics processor needs its networks compiled by this very program, or that way would be left out. Without a
# window and without a sound; the first time takes about half a minute.
echo "compiling for the graphics processor"
ORT_DISABLE_TELEMETRY=1 MallocLargeCache=0 "$out/$name.app/Contents/Helpers/Voice Behind Game.app/Contents/MacOS/voice-behind-game" \
  --solo --ways graphics --seconds 2 --cache "$out/cache" | grep -F "graphics processor"
echo "built $out/$name.app"
