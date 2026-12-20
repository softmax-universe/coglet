#!/usr/bin/env bash
# An AIDE 2 app talks to a compiled coglet through the real adapter and cogletd. Run from any directory.
set -euo pipefail
cd "$(dirname "$0")/../.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo rustc --locked --release --lib --target wasm32-wasip1 --manifest-path coglets/aide-echo/Cargo.toml -- \
  -C link-arg=--max-memory=16777216
wasm="$CARGO_TARGET_DIR/aide-echo.wasm"
cp "$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_aide_echo.wasm" "$wasm"
cargo run --locked -p coglet-runtime --features native-engine --example qualify_apple_guest -- "$wasm"
cargo build --release --locked -p coglet-runtime --features native-engine --bin cogletd
COGLET_AIDE_DAEMON="$CARGO_TARGET_DIR/release/cogletd" COGLET_AIDE_WASM="$wasm" \
  uv run --project surfaces/aide --locked pytest surfaces/aide/tests/test_native.py -v
