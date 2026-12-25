#!/usr/bin/env bash
# Draws the scenes of a real Rune app (tests/fixture-app) and checks what `rune-goldens draw` promises:
#   - two runs give the same files, byte for byte;
#   - a run that can't see the machine's fonts gives them too;
#   - the check means something: the same app allowed to read the machine's fonts draws another picture, and so does its
#     scene that turns them on itself, although RUNE_SYSTEM_FONTS is off.
# Linux only. Needs llvmpipe (mesa-vulkan-drivers), DejaVu Serif (fonts-dejavu-core), and root or sudo without a
# password, to hide the fonts from one run and from nothing else. The first run builds Rune.
# Usage: scripts/draw-fixture.sh
set -euo pipefail
cd "$(dirname "$0")/.."

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export CARGO_TARGET_DIR="$PWD/target"
cargo build --release --locked --quiet
tool="$CARGO_TARGET_DIR/release/rune-goldens"
export CARGO_TARGET_DIR="$PWD/target/fixture-app"
app="$CARGO_TARGET_DIR/debug/fixture-app"

"$tool" draw --manifest tests/fixture-app/Cargo.toml --out "$root/first"

start=$(date +%s%N)
"$tool" draw --app "$app" --out "$root/second"
end=$(date +%s%N)
echo "drawing took $(((end - start) / 1000000)) ms"
diff -r "$root/first" "$root/second"
"$tool" compare "$root/first" "$root/second"

# Empty folders over the fonts, in a mount namespace that ends with the command.
as_root=()
if [[ $(id -u) != 0 ]]; then as_root=(sudo -n); fi
# shellcheck disable=SC2016 # expanded by the inner shell
"${as_root[@]}" unshare --mount bash -euc '
    uid=$1 gid=$2 home=$3
    shift 3
    for dir in /usr/share/fonts /usr/local/share/fonts "$home/.fonts" "$home/.local/share/fonts"; do
        if [[ -d "$dir" ]]; then mount -t tmpfs none "$dir"; fi
    done
    if [[ -n "$(find /usr/share/fonts -type f)" ]]; then echo "the fonts are still there" >&2; exit 1; fi
    exec setpriv --reuid "$uid" --regid "$gid" --clear-groups "$@"
' hide "$(id -u)" "$(id -g)" "$HOME" "$tool" draw --app "$app" --out "$root/no-fonts"
diff -r "$root/first" "$root/no-fonts"

# Without `draw`, the machine's fonts must show.
control() {
    env WGPU_ADAPTER_NAME=llvmpipe RUNE_SYSTEM_FONTS="$2" "$app" --scene "$1" --settle --snap "$root/$1.png" 2>/dev/null
    if cmp -s "$root/first/$1.png" "$root/$1.png"; then
        echo "scene $1 looks the same with the machine's fonts: is DejaVu Serif installed?" >&2
        exit 1
    fi
}
control on on
control system off
echo "the same files twice, and without the machine's fonts"
