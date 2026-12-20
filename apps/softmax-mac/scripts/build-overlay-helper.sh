#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
destination="${1:?usage: build-overlay-helper.sh /path/to/Contents/Helpers/SoftmaxOverlayWorker}"
mkdir -p "$(dirname "$destination")"
staging="$(mktemp -d "$(dirname "$destination")/.overlay-build.XXXXXX")"
trap 'rm -rf "$staging"' EXIT
architectures=(arm64 x86_64)
if [[ "${SOFTMAX_HUB_HELPER_HOST_ONLY:-}" == "1" ]]; then
  architectures=("$(uname -m)")
fi
for arch in "${architectures[@]}"; do
  xcrun swiftc -O -swift-version 6 -target "$arch-apple-macos14.0" \
    "$root/OverlayWorkerSupport/OverlayWorkerProtocol.swift" "$root/OverlayWorker/main.swift" \
    -framework JavaScriptCore -framework CoreText -framework Security \
    -o "$staging/$arch"
done
if [[ "${#architectures[@]}" == 1 ]]; then
  cp "$staging/${architectures[0]}" "$staging/SoftmaxOverlayWorker"
else
  lipo -create "$staging/arm64" "$staging/x86_64" -output "$staging/SoftmaxOverlayWorker"
fi
for arch in "${architectures[@]}"; do
  lipo "$staging/SoftmaxOverlayWorker" -verify_arch "$arch"
done
chmod 755 "$staging/SoftmaxOverlayWorker"
mv -f "$staging/SoftmaxOverlayWorker" "$destination"