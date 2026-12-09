#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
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
printf 'Open: %s/build/Build/Products/Debug/Softmax.app\n' "$PWD"
