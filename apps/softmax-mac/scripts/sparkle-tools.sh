#!/bin/bash
set -euo pipefail
# The tools and the signed-feed format must match the framework in project.yml.
root="${1:?usage: sparkle-tools.sh /path/to/tools}"
mkdir -p "$root"
archive="$(mktemp "$root/sparkle.XXXXXX")"
trap 'rm -f "$archive"' EXIT
# Retry stalls and dropped connections too, which plain --retry does not.
curl --fail --location --retry 5 --retry-all-errors --connect-timeout 20 \
  --speed-limit 1024 --speed-time 20 https://github.com/sparkle-project/Sparkle/releases/download/2.10.1/Sparkle-2.10.1.tar.xz -o "$archive"
printf '%s  %s\n' 1a856d2a9edb8e628de88121d7be04cf0e2167f8641650b78fca00b14244cf27 "$archive" | shasum -a 256 --check
tar -xf "$archive" -C "$root"
test -x "$root/bin/sign_update"
test -x "$root/bin/generate_appcast"
