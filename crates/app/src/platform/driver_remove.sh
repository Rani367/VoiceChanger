# Removes the virtual microphone and nothing else. Run like driver_install.sh. Ends with 65 if what is
# there is not ours.
set -eu
target="$root/Library/Audio/Plug-Ins/HAL/VoiceChangerMic.driver"
for place in "$target" "$target.new"; do
  if [ -e "$place" ] || [ -L "$place" ]; then
    [ -d "$place" ] && [ ! -L "$place" ] || exit 65
    [ "$(/usr/bin/plutil -extract CFBundleIdentifier raw -o - "$place/Contents/Info.plist" 2>/dev/null)" = dev.voicechanger.audio.driver ] || exit 65
    /bin/rm -rf "${place:?}"
  fi
done
if [ -z "$root" ]; then /usr/bin/killall coreaudiod || true; fi
