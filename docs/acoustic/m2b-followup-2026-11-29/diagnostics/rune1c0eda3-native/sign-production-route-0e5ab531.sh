#!/bin/bash
# Owner-terminal ONLY: sign the PR228 bounded normal-route 0e5ab531 face-acoustic build with the original
# identity into a NEW isolated bundle. No launch, no microphone request, no audio,
# no ACL/TCC/daemon change. Existing bundles are untouched.
set -euo pipefail
ROOT=/Users/daveey/.hermes/kanban/workspaces/t_01a21f98abd81602
# Full native tests and release build actually PASS for this source.
# Signing authorizes TWO SOUNDLESS normal-path diagnostic cycles ONLY.
# It is NOT hardware, acoustic, AEC, review, CI or merge clearance.
test "$(<"$ROOT/production-route-tests-rune1c0eda3.rc")" = 0
test "$(<"$ROOT/production-route-build-rune1c0eda3.rc")" = 0
cd "$ROOT/repo"
test "$(git rev-parse HEAD)" = 0e5ab531229fc50c5e69f7da0b0f46b6c97e2fee
test -z "$(git status --porcelain)"
BIN="$PWD/surfaces/face-mac/.build/release/face-acoustic"
test "$(shasum -a 256 "$BIN" | cut -d ' ' -f 1)" = 411cad5ac80756de88d4b581644db8f56d56e1d2c4693f4539b0b3f34c1caf0c || { echo "binary hash mismatch"; exit 4; }
SRC="$ROOT/default-input-signed-ff7c026/FaceAcoustic.app"
DEST="$ROOT/production-route-signed-0e5ab531"
test ! -e "$DEST" || { echo "destination exists"; exit 3; }
KC="$HOME/Library/Keychains/login.keychain-db"
IDENTITY=06D35E0DA123469AAF6A1A3F9B5EE39CFD1617AF
REQ='identifier "com.softmax.coglet.faceacoustic" and certificate leaf = H"06D35E0DA123469AAF6A1A3F9B5EE39CFD1617AF"'
security find-identity -v -p codesigning "$KC" | grep -q "$IDENTITY"
test "$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$SRC/Contents/Info.plist")" = com.softmax.coglet.faceacoustic
STAGE="$(mktemp -d "$ROOT/sign-production-route.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/FaceAcoustic.app/Contents/MacOS"
cp "$SRC/Contents/Info.plist" "$STAGE/FaceAcoustic.app/Contents/Info.plist"
cp "$BIN" "$STAGE/FaceAcoustic.app/Contents/MacOS/face-acoustic"
# Password stays in the owner's native tty only.
security unlock-keychain "$KC"
codesign --force --keychain "$KC" -s "$IDENTITY" --identifier com.softmax.coglet.faceacoustic "$STAGE/FaceAcoustic.app"
codesign --verify --strict -R="$REQ" "$STAGE/FaceAcoustic.app"
mkdir "$DEST"
mv "$STAGE/FaceAcoustic.app" "$DEST/FaceAcoustic.app"
codesign --verify --strict -R="$REQ" "$DEST/FaceAcoustic.app" && echo signed_ok
codesign -dvv "$DEST/FaceAcoustic.app" 2>&1 | grep -E '^(CDHash|Authority|TeamIdentifier|Identifier)='
