#!/usr/bin/env bash
# The smoke test of an unpacked evaluation bundle (dev/eval-bundle.sh puts it there as
# smoke.sh). It needs no network, model, key or Cogora, only Node and Playwright:
#
#   NODE_PATH=DEPS/node_modules ./smoke.sh
#
# It does not run dev/character.mjs itself, which needs cogorad and its chat adapter.
set -euo pipefail
cd "$(dirname "$0")"
sha256sum --check --strict --quiet SHA256SUMS
# The page tools below run from web/, so what was built has to hold the same files.
(cd web && find . -type f -print0) | while IFS= read -r -d '' file; do cmp "web/$file" "build/web/$file"; done
node --check dev/character.mjs
node --input-type=module -e '
import { readFileSync, readdirSync } from "node:fs";
await import("./dev/server.mjs"); // What character.mjs imports, with its fixtures.
const wasms = ["build/web/core.wasm",
  ...Object.values(JSON.parse(readFileSync("guests/manifests.json"))).map((demo) => `build/${demo.wasm}`)];
for (const wasm of wasms) await WebAssembly.compile(readFileSync(wasm));
'
node --test dev/budget.test.mjs
node dev/page-tools.test.mjs
echo "PASS offline smoke of the evaluation bundle"
