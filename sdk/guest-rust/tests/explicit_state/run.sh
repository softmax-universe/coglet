#!/usr/bin/env bash
# Keep runtime/provider dependencies in the host qualification harness.
set -euo pipefail
fixture=$(cd "$(dirname "$0")" && pwd)
export COGLET_REPO=$(cd "$fixture/../../../.." && pwd)
cd "$COGLET_REPO"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$COGLET_REPO/target}"
cp Cargo.lock "$work/Cargo.lock"
cat > "$work/Cargo.toml" <<MANIFEST
[package]
name = "explicit-state-qualification"
version = "0.0.0"
edition = "2024"
publish = false

[lib]
path = "$fixture/guest.rs"
crate-type = ["cdylib"]
test = false

[[test]]
name = "explicit_state_runtime"
path = "$fixture/host.rs"

[dependencies]
coglet-guest-rust = { path = "$COGLET_REPO/sdk/guest-rust" }
coglet-types = { path = "$COGLET_REPO/crates/coglet-types" }

[target.'cfg(not(target_arch = "wasm32"))'.dev-dependencies]
coglet-runtime = { path = "$COGLET_REPO/crates/coglet-runtime", default-features = false, features = ["native-engine"] }
coglet-engine-wamr = { path = "$COGLET_REPO/crates/coglet-engine-wamr" }
coglet-llm = { path = "$COGLET_REPO/crates/coglet-llm" }
hex = "0.4"
serde_json = "1"
tempfile = "3"
MANIFEST
# Resolve the temporary package against the repository's copied lockfile.
cargo metadata --manifest-path "$work/Cargo.toml" --format-version 1 >/dev/null
cargo rustc --locked --manifest-path "$work/Cargo.toml" --target wasm32-wasip1 \
    --release --lib -- -C link-arg=--max-memory=16777216
export COGLET_EXPLICIT_STATE_WASM="$CARGO_TARGET_DIR/wasm32-wasip1/release/explicit_state_qualification.wasm"
cargo run --locked -p coglet-guest-rust --example qualify_guest -- "$COGLET_EXPLICIT_STATE_WASM"
cargo test --locked --manifest-path "$work/Cargo.toml" --test explicit_state_runtime
