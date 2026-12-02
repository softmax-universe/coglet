#!/bin/bash
set -uo pipefail
W=/Users/daveey/.hermes/kanban/workspaces/t_01a21f98abd81602
cd "$W/repo/surfaces/face-mac" || exit 2
export PATH="$HOME/.bb-hermes/swift-shim/bin:$PATH"
export BB_SWIFT_LOCK_TIMEOUT=7200
test "$(git rev-parse HEAD)" = 0e5ab531229fc50c5e69f7da0b0f46b6c97e2fee || exit 3
test -z "$(git status --porcelain)" || exit 3
swift test > "$W/production-route-tests-rune1c0eda3.log" 2>&1
printf '%s\n' "$?" > "$W/production-route-tests-rune1c0eda3.rc"
swift build -c release --product face-acoustic > "$W/production-route-build-rune1c0eda3.log" 2>&1
printf '%s\n' "$?" > "$W/production-route-build-rune1c0eda3.rc"
