#!/usr/bin/env bash
# Component custody proof only; NOT the six installed M3 acceptance gates.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${TMPDIR:?runtime-owned managed scratch directory required}"
umask 077
private="$(mktemp -d "$TMPDIR/m3-world.XXXXXX")"
trap 'rm -rf "$private"' EXIT
uv venv "$private/python"
uv export --project sim --locked --no-dev --no-emit-project \
  --no-emit-package coglet-gate --no-emit-package coglet-surface \
  --output-file "$private/python/requirements.txt" > /dev/null
uv pip install --python "$private/python/bin/python" --require-hashes \
  -r "$private/python/requirements.txt"
# Exercise orchestration before provisioning immutable executable/source pins.
"$private/python/bin/python" -I -B tests/test_native_operator.py
"$private/python/bin/python" -I -B tests/test_native_operator_lifecycle.py
rustc --edition 2024 --test -D warnings sim/guests/bounded_pilot.rs -o "$private/pilot-tests"
"$private/pilot-tests"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
CARGO_TARGET_DIR="$(realpath -m "$CARGO_TARGET_DIR")"
export CARGO_TARGET_DIR
cargo build --locked -p coglet-transform --bins
cargo build --locked -p coglet-runtime --features native-engine --bin cogletd
cargo build --locked --manifest-path sim/native/Cargo.toml
# Provision private immutable copies, never chmod a developer's checkout, shared
# build cache, system Python or a globally installed dependency.
mkdir -p "$private/source/sim" "$private/source/sdk/surface-python" "$private/source/conformance/abi" "$private/tools"
cp -R sim/coglet_sim "$private/source/sim/"
cp -R sdk/surface-python/coglet_surface "$private/source/sdk/surface-python/"
cp conformance/abi/cases.json "$private/source/conformance/abi/"
cp "$CARGO_TARGET_DIR/debug/cogletd" "$CARGO_TARGET_DIR/debug/coglet-sandbox-proof" "$private/tools/"
chmod -R go-w "$private"
chmod 500 "$private/tools/cogletd" "$private/tools/coglet-sandbox-proof"
export COGLET_WORLD_ROOT="$private/source"
export COGLET_WORLD_PYTHON="$private/python/bin/python"
export COGLET_SANDBOX_DAEMON="$private/tools/cogletd"
export COGLET_SANDBOX_PROOF="$private/tools/coglet-sandbox-proof"
export COGLET_TEST_COGLETD="$private/tools/cogletd"
export COGLET_R3_GITHUB_CLIENT="${COGLET_R3_GITHUB_CLIENT:-$(command -v gh)}"
# New component controls retain actual world/replay bytes before refusal checks.
# A caller may provide an owned durable evidence directory; otherwise this is
# temporary component evidence, never a published six-gate acceptance packet.
export COGLET_STATE_REVIEW_EVIDENCE="${COGLET_STATE_REVIEW_EVIDENCE:-$private/state-review-evidence}"
mkdir -p "$COGLET_STATE_REVIEW_EVIDENCE"
cargo test --locked -p coglet-hub --features r3-qualification --test m3_world -- --nocapture
# Storage-snapshot regression is a helper control, never a native acceptance case.
cargo test --locked -p coglet-hub --features r3-qualification --test operator_saga \
  world_installed::admission_atomic::custody_snapshot_includes_without_rowid_and_exact_values
