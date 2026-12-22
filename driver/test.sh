#!/bin/bash
# Conformance, fuzzing and stress tests of the driver in a normal process, plain and under the
# address, undefined-behaviour and thread sanitizers. Installs nothing and makes no sound.
#
#   ./test.sh [WORKDIR]     default: a new temporary folder
set -euo pipefail
cd "$(dirname "$0")"
work="${1:-$(mktemp -d)}"
mkdir -p "$work"

variant() { # name, scale, flags...
  local name=$1 scale=$2
  shift 2
  ./build.sh "$work/$name" "$@" >/dev/null
  # The harness sits next to no Info.plist: with one, CFPlugIn finds the wrong bundle.
  mkdir -p "$work/bin"
  clang -std=c11 -Wall -Wextra -Wno-multichar -Wno-four-char-constants -Wno-nonnull "$@" test/harness.c \
    -framework CoreAudio -framework CoreFoundation -framework Security -o "$work/bin/harness-$name"
  echo "== $name"
  "$work/bin/harness-$name" "$work/$name/VoiceChangerMic.driver" "$scale"
}

variant plain 1 -O2
variant asan 0.3 -O1 -g -fsanitize=address,undefined -fno-sanitize-recover=all
variant tsan 0.15 -O1 -g -fsanitize=thread
echo "== static analysis"
clang --analyze --analyzer-output text -Xclang -analyzer-werror -std=c11 VoiceChangerMic.c -o /dev/null && echo "  clean"
echo "all driver tests passed"
