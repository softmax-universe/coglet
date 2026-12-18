#!/usr/bin/env bash
# Package one Rust helper; Swift MCP/overlay builders have separate toolchains.
set -euo pipefail
script_dir="$(cd "$(dirname "$0")" && pwd)"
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
    package="coglet-hub"; binary="coglet-router-receiver"
    extra="--no-default-features,--features,browser-installed-host"; check=router-receiver
    ;;
  work-hub) package="coglet-hub"; binary="coglet-hub" ;;
  *) usage ;;
esac
# Xcode runs helper phases concurrently. The hub, browser and router binaries
# share a Cargo package but use different feature sets; Cargo may prune another
# invocation's top-level outputs after releasing its build lock. Give each
# helper its own output directory by default, unless a sequential CI prebuild
# opts into a shared target directory via SOFTMAX_SHARED_CARGO_TARGET_DIR=1.
if [[ "${SOFTMAX_SHARED_CARGO_TARGET_DIR:-0}" == "1" ]]; then
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$target_dir}"
else
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$target_dir}/softmax-helpers/$binary"
fi
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
# shellcheck source=helper-build-common.sh
source "$script_dir/helper-build-common.sh"
package_rust_helper "$manifest" "$package" "$binary" "$destination" "$extra" "$check"
