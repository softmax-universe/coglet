#!/usr/bin/env bash
set -euo pipefail
: "${HARBOR_VERIFIER_LOG_DIR:?required}"
# Build once before running Harbor; verifier execution never downloads/builds.
probe=../driver/target/debug/coglet-interactivity-evals
if "$probe" async-background-survival > "$HARBOR_VERIFIER_LOG_DIR/probe.json"; then
  node ../grade.mjs async-background-survival "$HARBOR_VERIFIER_LOG_DIR/probe.json"
else
  printf '%s\n' '{"reward":0,"reason":"Probe unavailable or failed; prebuild driver as documented"}' > "$HARBOR_VERIFIER_LOG_DIR/reward.json"
  exit 1
fi
