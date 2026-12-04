#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
destination="${1:?usage: build-mcp-helper.sh /path/to/Contents/Helpers/SoftmaxMCPHost}"
# Match the existing universal helper policy. Host-only is a PR/merge-group
# optimization; release/main builds produce both slices.
architectures=(arm64 x86_64)
if [[ "${SOFTMAX_HUB_HELPER_HOST_ONLY:-}" == "1" ]]; then
  architectures=("$(uname -m)")
fi
binaries=()
for arch in "${architectures[@]}"; do
  swift build --package-path "$root/MCPHost" --configuration release \
    --arch "$arch" --scratch-path "$root/MCPHost/.build-$arch" --product SoftmaxMCPHost
  # Swift's native and legacy build systems use different output layouts. Ask
  # the same toolchain/configuration instead of assuming the legacy triple path.
  bin_dir="$(swift build --package-path "$root/MCPHost" --configuration release \
    --arch "$arch" --scratch-path "$root/MCPHost/.build-$arch" --show-bin-path)"
  binaries+=("$bin_dir/SoftmaxMCPHost")
done
mkdir -p "$(dirname "$destination")"
staging="$(mktemp "$(dirname "$destination")/.SoftmaxMCPHost.XXXXXX")"
trap 'rm -f "$staging"' EXIT
if [[ "${#architectures[@]}" == 1 ]]; then
  cp "${binaries[0]}" "$staging"
else
  lipo -create "${binaries[@]}" -output "$staging"
fi
for arch in "${architectures[@]}"; do lipo "$staging" -verify_arch "$arch"; done
chmod 755 "$staging"
mv -f "$staging" "$destination"
