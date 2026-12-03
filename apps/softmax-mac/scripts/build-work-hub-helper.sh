#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/../../.." && pwd)"
destination="${1:?usage: build-work-hub-helper.sh /path/to/Contents/Helpers/coglet-hub}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
targets=(aarch64-apple-darwin x86_64-apple-darwin)
if [[ "${COGLET_HELPER_HOST_ONLY:-}" == "1" ]]; then
  targets=("$(rustc -vV | sed -n 's/^host: //p')")
fi
for target in "${targets[@]}"; do
  cargo build --locked --release --manifest-path "$root/Cargo.toml" -p coglet-hub \
    --bin coglet-hub --target "$target"
done
mkdir -p "$(dirname "$destination")"
staging="$(mktemp "$(dirname "$destination")/.coglet-hub.XXXXXX")"
trap 'rm -f "$staging"' EXIT
if [[ "${#targets[@]}" == 1 ]]; then
  cp "$CARGO_TARGET_DIR/${targets[0]}/release/coglet-hub" "$staging"
else
  lipo -create \
    "$CARGO_TARGET_DIR/aarch64-apple-darwin/release/coglet-hub" \
    "$CARGO_TARGET_DIR/x86_64-apple-darwin/release/coglet-hub" \
    -output "$staging"
  lipo "$staging" -verify_arch arm64
  lipo "$staging" -verify_arch x86_64
fi
chmod 755 "$staging"
mv -f "$staging" "$destination"
