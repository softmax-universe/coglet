#!/usr/bin/env bash
# Factory guest proof plus real/mock runtime database qualification.
# The existing required Rust job invokes this owned entry point; the workflow
# step's old 'not runtime DB conformance' label predates the milestone D gate.
set -euo pipefail
cd "$(dirname "$0")/../.."
jobs_args=()
if [ -n "${CARGO_BUILD_JOBS:-}" ]; then
  jobs_args=("-j${CARGO_BUILD_JOBS}")
fi
cargo test --locked "${jobs_args[@]}" -p coglet-guest-rust --features database --test database
cargo clippy --locked "${jobs_args[@]}" -p coglet-guest-rust --features database --all-targets -- -D warnings
cargo fmt -p coglet-factory -p coglet-factory-host -- --check
CARGO_TARGET_DIR="$PWD/target" bash scripts/check_m3_world.sh cargo test -p coglet-factory -p coglet-factory-host --manifest-path coglets/factory/Cargo.toml --locked "${jobs_args[@]}"
CARGO_TARGET_DIR=target cargo clippy -p coglet-factory -p coglet-factory-host --manifest-path coglets/factory/Cargo.toml --locked --all-targets "${jobs_args[@]}" -- -D warnings
CARGO_TARGET_DIR=target/factory RUSTFLAGS='-C link-arg=--max-memory=16777216' cargo build -p coglet-factory --manifest-path coglets/factory/Cargo.toml --locked --target wasm32-wasip1 --release "${jobs_args[@]}"
uv run --with wasmtime --with cbor2 python3 coglets/factory/tests/test_wasm.py -v
python3 crates/coglet-runtime/tools/check-database.py
cargo test --test promotion --locked "${jobs_args[@]}" -p coglet-hub --features factory-source  -- factory_source:: --test-threads=1
cargo test --locked "${jobs_args[@]}" -p coglet-hub --features factory-source --lib source_clock_fence
cargo clippy --locked "${jobs_args[@]}" -p coglet-hub --features factory-source --lib -- -D warnings
