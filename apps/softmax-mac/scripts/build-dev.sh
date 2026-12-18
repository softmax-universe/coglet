#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
install=0
case "${1:-}" in
  --install) install=1; export SOFTMAX_REQUIRE_DEV_IDENTITY=1 ;;
  "") ;;
  *) printf 'Usage: %s [--install]\n' "$0" >&2; exit 2 ;;
esac
[[ $# -le 1 ]] || { printf 'Usage: %s [--install]\n' "$0" >&2; exit 2; }
# Read the minimum from the spec so the preflight cannot drift from XcodeGen.
python3 scripts/check-xcodegen.py "$(xcodegen --version)" project.yml
# Contents/Helpers/{softmax-hub-link,cogletd,coglet-hub,coglet-browser-host} are built by the
# project post-build phases and signed inside-out by sign-dev.sh. Local Debug
# builds opt into host-only dev helpers unless the caller overrides them.
export COGLET_HELPER_HOST_ONLY="${COGLET_HELPER_HOST_ONLY:-1}"
export SOFTMAX_HUB_HELPER_HOST_ONLY="${SOFTMAX_HUB_HELPER_HOST_ONLY:-1}"
export COGLET_HELPER_DEV_DEBUG="${COGLET_HELPER_DEV_DEBUG:-1}"
xcodegen generate
xcodebuild -project Softmax.xcodeproj -scheme Softmax -configuration Debug \
  -destination 'platform=macOS' -derivedDataPath build build CODE_SIGNING_ALLOWED=NO
bash scripts/sign-dev.sh "$PWD/build/Build/Products/Debug/Softmax.app"
if [[ "$install" == 1 ]]; then
  python3 scripts/install-dev.py "$PWD/build/Build/Products/Debug/Softmax.app"
else
  printf 'Open: %s/build/Build/Products/Debug/Softmax.app\n' "$PWD"
fi
