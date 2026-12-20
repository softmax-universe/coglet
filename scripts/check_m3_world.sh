#!/usr/bin/env bash
# Component custody proof only; NOT the six installed M3 acceptance gates.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target/m3-world/tmp
export TMPDIR="${TMPDIR:-$PWD/target/m3-world/tmp}"
rustup target add wasm32-unknown-unknown
umask 077
private="$(mktemp -d "$TMPDIR/m3-world.XXXXXX")"
trap 'rm -rf "$private"' EXIT
uv venv "$private/python"
# coglet-gate is the local Python package at sim/coglet-gate, excluded below.
uv export --project sim --locked --no-dev --no-emit-project \
  --no-emit-package coglet-gate --no-emit-package coglet-surface \
  --output-file "$private/python/requirements.txt" > /dev/null
uv pip install --python "$private/python/bin/python" --require-hashes \
  -r "$private/python/requirements.txt"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
CARGO_TARGET_DIR="$(realpath -m "$CARGO_TARGET_DIR")"
export CARGO_TARGET_DIR
cargo build --locked -p coglet-transform --bins
cargo build --locked -p coglet-runtime --features native-engine --bin cogletd
cargo build --locked --manifest-path sim/native/Cargo.toml
# Use private copies; never chmod shared source, caches, Python or dependencies.
mkdir -p "$private/source/sim" "$private/source/sdk/surface-python" "$private/source/conformance/abi" "$private/tools"
cp -R sim/coglet_sim "$private/source/sim/"
cp -R sdk/surface-python/coglet_surface "$private/source/sdk/surface-python/"
cp conformance/abi/cases.json "$private/source/conformance/abi/"
cp "$CARGO_TARGET_DIR/debug/cogletd" "$CARGO_TARGET_DIR/debug/coglet-sandbox-proof" "$private/tools/"
chmod -R go-w "$private"
chmod 500 "$private/tools/cogletd" "$private/tools/coglet-sandbox-proof"
export COGLET_WORLD_ROOT="$private/source"
export COGLET_WORLD_PYTHON="$private/python/bin/python"
export COGLET_SANDBOX_DAEMON="$private/tools/cogletd"
export COGLET_SANDBOX_PROOF="$private/tools/coglet-sandbox-proof"
export COGLET_TEST_COGLETD="$private/tools/cogletd"
export COGLET_R3_GITHUB_CLIENT="${COGLET_R3_GITHUB_CLIENT:-$(command -v gh)}"
if [ "$#" -gt 0 ]; then
  "$@"
else
  cargo test --locked -p coglet-hub --features optimizer-operator --test m3_world -- --nocapture --test-threads=1
fi
