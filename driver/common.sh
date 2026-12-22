# Shared by install.sh and uninstall.sh. Not meant to be run.

readonly bundle="VoiceChangerMic.driver"
readonly bundle_id="dev.voicechanger.audio.driver"
readonly mic_name="Voice Changer Mic"
# Tests set VC_TEST_ROOT to a scratch folder: then nothing uses sudo or restarts anything.
readonly hal="${VC_TEST_ROOT:-}/Library/Audio/Plug-Ins/HAL"
readonly target="$hal/$bundle"

dry_run=0
case "${1:-}" in
  "") ;;
  --dry-run) dry_run=1 ;;
  *) echo "usage: $0 [--dry-run]" >&2; exit 2 ;;
esac

if [ "$(id -u)" -eq 0 ]; then
  echo "Run this as yourself, not with sudo. It asks for the password when it needs it." >&2
  exit 1
fi

fail() { echo "error: $*" >&2; exit 1; }

# Prints an administrator command, then runs it.
admin() {
  echo "  sudo $*"
  [ "$dry_run" -eq 1 ] && return 0
  if [ -n "${VC_TEST_ROOT:-}" ]; then "$@"; else sudo "$@"; fi
}

confirm() {
  [ "$dry_run" -eq 1 ] && { echo "Dry run: these commands are only printed."; return 0; }
  local answer=""
  read -r -p "Continue? [y/N] " answer || true
  case "$answer" in y | Y | yes) ;; *) echo "Nothing was changed."; exit 0 ;; esac
}

# True only for a real folder (no link) that carries our bundle identifier.
is_ours() {
  [ -d "$1" ] && [ ! -L "$1" ] &&
    [ "$(plutil -extract CFBundleIdentifier raw -o - "$1/Contents/Info.plist" 2>/dev/null)" = "$bundle_id" ]
}

exists() { [ -e "$1" ] || [ -L "$1" ]; }

check_target() {
  if exists "$target" && ! is_ours "$target"; then
    fail "$target exists but is not our driver. It was left alone."
  fi
}

restart_audio() {
  if [ -n "${VC_TEST_ROOT:-}" ]; then echo "  (test: audio server not restarted)"; return 0; fi
  # macOS starts it again by itself. 'launchctl kickstart' is refused by System Integrity Protection.
  admin killall coreaudiod
}

mic_visible() { system_profiler SPAudioDataType 2>/dev/null | grep -q "^ *$mic_name:"; }
