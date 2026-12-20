#!/usr/bin/env bash
# XCUITest products carry SDK/toolchain assumptions in addition to Mach-O architecture.
set -euo pipefail
{
  # Swift #filePath source-bound guards retain absolute checkout paths. Reuse
  # only at the same root; a different workspace must take the local-build path.
  git rev-parse --show-toplevel
  uname -m
  sw_vers -productVersion
  sw_vers -buildVersion
  xcode-select -p
  xcodebuild -version
  swift --version
  xcrun --sdk macosx --show-sdk-build-version
  git rev-parse HEAD
} | shasum -a 256 | cut -d ' ' -f 1
