#!/usr/bin/env bash
# Writes swift.json, the Swift player's and rig's own output. Run again after changing
# BearKit's Player, Rig, Behaviors or behaviors.json. Needs swiftc and python3, not a Mac.
set -euo pipefail
cd "$(dirname "$0")"
kit=../../../../apps/softmax-mac/BearKit
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for f in Behaviors Player Rig; do sed '/^import simd$/d' "$kit/Sources/BearKit/$f.swift" > "$tmp/$f.swift"; done
# The header types only: the rest of BearFile.swift needs Apple's Compression.
{ echo 'import Foundation'; sed -n '/^\/\/\/ A named place/,/^\/\/\/ One bear:/p' "$kit/Sources/BearKit/BearFile.swift"; } > "$tmp/Header.swift"
python3 - "$kit/Assets" "$tmp" <<'PY'
import glob, struct, sys
for f in glob.glob(sys.argv[1] + "/[0-9]*.bear"):
    b = open(f, "rb").read()
    n = int(f.rsplit("/", 1)[1][:2])
    open(f"{sys.argv[2]}/{n}.json", "wb").write(b[16:16 + struct.unpack("<I", b[4:8])[0]])
PY
swiftc -O -o "$tmp/fixture" main.swift simd.swift "$tmp"/*.swift
"$tmp/fixture" "$kit/Assets/behaviors.json" "$tmp" > swift.json
