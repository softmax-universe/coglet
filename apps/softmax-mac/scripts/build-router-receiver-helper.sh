#!/usr/bin/env bash
set -euo pipefail
# Managed Role::Device receiver, distinct from the app-supervised softmax-runtime.
script_dir="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$script_dir/../../.." && pwd)"
destination="${1:?usage: build-router-receiver-helper.sh /path/to/Contents/Helpers/coglet-router-receiver}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
HOST_ONLY=0
if [[ "${COGLET_HELPER_HOST_ONLY:-}" == "1" ]]; then
  HOST_ONLY=1
fi
# shellcheck source=helper-build-common.sh
source "$script_dir/helper-build-common.sh"
# Repeated --features keeps each feature a distinct CSV argument.
package_rust_helper "$root/Cargo.toml" "coglet-runtime" "cogletd" "$destination" "--no-default-features,--features,native-engine,--features,device" router-receiver
