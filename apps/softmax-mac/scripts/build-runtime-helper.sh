#!/usr/bin/env bash
set -euo pipefail
# S5a: the local WAMR runtime runs out of process in Contents/Helpers/cogletd.
# Build both supported CPUs; never bundle a single-architecture developer build
# or fault-injection hooks (ffi-test-hooks is never enabled here).
root="$(cd "$(dirname "$0")/../../.." && pwd)"
destination="${1:?usage: build-runtime-helper.sh /path/to/Contents/Helpers/cogletd}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
# Match the app's deployment target (project.yml) for the WAMR C build and link.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
targets=(aarch64-apple-darwin x86_64-apple-darwin)
if [[ "${COGLET_HELPER_HOST_ONLY:-}" == "1" ]]; then
  # Test-only fast path (RuntimeHostTests on CI runners); release never sets it.
  targets=("$(rustc -vV | sed -n 's/^host: //p')")
fi
for target in "${targets[@]}"; do
  cargo build --locked --release --manifest-path "$root/Cargo.toml" -p coglet-runtime \
    --bin cogletd --features native-engine --target "$target" -j 2
done
mkdir -p "$(dirname "$destination")"
# A failed build/merge never replaces an existing bundled helper.
staging="$(mktemp "$(dirname "$destination")/.cogletd.XXXXXX")"
trap 'rm -f "$staging"' EXIT
if [[ "${#targets[@]}" == 1 ]]; then
  cp "$CARGO_TARGET_DIR/${targets[0]}/release/cogletd" "$staging"
else
  lipo -create \
    "$CARGO_TARGET_DIR/aarch64-apple-darwin/release/cogletd" \
    "$CARGO_TARGET_DIR/x86_64-apple-darwin/release/cogletd" \
    -output "$staging"
  lipo "$staging" -verify_arch arm64
  lipo "$staging" -verify_arch x86_64
fi
# mktemp creates 0600 and `cp` onto it keeps that mode: make it runnable first.
chmod 755 "$staging"
# Capture first: `grep -q` under pipefail would SIGPIPE the helper and fail.
features="$("$staging" --features)"
[[ "$features" == "engine=wamr "* ]] || { echo "cogletd lacks the WAMR engine: $features" >&2; exit 1; }
mv -f "$staging" "$destination"
