#!/bin/bash
# Builds the app for this Mac: "out/Voice Changer.app", complete and signed for local use. Needs the
# Command Line Tools and Rust. Changes nothing outside the project, installs nothing.
#
#   ./bundle.sh                everything, then check.sh
#   ./bundle.sh --no-models    without the voice models (860 MB), to look at the rest
#
# OUT=dir           where the app goes, instead of out/
# PROGRAM_FILE=x    pack this program instead of building one
# VC_ONNXRUNTIME=x  the library that runs the voices, instead of the one in tools/ml/.venv
# SIGN_ID="name"    a code signing certificate from your keychain. Without one the signature is ad hoc,
#                   and macOS asks for the microphone again after every new build.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=common.sh
. "$here/common.sh"

models=1
case "${1:-}" in
  "") ;;
  --no-models) models=0 ;;
  *) echo "usage: $0 [--no-models]" >&2; exit 2 ;;
esac
out="${OUT:-$root/out}"
sign_id="${SIGN_ID:--}"
[ -n "$version" ] || fail "no version in Cargo.toml"

# ---- what goes in ----
if [ -n "${PROGRAM_FILE:-}" ]; then
  program="$PROGRAM_FILE"
else
  # A folder of its own, because these flags would make every other build start over. They keep the
  # path of your home folder, and with it your name, out of the program.
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target/bundle}" MACOSX_DEPLOYMENT_TARGET=14.0
  export RUSTFLAGS="--remap-path-prefix=$HOME=home --remap-path-prefix=$root=app" VC_PACKED=1
  (cd "$root" && cargo build --release --locked --package voice-changer --bin "$PROGRAM")
  program="$CARGO_TARGET_DIR/release/$PROGRAM"
fi
[ -x "$program" ] || fail "no program at $program"

library="${VC_ONNXRUNTIME:-}"
# Never the official build: it reports usage to Microsoft. check.sh looks for that code.
[ -n "$library" ] || library="$root/vendor/onnxruntime/macos-arm64/libonnxruntime.dylib"
[ -f "$library" ] || fail "no ONNX Runtime library; run tools/onnxruntime/build-macos.sh or set VC_ONNXRUNTIME"

# ---- the bundle, made next to its place and exchanged at the end ----
stage="$(mktemp -d "${TMPDIR:-/tmp}/voice-changer.XXXXXX")"
trap 'rm -rf "${stage:?}"' EXIT
app="$stage/$NAME.app"
inside="$app/Contents"
mkdir -p "$inside/MacOS" "$inside/Frameworks" "$inside/Resources/models" "$inside/Resources/licenses"

# A text for the property list, and for the replacing side of sed.
plain() { printf '%s' "$1" | sed -e 's/&/\&amp;/g; s/</\&lt;/g' -e 's/[&|\\]/\\&/g'; }
sed -e "s|@NAME@|$(plain "$NAME")|; s|@PROGRAM@|$(plain "$PROGRAM")|; s|@ID@|$(plain "$ID")|" \
  -e "s|@VERSION@|$version|; s|@COPYRIGHT@|$(plain "$COPYRIGHT")|" "$here/Info.plist" > "$inside/Info.plist"
plutil -lint -s "$inside/Info.plist"
printf 'APPL????' > "$inside/PkgInfo"
cp "$program" "$inside/MacOS/$PROGRAM"
cp "$here/AppIcon.icns" "$inside/Resources/AppIcon.icns"
cp "$library" "$inside/Frameworks/libonnxruntime.dylib"
chmod 755 "$inside/Frameworks/libonnxruntime.dylib"
for f in LICENSE ThirdPartyNotices.txt; do
  cp "$(dirname "$library")/$f" "$inside/Resources/licenses/onnxruntime-$f"
done

"$root/driver/build.sh" "$stage/driver" -O2 -arch arm64 -arch x86_64 > /dev/null
ditto "$stage/driver/VoiceChangerMic.driver" "$inside/Resources/VoiceChangerMic.driver"

if [ "$models" -eq 1 ]; then
  model_files | while read -r engine file bytes _; do
    from="$root/models/app/$engine/$file"
    [ "$(stat -f %z "$from" 2>/dev/null)" = "$bytes" ] || fail "$from is missing or has another size"
    mkdir -p "$inside/Resources/models/$engine"
    # On the same disk a clone takes no space and no time.
    cp -c "$from" "$inside/Resources/models/$engine/$file" 2>/dev/null || cp "$from" "$inside/Resources/models/$engine/$file"
  done
fi

# ---- signature, from the inside out. The driver has its own. ----
xattr -cr "$app"
codesign --force --sign "$sign_id" "$inside/Frameworks/libonnxruntime.dylib" 2>/dev/null
codesign --force --sign "$sign_id" --identifier "$ID" "$app" 2>/dev/null

mkdir -p "$out"
rm -rf "${out:?}/${NAME:?}.app"
mv "$app" "$out/$NAME.app"
echo "built $out/$NAME.app ($(du -sh "$out/$NAME.app" | cut -f1 | tr -d ' '))"
if [ "$models" -eq 1 ]; then "$here/check.sh" "$out/$NAME.app"; else "$here/check.sh" --no-models "$out/$NAME.app"; fi
