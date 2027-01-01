#!/usr/bin/env bash
# Build into ./build: `web` is what Cogora serves (--runtime-web-dir), the rest
# are the demo and test coglets.
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/../../target/browser-runtime}"
# The same source gives the same bytes wherever it is: an extension brings a copy of a
# coglet, and runs what Cogora launches only if it is that.
real() { (cd "$1" && pwd -P); } # As rustc sees it.
mkdir -p "$CARGO_TARGET_DIR" "${CARGO_HOME:-$HOME/.cargo}"
wasm() {
  local sep=$'\x1f' flags
  flags="--remap-path-prefix=$(real "$CARGO_TARGET_DIR")=/target"
  flags+="$sep--remap-path-prefix=$(real ../..)=/coglet"
  flags+="$sep--remap-path-prefix=$(real "${CARGO_HOME:-$HOME/.cargo}")=/cargo"
  flags+="$sep--remap-path-prefix=$(real "$(rustc --print sysroot)")=/rust"
  CARGO_ENCODED_RUSTFLAGS="$flags" RUSTC_WRAPPER="$PWD/stable-rustc.sh" cargo "$@"
}
rm -rf build
mkdir build
cp -r web build/web
node dev/pages.mjs
node dev/bear-models.mjs # The 3D bears, loaded one at a time when they are shown.
# The Mac app's own file, so the two faces cannot drift apart.
{ printf 'export default '; cat ../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json; } \
  > build/web/js/babybear/expressions.js
wasm build --locked --release --lib --target wasm32-wasip1 --manifest-path core/Cargo.toml
cp "$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_browser_core.wasm" build/web/core.wasm

cargo build --locked --example r3 --manifest-path core/Cargo.toml
r3="$CARGO_TARGET_DIR/debug/examples/r3"
for guest in babybear counter chat cogent page_bridge audit_observer; do
  wasm rustc --locked --release --lib --target wasm32-wasip1 --features "$guest" \
    --manifest-path guests/Cargo.toml -- -C link-arg=--max-memory=16777216
  "$r3" "$CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_page_guests.wasm" "build/$guest.wasm"
done
"$r3" guests/spin.wat build/spin.wasm
"$r3" guests/fill.wat build/fill.wasm
