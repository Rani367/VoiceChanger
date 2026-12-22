# Shared by bundle.sh and check.sh. Not meant to be run.
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=../app.env
. "$root/packaging/app.env"
version="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$root/Cargo.toml")"

fail() { echo "error: $*" >&2; exit 1; }

# "rvc content.onnx 360775282 528a8f..." for every file that an engine needs, from the engines' own lists.
# The first word is the engine's folder among the models, as its source names it.
model_files() {
  local list folder
  for list in "$root"/crates/vc-voice/src/*/engine.json; do
    [ -f "$list" ] || continue
    folder="$(cat "$(dirname "$list")"/*.rs | sed -n 's/.*const FOLDER: &str = "\([^"]*\)";.*/\1/p')"
    [ -n "$folder" ] || fail "$(dirname "$list") does not name its folder"
    sed -n 's/.*"file": *"\([^"]*\)", *"bytes": *\([0-9]*\), *"sha256": *"\([0-9a-f]*\)".*/\1 \2 \3/p' "$list" |
      sed "s/^/$folder /"
  done
}
