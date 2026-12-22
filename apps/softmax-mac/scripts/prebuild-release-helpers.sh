#!/usr/bin/env bash
# Warm the universal helper builds that Xcode's script phases run one at a time.
# This only fills Cargo and SwiftPM build directories. The archive still runs
# build-helper.sh and build-mcp-helper.sh, which verify and install every helper.
set -euo pipefail
script_dir="$(cd "$(dirname "$0")" && pwd)"
: "${SOFTMAX_SHARED_CARGO_TARGET_DIR:?set to 1 so the archive reuses this output}"
: "${MACOSX_DEPLOYMENT_TARGET:?set to the deployment target in project.yml}"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
rustup target add aarch64-apple-darwin x86_64-apple-darwin
bash "$script_dir/build-mcp-helper.sh" "$out/SoftmaxMCPHost" &
mcp=$!
# These share one Cargo target directory, so they run in turn and reuse
# each other's dependencies instead of compiling them again.
for helper in browser router-receiver work-hub runtime hub; do
  bash "$script_dir/build-helper.sh" "$helper" "$out/$helper"
done
wait "$mcp"
