#!/usr/bin/env bash
# Build into ./build: `web` is what Cogora serves (--runtime-web-dir), the rest
# are the demo and test coglets.
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/../../target/browser-runtime}"
rm -rf build
mkdir build
cp -r web build/web
# Softmax's home page with the bear in the corner: for everybody who tries Babybear, and
# at the plain address of Cogora's public host.
home() { sed "s|</body>|$2&|" pages/home.html > "build/web/$1.html"; }
home test '<coglet-babybear floating hidden cogent="cogent"></coglet-babybear><script type="module" src="/runtime/js/babybear.js"></script>'
home cogent '<script src="/runtime/js/connect.js" async></script>'
# The Mac app's own file, so the two faces cannot drift apart.
{ printf 'export default '; cat ../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json; } \
  > build/web/js/babybear/expressions.js
cargo build --locked --release --lib --target wasm32-wasip1 --manifest-path core/Cargo.toml
cp "$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_browser_core.wasm" build/web/core.wasm

cargo build --locked --example r3 --manifest-path core/Cargo.toml
r3="$CARGO_TARGET_DIR/debug/examples/r3"
for guest in babybear counter chat cogent; do
  cargo rustc --locked --release --lib --target wasm32-wasip1 --features "$guest" \
    --manifest-path guests/Cargo.toml -- -C link-arg=--max-memory=16777216
  "$r3" "$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_page_guests.wasm" "build/$guest.wasm"
done
"$r3" guests/spin.wat build/spin.wasm
"$r3" guests/fill.wat build/fill.wasm
