#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/../../.." && pwd)
guest="$root/coglets/standing-rules"
runner="$guest/target/replay-runner"
mkdir -p "$runner"
sed "s|@ROOT@|$root|g" "$guest/tests/runner.toml" > "$runner/Cargo.toml"
cp "$root/Cargo.lock" "$runner/Cargo.lock"
export CARGO_TARGET_DIR="$guest/target/replay-build"
cargo metadata --offline --format-version 1 --manifest-path "$runner/Cargo.toml" > /dev/null
python3 - "$root/Cargo.lock" "$runner/Cargo.lock" <<'PY'
import sys, tomllib
def pins(path):
    with open(path, "rb") as lock:
        return {(entry["name"], entry["version"], entry.get("checksum"))
                for entry in tomllib.load(lock)["package"] if "source" in entry}
assert pins(sys.argv[2]) <= pins(sys.argv[1]), "runner introduced unpinned registry dependencies"
PY
cargo test --locked --offline --manifest-path "$runner/Cargo.toml" -j 4 --test replay -- --nocapture
