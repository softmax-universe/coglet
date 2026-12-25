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
  work-hub)
    # Its coglets do whole Chrome tasks (ADR-0067).
    package="coglet-hub"; binary="coglet-hub"; extra="--features,chrome-coglets"
    ;;
  *) usage ;;
esac
# Xcode runs helper phases concurrently. The hub, browser and router binaries
# share a Cargo package but use different feature sets; Cargo may prune another
# invocation's top-level outputs after releasing its build lock. Give each
# helper its own output directory by default, unless a sequential CI prebuild
# opts into a shared target directory via SOFTMAX_SHARED_CARGO_TARGET_DIR=1.
if [[ "${SOFTMAX_SHARED_CARGO_TARGET_DIR:-0}" == "1" ]]; then
  helper_target_dir="${CARGO_TARGET_DIR:-$target_dir}"
else
  helper_target_dir="${CARGO_TARGET_DIR:-$target_dir}/softmax-helpers/$binary"
fi
# Xcode runs this script once per app target (Softmax and SoftmaxProofApp) in
# parallel with the same per-helper target dir. Cargo can leave the uplifted
# binary missing/non-executable for a sibling that validates right after its own
# build ("arch: ... isn't executable"). Serialize whole invocations per target
# dir with a flock the kernel drops on process exit (re-exec keeps the fd).
# Resolve aliases (including trailing slashes and symlinks) before locking.
mkdir -p "$helper_target_dir"
helper_target_dir="$(cd "$helper_target_dir" && pwd -P)"
if [[ "${SOFTMAX_HELPER_LOCK_HELD:-}" != "$helper_target_dir" ]]; then
  export SOFTMAX_HELPER_LOCK_HELD="$helper_target_dir"
  exec python3 -c 'import fcntl, os, sys
fd = os.open(sys.argv[1], os.O_RDWR | os.O_CREAT, 0o644)
fcntl.flock(fd, fcntl.LOCK_EX)
os.set_inheritable(fd, True)
os.execv(sys.argv[2], sys.argv[2:])' "$helper_target_dir/.softmax-helper.lock" /usr/bin/env bash "$0" "$@"
fi
export CARGO_TARGET_DIR="$helper_target_dir"
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
# shellcheck source=helper-build-common.sh
source "$script_dir/helper-build-common.sh"
package_rust_helper "$manifest" "$package" "$binary" "$destination" "$extra" "$check"
