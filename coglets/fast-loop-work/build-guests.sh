#!/usr/bin/env bash
# Each build exports one ABI handle. Artifacts match the adjacent role manifests.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
OUT="${1:-$HERE/target/guests}"
mkdir -p "$OUT"
for role in ask mission many-bodies body-worker; do
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HERE/target}" cargo rustc \
    --manifest-path "$HERE/Cargo.toml" --target wasm32-wasip1 --profile guest --lib --locked \
    --no-default-features --features "guest-$role" -- -C link-arg=--max-memory=16777216
  name="$role"
  if [ "$role" = ask ]; then name=fast-loop-ask; fi
  cp "${CARGO_TARGET_DIR:-$HERE/target}/wasm32-wasip1/guest/coglet_fast_loop_work.wasm" "$OUT/$name.wasm"
done
# Apply the same R3 publication transform as the other Rust guests.
CARGO_TARGET_DIR="$HERE/../../target" cargo run --quiet --locked \
  --manifest-path "$HERE/../../Cargo.toml" -p coglet-guest-rust --example qualify_guest -- \
  "$OUT/fast-loop-ask.wasm" "$OUT/mission.wasm" "$OUT/many-bodies.wasm" "$OUT/body-worker.wasm"
