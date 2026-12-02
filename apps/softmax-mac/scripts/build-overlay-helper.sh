#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
destination="${1:?usage: build-overlay-helper.sh /path/to/Contents/Helpers/SoftmaxOverlayWorker}"
mkdir -p "$(dirname "$destination")"
staging="$(mktemp -d "$(dirname "$destination")/.overlay-build.XXXXXX")"
trap 'rm -rf "$staging"' EXIT
for arch in arm64 x86_64; do
  xcrun swiftc -O -swift-version 6 -target "$arch-apple-macos14.0" \
    "$root/OverlayWorkerSupport/OverlayWorkerProtocol.swift" "$root/OverlayWorker/main.swift" \
    -framework JavaScriptCore -framework CoreText -framework Security \
    -o "$staging/$arch"
done
lipo -create "$staging/arm64" "$staging/x86_64" -output "$staging/SoftmaxOverlayWorker"
lipo "$staging/SoftmaxOverlayWorker" -verify_arch arm64
lipo "$staging/SoftmaxOverlayWorker" -verify_arch x86_64
chmod 755 "$staging/SoftmaxOverlayWorker"
mv -f "$staging/SoftmaxOverlayWorker" "$destination"
