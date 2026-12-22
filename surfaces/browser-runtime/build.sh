#!/usr/bin/env bash
# Build the runtime core, the router link, the demo guests and the development
# router into ./build. Needs wasm-bindgen-cli 0.2.130.
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/../../target/browser-runtime}"
bindgen="${WASM_BINDGEN:-wasm-bindgen}"
"$bindgen" --version | grep -q ' 0\.2\.130$' || {
  echo "needs: cargo install wasm-bindgen-cli --version 0.2.130 --locked" >&2
  exit 1
}
mkdir -p build
cargo build --locked --release --lib --target wasm32-wasip1 --manifest-path core/Cargo.toml
cp "$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_browser_core.wasm" build/core.wasm

cargo build --locked --release --target wasm32-unknown-unknown --manifest-path net/Cargo.toml
"$bindgen" --target web --no-typescript --remove-name-section --out-dir build/net \
  "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/coglet_browser_net.wasm"

cargo build --locked --manifest-path dev/router/Cargo.toml
cp "$CARGO_TARGET_DIR/debug/coglet-browser-dev-router" build/dev-router

cargo rustc --locked --release --lib --target wasm32-wasip1 \
  --manifest-path guests/page-counter/Cargo.toml -- -C link-arg=--max-memory=16777216
cargo build --locked --example r3 --manifest-path core/Cargo.toml
r3="$CARGO_TARGET_DIR/debug/examples/r3"
"$r3" "$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_page_counter.wasm" build/page_counter.wasm
"$r3" guests/spin.wat build/spin.wasm
"$r3" guests/fill.wat build/fill.wasm
