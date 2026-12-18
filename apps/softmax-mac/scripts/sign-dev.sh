#!/usr/bin/env bash
set -euo pipefail
# Development only. Release signing/notarization is a separate pipeline.
app_dir="${1:?usage: sign-dev.sh /path/to/Softmax.app}"
[[ -d "$app_dir/Contents" ]] || { printf 'Not an app bundle: %s\n' "$app_dir" >&2; exit 1; }
root="$(cd "$(dirname "$0")/.." && pwd)"
pin="${SOFTMAX_DEV_IDENTITY_FILE:-$root/.dev-signing-identity}"
identities="$(security find-identity -v -p codesigning)"
identity="${SOFTMAX_DEV_SIGNING_IDENTITY:-}"
if [[ -z "$identity" && -f "$pin" ]]; then
  IFS= read -r identity < "$pin"
  [[ -n "$identity" && "$identity" != '-' ]] || { printf 'Invalid pinned identity: %s\n' "$pin" >&2; exit 1; }
fi
if [[ -z "$identity" ]]; then
  identity="$(printf '%s\n' "$identities" | python3 -c '
import re,sys
found=list(dict.fromkeys(re.findall(r"^\s*\d+\)\s+([0-9A-Fa-f]{40})\s",sys.stdin.read(),re.M)))
print(found[0] if len(found)==1 else "-")
')"
fi
if [[ "$identity" != '-' ]]; then
  # Require a certificate fingerprint, not a potentially ambiguous common name.
  [[ "$identity" =~ ^[0-9A-Fa-f]{40}$ ]] && [[ "$identities" == *"$identity"* ]] || {
    printf 'Selected/pinned signing identity is unavailable. Restore its keychain private key or explicitly select SOFTMAX_DEV_SIGNING_IDENTITY (40-character SHA-1). No silent identity rotation.\n' >&2
    exit 1
  }
  printf '%s\n' "$identity" > "$pin"
else
  if [[ "${SOFTMAX_REQUIRE_DEV_IDENTITY:-0}" == 1 ]]; then
    printf 'A stable development signing identity is required; refusing ad-hoc signing. Set SOFTMAX_DEV_SIGNING_IDENTITY to an available 40-character SHA-1 fingerprint.\n' >&2
    exit 1
  fi
  printf 'WARNING: ad-hoc fallback; microphone grants may NOT survive rebuilds. Set SOFTMAX_DEV_SIGNING_IDENTITY to a stable keychain certificate fingerprint.\n' >&2
fi
# Share the code inventory and signature readback with the release pipeline.
python3 "$root/scripts/release.py" --sign-development "$app_dir" "$identity"
codesign -d -r- "$app_dir"
printf 'Dev identity: %s\n' "$identity"
