#!/usr/bin/env bash
# Checks `rune-goldens draw --reach` against drawing every scene, on a real Rune app (tests/fixture-app). It records a
# map, then makes one change at a time to a copy of the app. For each:
#   - `compare` must say the same, in every word and in its exit code, after a full run and after a `--reach` run;
#   - the scenes that `--reach` drew must be the ones named here, no more.
# Linux only. Needs llvmpipe (mesa-vulkan-drivers) and strace. The first run builds Rune twice, once with counters.
# Usage: scripts/reach-fixture.sh
set -euo pipefail
cd "$(dirname "$0")/.."

export CARGO_TARGET_DIR="$PWD/target"
cargo build --release --locked --quiet
tool="$CARGO_TARGET_DIR/release/rune-goldens"
export CARGO_TARGET_DIR="$PWD/target/fixture-app"
root=$(mktemp -d)
# At the same place every time, because the path is part of the app.
app="$PWD/target/reach-fixture-app"
trap 'rm -rf "$root" "$app"' EXIT

restore() {
    rm -rf "$app"
    mkdir -p "$app"
    cp -R tests/fixture-app/{Cargo.toml,Cargo.lock,src,assets} "$app"
}

restore
start=$(date +%s%N)
"$tool" draw --manifest "$app/Cargo.toml" --out "$root/goldens" --map "$root/map.json"
echo "recording took $((($(date +%s%N) - start) / 1000000)) ms, the map is $(stat -c %s "$root/map.json") bytes"
"$tool" draw --manifest "$app/Cargo.toml" --out "$root/plain"
diff -r "$root/goldens" "$root/plain"

n=0
# check <what> <exit code of compare> <scenes drawn, sorted>
check() {
    n=$((n + 1))
    local out="$root/$n" full=0 reach=0
    mkdir -p "$out"
    # Both at once: the two builds have folders of their own.
    "$tool" draw --manifest "$app/Cargo.toml" --out "$out/full/new" >"$out/full.log" 2>&1 &
    "$tool" draw --manifest "$app/Cargo.toml" --out "$out/reach/new" --reach "$root/map.json" --goldens "$root/goldens" \
        >"$out/text" 2>"$out/reach.log" || { cat "$out/text" "$out/reach.log"; exit 1; }
    wait $! || { cat "$out/full.log"; exit 1; }
    (cd "$out/full" && "$tool" compare "$root/goldens" new >../full.txt) || full=$?
    (cd "$out/reach" && "$tool" compare "$root/goldens" new >../reach.txt) || reach=$?
    diff "$out/full.txt" "$out/reach.txt"
    diff -r "$out/full/new" "$out/reach/new"
    local drawn
    drawn=$(sed -n 's/^draw  *\([a-z]*\):.*/\1/p' "$out/text" | sort | paste -sd ' ')
    if [[ "$full $reach $drawn" != "$2 $2 $3" ]]; then
        echo "$1: compare gave $full and $reach, not $2; drew \"$drawn\", not \"$3\"" >&2
        cat "$out/text" >&2
        exit 1
    fi
    echo "ok: $1: compare gives $full, drew \"$drawn\""
}

# edit <file> <sed command>: fails when it changes nothing.
edit() {
    cp "$app/$1" "$root/before"
    sed -i "$2" "$app/$1"
    if cmp -s "$app/$1" "$root/before"; then echo "nothing to change in $1" >&2; exit 1; fi
}

# When nothing changed, the first scene is drawn to learn the renderer's name.
check "no change" 0 "badge"

cp "$root/map.json" "$root/map-of-main.json"
sed -i 's/"renderer":"llvmpipe/"renderer":"another llvmpipe/' "$root/map.json"
if cmp -s "$root/map.json" "$root/map-of-main.json"; then echo "the map doesn't name the renderer" >&2; exit 1; fi
check "a map of another renderer" 0 "badge"
grep -q '^draw  *the other 4: the renderer is another one' "$root/$n/text"
mv "$root/map-of-main.json" "$root/map.json"

edit assets/badge.txt 's/New/Old/'
check "an asset in the program, of one scene" 1 "badge"
restore

edit assets/notice.txt 's/while/as/'
check "an asset that one scene reads as it runs" 1 "notice"
restore

edit src/pages.rs 's/BADGE_SIZE: f32 = 40.0/BADGE_SIZE: f32 = 60.0/'
check "a constant" 1 "badge"
restore

edit src/main.rs 's/gap(16.0)/gap(24.0)/'
check "a function that three scenes run" 1 "off on system"
restore

edit src/pages.rs 's/^\/\/! Pages that/\/\/! The pages that/'
check "a comment" 0 "badge"
restore

edit src/pages.rs '$a\#[allow(dead_code, reason = "nothing calls it")]\npub(crate) fn unused() -> u32 {\n    7\n}'
check "a function nothing calls" 0 "badge"
restore

edit Cargo.toml '$a\[profile.dev.package.fixture-app]\nopt-level = 1'
check "every function of the app compiled another way" 0 "badge notice off on system"
restore

edit src/main.rs 's/^\( *\)("off", .*/&\n\1("another", |s| s.on = false),/'
check "a new scene, which has no golden" 2 "another badge notice off on system"
restore

cp "$root/goldens/on.png" "$root/goldens/off.png"
check "a golden that main didn't draw" 1 "off"
echo "$n changes: the same answer as drawing every scene, in $((($(date +%s%N) - start) / 1000000000)) s"