cargo test --locked -p coglet-hub --features r3-qualification --test operator_saga -- world_installed::native_ world_installed::gridbot_candidate_promotes_after_native_evaluation world_installed::cartpole_candidate_rejects_failed_evaluation --list > "$private/installed.list"
"$private/python/bin/python" -I -B -c '
import pathlib, sys
actual = set(line.removesuffix(": test") for line in pathlib.Path(sys.argv[1]).read_text().splitlines() if line.endswith(": test"))
expected = {"world_installed::gridbot_candidate_promotes_after_native_evaluation", "world_installed::cartpole_candidate_rejects_failed_evaluation", "world_installed::native_world_late_ack_reconciles_without_resigning_or_reexecution", "world_installed::native_world_clock_failures_cannot_revive_cached_receipt", "world_installed::native_world_applied_receipt_and_audit_survive_process_death", "world_installed::native_world_stale_evidence_and_generation_overflow_refuse_without_activation", "world_installed::native_world_signed_human_approval_and_revocation", "world_installed::native_world_reviewed_code_substitutions_refuse_without_activation", "world_installed::native_world_durable_evidence_session_applies_without_clock_reconstruction", "world_installed::native_world_factory_completion_binds_actual_report_proposal", "world_installed::native_world_unverifiable_evidence_guard_refuses_dispatch_and_retirement", "world_installed::native_world_ticketed_factory_candidate_applies_with_original_scope", "world_installed::native_world_factory_ceilings_refuse_without_signing_or_activation", "world_installed::native_world_revoked_receiver_refuses_before_signing", "world_installed::native_world_supervisor_authority_epoch_refuses_original_reports", "world_installed::native_world_ungranted_action_refuses_evaluated_candidate", "world_installed::native_world_ungranted_subscription_refuses_evaluated_candidate"}
assert actual == expected, (actual, expected)
' "$private/installed.list"
cargo test --locked -p coglet-hub --features r3-qualification --test operator_saga -- world_installed::native_ world_installed::gridbot_candidate_promotes_after_native_evaluation world_installed::cartpole_candidate_rejects_failed_evaluation --ignored --nocapture --test-threads=1 | tee "$private/installed.log"
"$private/python/bin/python" -I -B -c '
import pathlib, sys
assert "test result: ok. 17 passed; 0 failed; 0 ignored;" in pathlib.Path(sys.argv[1]).read_text()
' "$private/installed.log"
# One joined named native gate: the same ticketed Store covers proposal writer
# faults, rejected receipts, a competing receiver CAS and actual SIGKILL recovery.
# This is not a substitute for the remaining three named gates or native Mac CI.
cargo test --locked -p coglet-hub --features r3-qualification --test operator_saga \
  world_restart::audit_and_receipts_survive_restart_atomically \
  -- --exact --ignored --nocapture --test-threads=1 | tee "$private/audit-restart.log"
"$private/python/bin/python" -I -B -c '
import pathlib, sys
assert "test result: ok. 1 passed; 0 failed; 0 ignored;" in pathlib.Path(sys.argv[1]).read_text()
' "$private/audit-restart.log"
# Separate Stores/compiled attempts: genuine native step and budget threshold
# equality with actual retained restore, plus missing-observation timeout.
# Private helpers must never be counted as successful acceptance cases.
cargo test --locked -p coglet-hub --features r3-qualification --test operator_saga \
  world_lifecycle::native_world_ -- --list > "$private/lifecycle.list"
"$private/python/bin/python" -I -B -c '
import pathlib, sys
actual = set(line.removesuffix(": test") for line in pathlib.Path(sys.argv[1]).read_text().splitlines() if line.endswith(": test"))
expected = {"world_lifecycle::native_world_live_authority_qualifies_lkg_across_cold_receiver", "world_lifecycle::native_world_budget_equality_restores_retained_lkg", "world_lifecycle::native_world_fresh_health_cannot_rescue_missed_probation_timeout", "world_lifecycle::native_world_same_owner_apply_qualifies_healthy_lkg", "world_lifecycle::native_world_surface_lkg_then_budget_equality_restores_retained_code"}
assert actual == expected, (actual, expected)
' "$private/lifecycle.list"
cargo test --locked -p coglet-hub --features r3-qualification --test operator_saga \
  world_lifecycle::native_world_ -- --ignored --nocapture --test-threads=1 | tee "$private/lifecycle.log"
"$private/python/bin/python" -I -B -c '
import pathlib, sys
assert "test result: ok. 5 passed; 0 failed; 0 ignored;" in pathlib.Path(sys.argv[1]).read_text()
' "$private/lifecycle.log"
