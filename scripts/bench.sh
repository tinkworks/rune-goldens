#!/usr/bin/env bash
# Times `rune-goldens compare` on made pictures: SCENES pictures of WIDTH x HEIGHT, 8-bit RGBA, in two folders. CHANGED
# of them (half by default, spread evenly) differ in a few pixels; the others are the same bytes in both folders.
# Usage: scripts/bench.sh [SCENES] [WIDTH] [HEIGHT] [CHANGED]
set -euo pipefail

scenes=${1:-20}
width=${2:-1920}
height=${3:-1080}
changed=${4:-$((scenes / 2))}
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT

cargo build --release --quiet
target=$(cargo metadata --format-version 1 --no-deps | python3 -I -c "import json,sys; print(json.load(sys.stdin)['target_directory'])")
python3 -I - "$root" "$scenes" "$width" "$height" "$changed" <<'PY'
import os, struct, sys, zlib

root, scenes, width, height, changed = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5])

def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

def png(path, seed, bump):
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        for x in range(width):
            rows += bytes(((x * 7 + seed) & 255, (y * 5 + seed) & 255, ((x ^ y) + seed) & 255, 255))
    if bump:
        offset = 1 + 4 * 10 + (1 + 4 * width) * 10
        rows[offset] = (rows[offset] + 50) & 255
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(bytes(rows), 1)) + chunk(b"IEND", b""))

for d in ("golden", "actual"):
    os.mkdir(os.path.join(root, d))
    # `compare` refuses a folder that doesn't say what drew it.
    with open(os.path.join(root, d, "renderer.json"), "w") as f:
        f.write('{"version":1,"renderer":{"name":"made","library_sha256":"none"},"fonts":{"system":false}}')
for i in range(scenes):
    png(os.path.join(root, "golden", f"scene{i}.png"), i, False)
    # Scene i changes when the count of changed scenes steps up at it: with half of an even number changed, the odd ones.
    png(os.path.join(root, "actual", f"scene{i}.png"), i, i * changed // scenes != (i + 1) * changed // scenes)
PY

for run in 1 2 3; do
    start=$(date +%s%N)
    status=0
    "$target/release/rune-goldens" compare "$root/golden" "$root/actual" --diff-dir "$root/diff" >/dev/null || status=$?
    end=$(date +%s%N)
    echo "run $run: exit $status, $(((end - start) / 1000000)) ms for $scenes pictures of ${width}x${height}, $changed changed"
done
