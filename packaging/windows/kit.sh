#!/bin/bash
# Makes the folder that goes to a Windows PC, on this Mac: the installer that GitHub built from this project, and beside it
# the voices, 620 MB, which stay on your own computers and are never uploaded.
#
#   packaging/windows/kit.sh          "out/Voice Changer for Windows", with the newest installer that passed its checks
#   packaging/windows/kit.sh 1234     with the installer of that run of the workflow windows-app
#
# Then copy the folder to the PC, by USB stick or over your network, and open "Read me first.txt" there.
# INSTALLER=dir   a folder that you loaded yourself: the file "windows-installer" of the run, unpacked. Needs no gh then
# MODELS=dir      other voices than models/app
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../macos/common.sh
. "$here/../macos/common.sh"
models="${MODELS:-$root/models/app}"
kit="$root/out/$NAME for Windows"
stage="$(mktemp -d "${TMPDIR:-/tmp}/windows-kit.XXXXXX")"
trap 'rm -rf "${stage:?}"' EXIT
# Windows ends a line with two characters. Without them "goto" gets lost in a .cmd file.
windows_lines() { sed $'s/$/\r/' "$1"; }

# ---- the voices, each file with the right content ----
[ -f "$models/manifest.json" ] || fail "no voices in $models; tools/ml/app/assemble.py makes them"
grep -q STAND-IN "$models/manifest.json" && fail "$models holds random numbers for tests, no voices"
count=0
while read -r engine file _ sum; do
  echo "$sum  $models/$engine/$file" | shasum -a 256 --status -c - 2>/dev/null || fail "$models/$engine/$file is missing, damaged or of another version"
  mkdir -p "$stage/kit/models/$engine"
  # On the same disk a clone takes no space and no time.
  cp -c "$models/$engine/$file" "$stage/kit/models/$engine/$file" 2>/dev/null || cp "$models/$engine/$file" "$stage/kit/models/$engine/$file"
  count=$((count + 1))
done < <(model_files)
echo "$count files of the voices are complete"

# ---- the installer ----
from="${INSTALLER:-}"
if [ -z "$from" ]; then
  command -v gh > /dev/null || fail "gh is missing. Load \"windows-installer\" from the project's Actions page, unpack it, and set INSTALLER to that folder"
  # A run keeps its installer only if all its checks have passed.
  run="${1:-$(cd "$root" && gh api 'repos/{owner}/{repo}/actions/artifacts?name=windows-installer&per_page=20' --jq '[.artifacts[] | select(.expired | not)][0].workflow_run.id // empty')}"
  [ -n "$run" ] || fail "no installer has passed its checks yet, or it is older than 30 days. Start one: gh workflow run windows-app.yml"
  from="$stage/installer"
  (cd "$root" && gh run download "$run" --name windows-installer --dir "$from")
  echo "installer of run $run"
fi
setup="$(find "$from" -name "$PROGRAM-*-voices-beside*.exe" | head -n 1)"
[ -n "$setup" ] || fail "no installer in $from"
cp "$setup" "$stage/kit/"
tools="$(find "$from" -type d -name windows-tools | head -n 1)"
if [ -n "$tools" ]; then
  cp -R "$tools" "$stage/kit/tools"
  windows_lines "$here/measure.cmd" > "$stage/kit/Measure this PC.cmd"
fi
windows_lines "$root/docs/windows-first-hour.md" > "$stage/kit/Read me first.txt"

mkdir -p "$root/out"
rm -rf "${kit:?}"
mv "$stage/kit" "$kit"
echo "made \"$kit\", $(du -sh "$kit" | cut -f1 | tr -d ' '):"
ls -1 "$kit"
