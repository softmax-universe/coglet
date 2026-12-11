#!/usr/bin/env bash
# Produce raw compiled Face/browser-work inputs, not qualified/signed installs.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/compiled-pair}"
for guest in face browser-work; do
  # --manifest-path does not load the guest's .cargo/config.toml when invoked
  # from another directory. Pin the bound at the final crate's linker instead.
  cargo rustc --manifest-path "$ROOT/coglets/$guest/Cargo.toml" \
    --target wasm32-wasip1 --release --lib --locked -- \
    -C link-arg=--max-memory=16777216
done
# Keep the raw bytes: prepare-compiled-pair authenticates and applies R3, checks
# engine admission, and retains original/rewritten provenance independently.
