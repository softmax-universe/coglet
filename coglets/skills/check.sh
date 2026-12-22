#!/usr/bin/env bash
# Build the guest, qualify a copy (R3), then run native, WAMR and Wasmtime qualification.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
manifest=coglets/skills/Cargo.toml
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cargo rustc --locked --manifest-path "$manifest" --target wasm32-wasip1 --release --lib \
    -- -C link-arg=--max-memory=16777216
wasm="$work/skills-qualified.wasm"
cp "$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_skills_guest.wasm" "$wasm"
# The transform is not idempotent: qualify the copy exactly once.
cargo run --locked -p coglet-runtime --features native-engine \
    --example qualify_apple_guest -- "$wasm"

COGLET_SKILLS_WASM="$wasm" cargo test --locked --manifest-path "$manifest"
cargo clippy --locked --manifest-path "$manifest" --all-targets -- -D warnings
cargo fmt --manifest-path "$manifest" -- --check
