#!/usr/bin/env python3
"""Execute the standalone synthetic compiled-memory gate, without quarantine.

Build one pristine guest, qualify a COPY exactly once, and execute that same
qualified artifact in the native host and sole-Store runner. No production data,
credentials, provider calls or deployment. Run from any cwd with --out ABS_PATH.
Evidence is per invocation, not a reproducible-artifact or deployment attestation.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[2]
COMPILED = {
    "child_work::disclosure::compiled_child_disclosure_admits_full_original_union_without_bytes_or_native_receipt",
    "child_work::disclosure::compiled_child_disclosure_rechecks_retained_source_and_both_full_purpose_unions",
    "child_work::remember::compiled_child_remember_continuation_checks_write_before_history_callback",
    "child_work::remember::compiled_child_remember_continuation_appends_only_new_write_then_recall_and_ask",
    "child_work::remember::compiled_child_remember_continuation_refuses_missing_current_authority_and_grammar_without_new_effects",
    "child_work::compiled_child_retained_runtime_owns_original_locks_and_rechecks_before_observation",
    'child_work::compiled_fresh_child_never_resets_or_adopts_existing_original_session',
    'child_work::compiled_child_completed_history_refuses_fresh_same_target_work_after_parent_revoke',
    'child_work::compiled_independent_child_remember_recall_replay_and_no_parent_success',
    'child_work::compiled_child_semantics_and_independent_grant_refuse_before_admission_or_wal',
    'child_work::compiled_child_clock_loss_after_install_and_begin_never_reexecutes',
    'child_work::compiled_child_completion_audit_failure_retains_original_uncertainty',
    'child_work::compiled_child_post_engine_check_precedes_new_guest_wal_effect',
    'child_work::compiled_child_original_receipt_rechecks_current_authorities_without_wal_effects',
    'child_work::compiled_child_receipt_insert_failure_never_reconciles_or_retries_uncertain_effect',
    'child_work::continuation::compiled_child_continuation_preserves_original_session_after_old_deadline_and_write_revoke',
    'child_work::continuation::compiled_child_continuation_new_parent_uses_completed_child_history_without_old_parent_lease',
    'child_work::continuation::compiled_child_continuation_refusals_never_touch_original_wal_or_reserve_new_epoch',
    'child_work::continuation::compiled_child_continuation_preserves_write_only_history',
    'child_legacy::compiled_legacy_creation_refuses_child_owned_id_before_private_admission_or_wal',

    "session_history::compiled_session_aborted_head_recovery_preserves_receipts_and_wal_then_advances",
    "work_executor::compiled_work_continuation_new_write_history_recovery_and_replay",
    "work_executor::compiled_work_finish_private_expiry_revoke_and_atomic_rollback",
    "work_executor::compiled_work_new_attempt_completed_original_id_read_only_recovery",
    "session_history::compiled_session_fresh_process_executes_own_query_after_expired_history_and_replays",
    "session_history::compiled_session_union_authorizes_before_historical_bytes_and_never_burns_new_id",
    "session_history::compiled_session_corrupt_or_uncertain_history_refuses_without_new_effects",
    "session_history::compiled_session_protected_owner_and_expiry_during_history_refuse",

    "atomic_entry::compiled_actor_atomic_entry_rolls_back_batch_and_preserves_live_reopen_replay",
    "preparation::compiled_actor_preparation_roundtrip_preserves_live_gates_and_replay",
    "compiled_query_stale_grant_pins_clock_and_pre_step_revocation_refuse",
    "compiled_query_begin_audit_failure_has_no_runtime_mutation",
    "memory_query_refuses_authorized_id_and_summary_laundering",
    "compiled_query_authorized_reopens_retries_and_independently_replays",
    "compiled_query_refuses_foreign_missing_and_stale_before_wal_creation",
    "compiled_query_revoke_expiry_and_foreign_audience_refuse_after_real_step_and_restart",
    "compiled_query_consistent_runtime_rollback_and_missing_custody_deny",
    "compiled_query_store_denies_before_runtime_bytes_are_opened",
    "compiled_query_authority_loss_at_every_clock_boundary_fails_closed",
    "compiled_query_stray_runtime_file_does_not_burn_target_and_bounds_hold",
    "compiled_query_pending_complete_audit_failure_fences_reopen",
    "compiled_query_inconsistent_runtime_snapshot_denies_reopen",
    "memory_write_requires_local_admin_and_preserves_provenance",
    "memory_write_journals_only_own_data",
    "actor::compiled_actor_cannot_inject_imported_seed_under_query_authority",
    "actor::compiled_actor_entry_cannot_adopt_admin_plans_or_admin_wal",
    "actor::compiled_actor_write_executes_real_guest_and_reopen_never_reexecutes",
    "actor::compiled_actor_write_missing_wrong_or_foreign_grants_refuse_before_wal",
    "actor::compiled_actor_write_revoked_or_replaced_before_step_never_enters_guest",
    "actor_persist::compiled_actor_continuation_batch_and_epoch_reserve_rollback_together",
    "actor_persist::compiled_actor_continuation_changed_request_or_foreign_audience_refuses_reopen",
    "actor_persist::compiled_actor_continuation_refuses_unauthorized_or_inconsistent_batches",
    "actor_persist::compiled_actor_continuation_revocation_and_changed_request_never_enter_guest",
    "actor_persist::compiled_actor_persistent_commands_share_custody_reopen_and_replay",
}
TARGETS = (
    ("runner", "compiled", COMPILED),
    ("runner", "brain_sync", {"brain_sync_never_pushes"}),
    ("host", "native", {
        "compiled_memory_guest_journals_local_write_abort_and_independent_replay"}),
    ("host", "native_review", {
        "compiled_memory_guest_refuses_incomplete_pairs_and_impossible_cursor_with_independent_replay"}),
)


def require(condition, detail):
    if not condition:
        raise ValueError(detail)


def validate_list(text, expected):
    rows = re.findall(r"^([\w:]+): test$", text, re.M)
    require(len(rows) == len(expected) and set(rows) == expected,
            f"test inventory mismatch: {rows!r}")
    require(re.findall(r"^(\d+) tests?, (\d+) benchmarks?$", text, re.M)
            == [(str(len(expected)), "0")], "missing or invalid inventory summary")


def validate_report(text, expected):
    rows = re.findall(r"^test ([\w:]+) \.\.\. (\w+)$", text, re.M)
    require(len(rows) == len(expected) and {n for n, _ in rows} == expected,
            f"executed inventory mismatch: {rows!r}")
    require(all(outcome == "ok" for _, outcome in rows), "test failed or ignored")
    summaries = re.findall(
        r"test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out", text)
    require(summaries == [(str(len(expected)), "0", "0", "0", "0")],
            f"incomplete execution: {summaries!r}")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def run(args, path, env):
    print("+ " + " ".join(map(str, args)), flush=True)
    with path.open("w") as stream:
        result = subprocess.run(args, cwd=ROOT, env=env, stdout=stream,
                                stderr=subprocess.STDOUT, timeout=1800, check=False)
    require(result.returncode == 0, f"command exited {result.returncode}; see {path}")
    return path.read_text()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    out = args.out.resolve()
    # Refuse reuse: cached Cargo outputs are fine; qualified evidence is never
    # overwritten or fed back to the non-idempotent qualification transform.
    out.mkdir(parents=True, exist_ok=False)
    env = dict(os.environ, CARGO_INCREMENTAL="0", CARGO_PROFILE_DEV_DEBUG="0",
               CARGO_PROFILE_TEST_DEBUG="0")
    cargo = ["cargo"]
    host_target = Path(env.get("CARGO_TARGET_DIR", str(ROOT / "target"))).resolve()
    env["CARGO_TARGET_DIR"] = str(host_target)
    guest_env = dict(env, CARGO_TARGET_DIR=str(out / "guest-target"))
    run(cargo + ["rustc", "--locked", "-j2", "--manifest-path",
                 "coglets/memory/Cargo.toml", "--target", "wasm32-wasip1",
                 "--release", "--lib", "--", "-C", "link-arg=--max-memory=16777216"],
        out / "guest-build.log", guest_env)
    built = out / "guest-target/wasm32-wasip1/release/coglet_memory_guest.wasm"
    pristine = out / "memory-pristine.wasm"
    qualified = out / "memory-qualified.wasm"
    shutil.copyfile(built, pristine)
    shutil.copyfile(pristine, qualified)
    run(cargo + ["run", "--locked", "-j2", "-p", "coglet-runtime", "--features",
                 "native-engine", "--example", "qualify_apple_guest", "--", str(qualified)],
        out / "qualification.log", env)
    require(digest(pristine) == digest(built), "qualification modified the pristine build")
    env["COGLET_MEMORY_WASM"] = str(qualified)
    totals = {}
    for workspace, target, expected in TARGETS:
        command = cargo + ["test", "--locked", "-j2", "--manifest-path",
                           f"coglets/memory/{workspace}/Cargo.toml", "--test", target]
        stem = f"{workspace}-{target}"
        listing = run(command + ["--", "--list"], out / f"{stem}.list.log", env)
        validate_list(listing, expected)
        report = run(command + ["--", "--test-threads=1"], out / f"{stem}.log", env)
        validate_report(report, expected)
        totals[stem] = len(expected)
    for workspace in ("runner", "host"):
        run(cargo + ["clippy", "--locked", "-j2", "--manifest-path",
                     f"coglets/memory/{workspace}/Cargo.toml", "--all-targets", "--", "-D", "warnings"],
            out / f"{workspace}-clippy.log", env)
        run(cargo + ["fmt", "--manifest-path", f"coglets/memory/{workspace}/Cargo.toml",
                     "--", "--check"], out / f"{workspace}-fmt.log", env)
    for name, source in {
        "root.Cargo.lock": ROOT / "Cargo.lock",
        "guest.Cargo.lock": ROOT / "coglets/memory/Cargo.lock",
        "host.Cargo.lock": ROOT / "coglets/memory/host/Cargo.lock",
        "runner.Cargo.lock": ROOT / "coglets/memory/runner/Cargo.lock",
    }.items():
        shutil.copyfile(source, out / name)
    run(["rustc", "-Vv"], out / "rustc.txt", env)
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    dirty = bool(subprocess.check_output(["git", "status", "--porcelain", "--untracked-files=no"],
                                       cwd=ROOT, text=True))
    hosted = bool(os.environ.get("GITHUB_ACTIONS"))
    require(not hosted or not dirty, "hosted proof requires a clean selected checkout")
    manifest = {"source_sha": head, "dirty": dirty, "hosted": hosted,
                "run_id": os.environ.get("GITHUB_RUN_ID"),
                "run_attempt": os.environ.get("GITHUB_RUN_ATTEMPT"),
                "tests": totals, "passed": sum(totals.values()),
                "failed": 0, "ignored": 0, "filtered": 0,
                "files": {p.name: digest(p) for p in sorted(out.iterdir()) if p.is_file()}}
    (out / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(json.dumps(manifest, indent=2), flush=True)


if __name__ == "__main__":
    main()
