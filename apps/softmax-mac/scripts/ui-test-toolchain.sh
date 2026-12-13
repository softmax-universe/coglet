#!/usr/bin/env bash
# XCUITest products carry SDK/toolchain assumptions in addition to Mach-O architecture.
set -euo pipefail
{
  uname -m
  sw_vers -productVersion
  sw_vers -buildVersion
  xcode-select -p
  xcodebuild -version
  swift --version
  xcrun --sdk macosx --show-sdk-build-version
  git rev-parse HEAD
} | shasum -a 256 | cut -d ' ' -f 1
