#!/usr/bin/env bash
# Compile a small real Rust guest within the existing R3 64 KiB / 2-page bounds.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target/sandbox
rustfmt --edition 2024 --check sim/guests/bounded_pilot.rs sim/guests/bounded_pilot_tests.rs sim/guests/bounded_state.rs
rustc --edition 2024 --test -D warnings sim/guests/bounded_pilot.rs -o target/sandbox/bounded-pilot-tests
target/sandbox/bounded-pilot-tests
rustc --edition 2024 --crate-type=cdylib --target wasm32-unknown-unknown \
  -C opt-level=z -C lto=fat -C panic=abort -C strip=symbols \
  -C link-arg=--max-memory=131072 -C link-arg=-zstack-size=16384 \
  sim/guests/bounded_pilot.rs -o target/sandbox/bounded-pilot.wasm
export COGLET_BOUNDED_PILOT="$PWD/target/sandbox/bounded-pilot.wasm"
# Existing explicit daemon/proof pins must already have been built by the owner.
: "${COGLET_SANDBOX_DAEMON:?native cogletd required}"
: "${COGLET_SANDBOX_PROOF:?native replay proof tool required}"
uv run --project sim --locked pytest sim/tests/test_bounded_pilot.py -v \
  --junitxml=target/sandbox/bounded-pilot-junit.xml
