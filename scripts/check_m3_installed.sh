#!/usr/bin/env bash
# Two native installed joins only; NOT six-gate acceptance or qualified freeze.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${COGLET_M3_EVIDENCE_DIR:?explicit retained native evidence directory required}"
# Keep the existing protected tool/venv copies live through both installed tests.
source scripts/check_m3_world.sh
for gate in gridbot_candidate_promotes_after_native_evaluation cartpole_candidate_rejects_failed_evaluation; do
  cargo test --locked -p coglet-hub --features r3-qualification --test operator_saga "$gate" -- --ignored --exact --nocapture --test-threads=1
done
