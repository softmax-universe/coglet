#!/usr/bin/env bash
# Package one Rust helper; Swift MCP/overlay builders have separate toolchains.
set -euo pipefail
script_dir="$(cd "$(dirname "$0")" && pwd)"
app="$(cd "$script_dir/.." && pwd)"
repo="$(cd "$script_dir/../../.." && pwd)"
usage() { echo "usage: build-helper.sh {hub|runtime|browser|router-receiver|work-hub} DESTINATION" >&2; exit 64; }
[[ $# == 2 && -n "$2" ]] || usage
helper="$1"
destination="$2"
manifest="$repo/Cargo.toml"
target_dir="$repo/target"
extra=""
check=0
HOST_ONLY="${COGLET_HELPER_HOST_ONLY:-0}"
case "$helper" in
  hub)
    manifest="$app/HubTransport/Cargo.toml"
    target_dir="$app/HubTransport/target"
    package="softmax-hub-link"; binary="softmax-hub-link"
    [[ "${SOFTMAX_HUB_HELPER_HOST_ONLY:-}" != "1" ]] || HOST_ONLY=1
    ;;
  runtime)
    # App-supervised WAMR child; never enable fault-injection hooks.
    package="coglet-runtime"; binary="softmax-runtime"
    extra="--no-default-features,--features,native-engine"; check=1
    ;;
  browser)
    # Installed browser authority stays out of the generic hub/app image.
    package="coglet-hub"; binary="browser-installed-host"
    extra="--no-default-features,--features,browser-installed-host"; check=browser-installed-host
    ;;
  router-receiver)
    # Managed Role::Device receiver, distinct from the app-supervised runtime.
    package="coglet-hub"; binary="browser-installed-host"
    extra="--no-default-features,--features,browser-router-receiver"; check=router-receiver
    ;;
  work-hub) package="coglet-hub"; binary="coglet-hub" ;;
  *) usage ;;
esac
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$target_dir}"
if [[ "$helper" != hub ]]; then
  export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
fi
# shellcheck source=helper-build-common.sh
source "$script_dir/helper-build-common.sh"
package_rust_helper "$manifest" "$package" "$binary" "$destination" "$extra" "$check"
