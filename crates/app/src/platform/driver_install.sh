# Installs or updates the virtual microphone. macos.rs runs this text with administrator rights, after
# macOS has asked for the password, and sets before it:
#   src   the driver inside the app      root   empty; tests set a scratch folder, where nothing needs
#                                               an administrator and the sound service is left alone
# Ends with 65: something else has our place. 66: this app's copy is damaged.
set -eu
hal="$root/Library/Audio/Plug-Ins/HAL"
target="$hal/VoiceChangerMic.driver"
new="$target.new"

# A real folder, no link, with our identifier.
ours() {
  [ -d "$1" ] && [ ! -L "$1" ] &&
    [ "$(/usr/bin/plutil -extract CFBundleIdentifier raw -o - "$1/Contents/Info.plist" 2>/dev/null)" = dev.voicechanger.audio.driver ]
}
for place in "$target" "$new"; do
  if [ -e "$place" ] || [ -L "$place" ]; then ours "$place" || exit 65; fi
done

# Copied next to the old one and exchanged: changing a driver in use gets its host killed. The sound
# service ignores names that do not end in .driver. The copy is what gets checked, because only an
# administrator can change it any more.
/bin/mkdir -p "$hal"
/bin/rm -rf "${new:?}"
/usr/bin/ditto --noqtn "$src" "$new" || { /bin/rm -rf "${new:?}"; exit 66; }
if [ -z "$root" ]; then /usr/sbin/chown -R root:wheel "$new"; fi
/bin/chmod -R u+rwX,go+rX,go-w "$new"
if ! ours "$new" || ! /usr/bin/codesign --verify --strict "$new" 2>/dev/null; then
  /bin/rm -rf "${new:?}"
  exit 66
fi
/bin/rm -rf "${target:?}"
/bin/mv "$new" "$target"
# macOS starts it again by itself.
if [ -z "$root" ]; then /usr/bin/killall coreaudiod || true; fi
