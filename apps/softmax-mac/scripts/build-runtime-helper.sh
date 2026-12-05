#!/usr/bin/env bash
set -euo pipefail
# S5a: the local WAMR runtime runs out of process in Contents/Helpers/cogletd.
# Build both supported CPUs; never bundle a single-architecture developer build
# or fault-injection hooks (ffi-test-hooks is never enabled here).
script_dir="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$script_dir/../../.." && pwd)"
destination="${1:?usage: build-runtime-helper.sh /path/to/Contents/Helpers/cogletd}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
# Match the app's deployment target (project.yml) for the WAMR C build and link.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
HOST_ONLY=0
if [[ "${COGLET_HELPER_HOST_ONLY:-}" == "1" ]]; then
  HOST_ONLY=1
fi
# shellcheck source=helper-build-common.sh
source "$script_dir/helper-build-common.sh"
package_rust_helper "$root/Cargo.toml" "coglet-runtime" "softmax-runtime" "$destination" "--no-default-features,--features,native-engine" 1
