#!/bin/bash
# Tests install.sh and uninstall.sh in a scratch folder. A fake sudo proves that none is needed.
#
#   test/scripts.sh WORKDIR     WORKDIR must be a new or empty folder
set -euo pipefail
driver="$(cd "$(dirname "$0")/.." && pwd)"
work="${1:?usage: test/scripts.sh WORKDIR}"
mkdir -p "$work"
[ -z "$(ls -A "$work")" ] || { echo "$work is not empty" >&2; exit 2; }

mkdir "$work/bin"
for c in sudo killall; do
  printf '#!/bin/sh\necho "%s was called: $*" >> "%s/called"\nexit 1\n' $c "$work" > "$work/bin/$c"
  chmod +x "$work/bin/$c"
done
export PATH="$work/bin:$PATH" VC_TEST_ROOT="$work/root"
hal="$VC_TEST_ROOT/Library/Audio/Plug-Ins/HAL"
ours="$hal/VoiceChangerMic.driver"
other="$hal/Other.driver/Contents"
mkdir -p "$other"
echo keep > "$other/file"

n=0
ok() { n=$((n + 1)); "$@" || { echo "FAIL step $n: $*" >&2; cat "$work/log" >&2; exit 1; }; }
not() { ! "$@"; }
install() { echo "$1" | "$driver/install.sh" ${2:+"$2"} > "$work/log" 2>&1; }
uninstall() { echo "$1" | "$driver/uninstall.sh" ${2:+"$2"} > "$work/log" 2>&1; }

ok uninstall y;               ok grep -q "not installed" "$work/log"
ok install n;                 ok not test -e "$ours"
ok install y --dry-run;       ok not test -e "$ours"
ok grep -q "sudo rm -rf $ours.new" "$work/log"
ok install y;                 ok codesign --verify --strict "$ours"
ok not test -e "$ours.new"
touch "$ours/stale";          ok install y;     ok not test -e "$ours/stale"   # replaced, not merged
ok uninstall n;               ok test -d "$ours"
ok uninstall y --dry-run;     ok test -d "$ours"
ok uninstall y;               ok not test -e "$ours"
# Something else under our name: a foreign bundle, then a link.
mkdir -p "$ours/Contents";    echo x > "$ours/Contents/Info.plist"
ok not install y;             ok not uninstall y;     ok test -f "$ours/Contents/Info.plist"
mv "$ours" "$work/foreign";   ln -s "$work/foreign" "$ours"
ok not install y;             ok not uninstall y;     ok test -f "$work/foreign/Contents/Info.plist"
rm "$ours"
# An interrupted installation.
cp -R "$driver/build/VoiceChangerMic.driver" "$ours.new"
ok uninstall y;               ok not test -e "$ours.new"
ok test "$(cat "$other/file")" = keep
ok test "$(ls "$hal")" = Other.driver
ok not test -e "$work/called"
echo "install and uninstall scripts: $n checks passed, no sudo, no restart"
