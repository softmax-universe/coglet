#!/usr/bin/env bash
set -euo pipefail
# Build the app-owned transport for both supported CPUs; never inherit a
# single-architecture developer build as the distributable helper.
script_dir="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$script_dir/.." && pwd)"
destination="${1:?usage: build-hub-helper.sh /path/to/Contents/Helpers/softmax-hub-link}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/HubTransport/target}"
HOST_ONLY=0
if [[ "${SOFTMAX_HUB_HELPER_HOST_ONLY:-}" == "1" || "${COGLET_HELPER_HOST_ONLY:-}" == "1" ]]; then
  HOST_ONLY=1
fi
# shellcheck source=helper-build-common.sh
source "$script_dir/helper-build-common.sh"
package_rust_helper "$root/HubTransport/Cargo.toml" "softmax-hub-link" "softmax-hub-link" "$destination" "" 0
