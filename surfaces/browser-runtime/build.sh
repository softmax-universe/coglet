#!/usr/bin/env bash
# Build the runtime core and the demo guest into ./build.
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/../../target/browser-runtime}"
mkdir -p build
cargo build --locked --release --lib --target wasm32-wasip1 --manifest-path core/Cargo.toml
cargo rustc --locked --release --lib --target wasm32-wasip1 \
  --manifest-path guests/page-counter/Cargo.toml -- -C link-arg=--max-memory=16777216
cp "$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_browser_core.wasm" build/core.wasm
cargo build --locked --example r3 --manifest-path core/Cargo.toml
r3="$CARGO_TARGET_DIR/debug/examples/r3"
"$r3" "$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_page_counter.wasm" build/page_counter.wasm
"$r3" guests/spin.wat build/spin.wasm
"$r3" guests/fill.wat build/fill.wasm
