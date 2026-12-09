#!/usr/bin/env bash
set -euo pipefail
# Separate finite installed browser composition. WAMR remains in this child;
# never enable its authority in the generic coglet-hub or the Swift app image.
script_dir="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$script_dir/../../.." && pwd)"
destination="${1:?usage: build-browser-helper.sh /path/to/Contents/Helpers/coglet-browser-host}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
HOST_ONLY=0
if [[ "${COGLET_HELPER_HOST_ONLY:-}" == "1" ]]; then
  HOST_ONLY=1
fi
# shellcheck source=helper-build-common.sh
source "$script_dir/helper-build-common.sh"
package_rust_helper "$root/Cargo.toml" "coglet-hub" "browser-installed-host" "$destination" "--no-default-features,--features,browser-installed-host" browser-installed-host
