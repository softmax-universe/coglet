#!/usr/bin/env bash
# Six named native ADR-0019 gates; success alone does not publish policy-v0.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${COGLET_M3_EVIDENCE_DIR:?explicit retained native evidence directory required}"
# Keep protected tool/venv copies live; each exact inventory refuses zero tests.
mkdir -p "$COGLET_M3_EVIDENCE_DIR"
source scripts/check_m3_world.sh > "$COGLET_M3_EVIDENCE_DIR/../m3-component.log"
python3 - <<'PY'
import importlib.util, os
from pathlib import Path
spec = importlib.util.spec_from_file_location("check", "crates/coglet-hub/check_r3.py")
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)
root = Path(os.environ["COGLET_M3_EVIDENCE_DIR"])
check.validate_report((root.parent / "m3-component.log").read_text(),
                      {"native_world_operator_exact_build_rejection_and_immutable_custody"})
for gate in check.M3_TESTS.values():
    check.run_inventory("operator_saga", root / f"{gate}.log", {gate}, exact=True, ignored=True)
for control in sorted(check.M3_SEAM_TESTS | check.M3_ROLLBACK_TESTS | check.M3_REMAINING_TESTS):
    check.run_inventory("operator_saga", root / f"{control}.log", {control}, exact=True, ignored=True)
check.m3_files(root)
PY
