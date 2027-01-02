#!/usr/bin/env bash
# Packs a built checkout for the planner evaluation (dev/character.mjs):
#
#   dev/eval-bundle.sh SOURCE OUT
#
# SOURCE is a checkout of this repository after surfaces/browser-runtime/build.sh. OUT gets
# coglet-browser-eval-COMMIT.tar.gz with the tracked files of the browser runtime as that
# commit has them, what build.sh made, manifest.json, SHA256SUMS and smoke.sh, and the
# archive's own hash beside it. The same input gives the same bytes.
set -euo pipefail
export LC_ALL=C
here="$(cd "$(dirname "$0")" && pwd)"
source="$(cd "$1" && pwd)"
mkdir -p "$2"
out="$(cd "$2" && pwd)"
runtime="$source/surfaces/browser-runtime"
commit="$(git -C "$source" rev-parse HEAD)"
git -C "$source" diff --quiet HEAD || { echo "tracked files differ from $commit" >&2; exit 1; }
[[ -f "$runtime/build/web/core.wasm" ]] || { echo "run build.sh first" >&2; exit 1; }
name="coglet-browser-eval-$commit"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/$name"
git -C "$runtime" ls-files -z . | (cd "$runtime" && xargs -0 cp -P --parents -t "$stage/$name")
cp -R "$runtime/build" "$stage/$name/build"
cp "$here/eval-smoke.sh" "$stage/$name/smoke.sh"
rustc="$(cd "$runtime" && rustc --version)" # The toolchain that SOURCE pins.
cat > "$stage/$name/manifest.json" <<JSON
{
  "source": { "repository": "softmax-universe/coglet", "commit": "$commit" },
  "built_with": { "rustc": "$rustc", "script": "build.sh" },
  "needs": {
    "node": "24",
    "npm": { "playwright": "1.65.2" },
    "browser": "the Chromium of that Playwright",
    "python": "3, for dev/character.py only"
  },
  "not_included": {
    "cogorad": "Cogora server that dev/character.mjs starts",
    "cogora-adapter": "its chat adapter",
    "model_key": "only for a run against a real model"
  }
}
JSON
(cd "$stage/$name" && find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS)
tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner --format=gnu --mode=u+rwX,go+rX,go-w \
  -C "$stage" -cf - "$name" | gzip -n -9 > "$out/$name.tar.gz"
(cd "$out" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
