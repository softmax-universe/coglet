#!/usr/bin/env python3
"""Required H-transform publication/runtime inventory and same-run pairing.

No quarantine, retries, synthetic credentials or zero-test passes.
Publication/runtime suites run unfiltered; the installed operator proof is
selected by exact name from the separate lifecycle suite.
The live producer authenticates a protected completed GitHub run. Consumers
execute its one admitted archive unchanged on two native architectures.
"""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import traceback

ROOT = Path(__file__).resolve().parents[2]
BUILD_TESTS = {
    "artifact_and_audit_rollback_together_then_exact_retry_succeeds",
    "artifact_capacity_refuses_new_custody_without_evicting_retained_bytes",
    "current_generation_delegation_requires_manage_patch_method",
    "delegation_revocation_during_validation_is_rechecked_before_router_signing",
    "digest_addressed_build_evidence_roundtrip",
    "encoded_metadata_capacity_refuses_before_retention_and_can_retry",
    "expired_unknown_and_revoked_delegations_never_retain_signed_output",
    "final_publication_authority_is_checked_inside_retention_transaction",
    "key_isolation_source_scripts_and_repository_hooks_cannot_run",
    "pinned_float_simd_and_ambient_import_sources_remain_unqualified",
    "r3::authenticated_transform_publication_admission",
    "r3::operator::native_operator_authentication_build_and_gate_bindings_fail_closed",
    "r3::operator::native_operator_clock_regression_latches_and_deadline_is_not_extended",
    "r3::operator::native_operator_now_returns_only_the_checked_observation",
    "r3::operator::native_operator_human_approval_authenticates_original_live_bindings",
    "r3::operator::retained_restore_permission_is_reverse_exact_rollback_only_and_clock_bound",
    "r3::operator::native_operator_factory_signature_and_exact_done_result_are_required",
    "r3::operator::native_operator_pending_factory_preserves_exact_reports_clocks_and_burn",
    "r3::operator::local_factory::driver::factory_ticket_runs_compiled_guest_and_survives_reopen",
    "r3::operator::local_factory::factory::capability::tests::capability_bounds_recipe_input_steps_and_materialized_arguments",
    "r3::operator::local_factory::factory::capability::tests::capability_catalog_refuses_recursive_primitives_and_unbounded_arguments",
    "r3::operator::committed_factory_issuer_refuses_foreign_unfinished_and_expired_work_before_key_use",
    "r3::operator::rejected_native_evaluation_is_terminal_and_wrong_environment_refuses",
    "r3::live::protected_r3_configuration_publishes_from_real_ci",
    "r3::r3_authority_races_and_retention_failure_leave_no_signed_artifact",
    "r3::r3_output_gate_failure_and_changed_admission_issuer_refused",
    "r3::rewrite_before_build_commit",
    "r3::unqualified_transform_builder_refused",
    "real_pinned_integer_fixture_compiles_with_exact_provenance",
    "retained_artifact_cannot_be_replaced_with_sql_replace",
    "stale_wrong_or_non_plain_source_trees_are_denied",
    "tampered_pinned_source_and_manifest_are_denied_before_compilation",
    "unqualified_profile_and_wrong_output_gate_pin_are_denied",
    "verified_fixture_is_signed_and_restart_returns_identical_artifact",
}
RUNTIME_TESTS = {"published_r3_runtime_journal_fs_trap_payload_chain"}
INSTALLED_TESTS = {"installed_r3_uses_authenticated_operator_and_exact_native_evaluation",
                   "installed_operator_approval_revocation_and_preissued_deadline_controls",
                   "installed_original_clock_boot_change_denies_at_actual_key",
                   "optimizer_factory_guest_result_approval_and_installed_patch",
                   "optimizer_factory_ticket_probation_and_automatic_rollback"}
M3_TESTS = {"gridbot": "gridbot_candidate_promotes_after_native_evaluation",
            "cartpole": "cartpole_candidate_rejects_failed_evaluation"}
M3_ROLLBACK_TESTS = {"rollback_restores_last_known_good_with_new_generation"}
M3_REMAINING_TESTS = {"audit_and_receipts_survive_restart_atomically",
                      "policy_clock_and_authority_fail_closed",
                      "probation_checks_timeout_before_expiry"}
M3_POLICY_MODES = {2, 3, 4, 6, 8, 9, 12, 13, 14, 15, 16, 17, 18, 19}
M3_EXTRA_FILES = {f"controls/mode-{mode}/{name}" for mode in M3_POLICY_MODES | {10, 11}
                  for name in ("evaluation.cbor", "evaluated.json")}
M3_EXTRA_FILES |= {f"policy/mode-{mode}.json" for mode in range(12, 20)}
for mode in (10, 11):
    M3_EXTRA_FILES |= {f"audit/mode-{mode}/{name}.json" for name in
                      ("abort", "ignore", "receipts", "factory", "proposal")}
M3_EXTRA_FILES |= {"audit/mode-10/applied.json", "audit/mode-10/evaluation.cbor", "audit/mode-11/cas.json"}
for mode in range(20, 25):
    M3_EXTRA_FILES |= {f"rollback-{mode}/{name}.json" for name in ("native-A", "native-B")}
M3_EXTRA_FILES |= {"rollback-20/timeout.json", "rollback-21/stable.json",
                   "rollback-21/healthy-and-stale.json", "rollback-22/counter-equality.json",
                   "rollback-23/counter-equality.json", "rollback-24/unhealthy-at-completion.json"}
# Component seam remains distinct from the genuine native rollback gate.
M3_SEAM_TESTS = {"original_operator_survives_receiver_retirement"}
RUNTIME_FILES = {"runtime.json", "records.json", "runtime.log", "r3_runtime", "r3_runtime.build.jsonl", "rustc.txt", "Cargo.lock"}
PUBLICATION_FILES = {"publication.json", "publication.patch", "step.wasm", "runtime-setup.json", "build.log", "m3-world.log", "m3-component.log"}
APPROVED_ENGINE = json.loads((Path(__file__).parent / "tests/build/qualified-ci.json").read_text())["runtime_engine"]


FACTORY_INSTALLED_FILES = {
    "audit/mode-26/factory.json", "audit/mode-26/proposal.json",
    "controls/mode-26/evaluation.cbor", "controls/mode-26/evaluated.json",
    *{f"controls/mode-{mode}/{name}" for mode in range(1, 10)
      for name in ("evaluation.cbor", "evaluated.json")},
    *{f"rollback-26/{name}.json" for name in ("stable", "threshold", "final", "native-A", "native-B")},
}


def factory_installed_files(root):
    assert inventory(root) == FACTORY_INSTALLED_FILES
    for name in FACTORY_INSTALLED_FILES:
        assert (root / name).stat().st_size > 0, name
    return FACTORY_INSTALLED_FILES


def publication_files(root):
    artifact = json.loads((root / "publication.json").read_text())
    pins = set(artifact["reproduction"]["evidence"]["blobs"].values())
    assert pins and all(re.fullmatch(r"[a-f0-9]{64}", pin) for pin in pins)
    for pin in pins:
        assert digest(root / "evidence" / pin) == pin
    return PUBLICATION_FILES | {f"evidence/{pin}" for pin in pins} | {"build", "build.build.jsonl", "operator_saga", "operator_saga.build.jsonl", "operator-installed.log"} | {f"m3-installed/{name}" for name in m3_files(root / "m3-installed")} | {f"factory-installed/{name}" for name in factory_installed_files(root / "factory-installed")}


def m3_files(root):
    expected = {"operator_saga", "operator_saga.build.jsonl"}
    for control in M3_SEAM_TESTS | M3_ROLLBACK_TESTS | M3_REMAINING_TESTS:
        text = (root / f"{control}.log").read_text()
        counts = re.findall(r"(\d+) filtered out", text)
        assert len(counts) == 1
        validate_report(text, {"operator_saga::" + control}, int(counts[0]))
        expected.add(f"{control}.log")
    for world, gate in M3_TESTS.items():
        text = (root / f"{gate}.log").read_text()
        counts = re.findall(r"(\d+) filtered out", text)
        assert len(counts) == 1
        validate_report(text, {"operator_saga::" + gate}, int(counts[0]))
        names = {"factory.json", "proposal.json", "evaluation.cbor", "evaluated.json"}
        names |= {"applied.json", "patch.json"} if world == "gridbot" else {"rejected.json"}
        record = json.loads((root / world / "evaluated.json").read_text())["evaluation"]
        for field in ("request_sha256", "report_sha256", "archive_sha256"):
            pin = record["acquisition"][field]
            assert re.fullmatch(r"[a-f0-9]{64}", pin) and digest(root / world / pin) == pin
            names.add(pin)
        expected |= {f"{world}/{name}" for name in names} | {f"{gate}.log"}
    for mode in range(1, 5):
        for name in ("stable", "threshold", "final", "native-A", "native-B"):
            path = f"rollback-{mode}/{name}.json"
            record = json.loads((root / path).read_text())
            if name.startswith("native-"):
                assert bytes.fromhex(record["raw"]) and bytes.fromhex(record["patch"])
                assert record["evaluation"]["report"]["status"] == "passed"
                assert record["evaluation"]["scorecard"] and record["corpus"]
            elif name == "final":
                assert record["observation"]["key_invocations"] == (0 if mode in (2, 3) else 1)
            expected.add(path)
    validate_m3_extras(root)
    expected |= M3_EXTRA_FILES
    assert inventory(root) == expected
    return expected


# Reuse the dependency-free conventions codec: rejects duplicate keys, trailing
# bytes and non-profile CBOR rather than accepting an arbitrary nonempty blob.
_wire_spec = importlib.util.spec_from_file_location("r3_wire", ROOT / "conformance/wire.py")
assert _wire_spec is not None and _wire_spec.loader is not None
wire = importlib.util.module_from_spec(_wire_spec)
_wire_spec.loader.exec_module(wire)


def validate_m3_extras(root):
    """Artifact custody/shape checks, not a substitute for native execution."""
    def load(name):
        return json.loads((root / name).read_text())
    def fields(v, names):
        assert isinstance(v, dict) and all(k in v for k in names.split()), names
    def journals(records):
        assert isinstance(records, list)
        for j in records:
            fields(j, "status engine record_hash input_hash output_hash calls")
            assert j["engine"] == APPROVED_ENGINE and j["status"] in ("committed", "aborted")
            assert isinstance(j["calls"], list)
            assert all(re.fullmatch(r"[a-f0-9]{64}", j[k]) for k in ("record_hash", "input_hash", "output_hash"))
    def evaluation(v, raw, missing_review=False):
        assert wire.decode(raw) == v, "raw/evaluated mismatch"
        fields(v, "scope report scorecard private_state_review")
        s, r = v["scope"], v["report"]
        fields(s, "coglet repo base candidate policy_revision wasm_sha256 manifest_sha256 r3_evidence_sha256")
        fields(r, "base candidate policy_revision kind suite status checked_at_ms evidence_ref")
        assert all(r[k] == s[k] for k in ("base", "candidate", "policy_revision"))
        assert all(re.fullmatch(r"[a-f0-9]{64}", s[k]) for k in ("base", "candidate", "wasm_sha256", "manifest_sha256", "r3_evidence_sha256"))
        assert r["status"] == "passed" and r["kind"] == "journal_replay" and r["suite"] == "native-replay-v1"
        assert type(r["checked_at_ms"]) is int and r["checked_at_ms"] >= 0
        assert re.fullmatch(r"optimizer-native:[a-f0-9]{64}", r["evidence_ref"])
        if missing_review:
            assert v["private_state_review"] is None  # Mode 17 deliberately omits review.
        else:
            assert v["private_state_review"]["scope"] == s
            assert v["private_state_review"]["decision"] == "PreserveSurvivingStateWithoutUndo"
            assert v["private_state_review"]["evidence_ref"]
        assert v["scorecard"]["failures"] == [] and v["scorecard"]["episodes"]
        for ep in v["scorecard"]["episodes"]:
            fields(ep, "steps compute prediction statements failures")
            assert ep["steps"] > 0 and ep["compute"] and ep["failures"] == []
        return r
    reports = {}
    for mode in M3_POLICY_MODES | {10, 11}:
        prefix = f"controls/mode-{mode}"
        doc = load(f"{prefix}/evaluated.json")
        fields(doc, "evaluation observation audit limitation")
        reports[mode] = evaluation(doc["evaluation"], (root / prefix / "evaluation.cbor").read_bytes(), mode == 17)
        assert doc["observation"]["control_mode"] == mode
        assert doc["observation"]["corpus"]["records"]
        journals(doc["observation"]["corpus"]["records"])
        assert doc["audit"] and all(isinstance(json.loads(a), dict) for a in doc["audit"])
    def snapshot(v):
        for k in ("audit", "policy_current", "policy_revisions", "promotion_proposals", "promotion_receipts", "promotion_signing_reservations"):
            assert isinstance(v[k], list)
        assert v["audit"] and v["policy_current"] and v["policy_revisions"]
    for mode in (10, 11):
        prefix = f"audit/mode-{mode}"
        abort, ignore = load(f"{prefix}/abort.json"), load(f"{prefix}/ignore.json")
        snapshot(abort); snapshot(ignore)
        assert abort == ignore and abort["promotion_proposals"] == abort["promotion_receipts"] == []
        p, f, receipts = (load(f"{prefix}/{n}.json") for n in ("proposal", "factory", "receipts"))
        fields(p, "op coglet base candidate policy_revision correlation_id expected_generation gates")
        assert p["op"] == "propose" and reports[mode] in p["gates"]
        fields(f["statement"], "scope ticket proposal_sha256 epoch status required human_approval")
        assert f["statement"]["status"] == "done" and len(bytes.fromhex(f["signature"])) == 64
        assert f["statement"]["scope"] == load(f"controls/mode-{mode}/evaluated.json")["evaluation"]["scope"]
        snapshot(receipts["snapshot"])
        assert receipts["proposal"] == p and receipts["accepted"]["ok"] is True
        assert receipts["rejected"]["expected_generation"] == p["expected_generation"] + 1
        a = receipts["admission_audit"]
        assert a["phase"] == "admitted" and a["correlation_id"] == p["correlation_id"]
        assert {reports[mode]["evidence_ref"], f["statement"]["ticket"]["evidence_ref"]} <= set(a["evidence_refs"])
        if mode == 10:
            doc = load(f"{prefix}/applied.json")
            assert evaluation(doc["evaluation"], (root / prefix / "evaluation.cbor").read_bytes()) == reports[mode]
            o = doc["observation"]
            fields(o, "applied receipt signed reproduction patch")
            assert o["reproduction"]["native_evaluation"] == reports[mode]["evidence_ref"]
            assert o["applied"]["commit"] == o["signed"]["revision"] == p["candidate"]
            assert o["receipt"]["result"]["state"] == "applied"
            patch = wire.decode(bytes.fromhex(o["patch"]))
            fields(patch, "base revision generation files signature")
            assert set(patch) == {"base", "revision", "generation", "files", "signature"}
            assert patch == o["signed"]
            assert patch["base"] == p["base"] and patch["revision"] == p["candidate"]
            assert type(patch["generation"]) is int and patch["generation"] > 0 and len(bytes.fromhex(patch["signature"])) == 64
            assert isinstance(patch["files"], list) and patch["files"]
            assert all(set(x) == {"path", "bytes"} and x["path"] and bytes.fromhex(x["bytes"]) for x in patch["files"])
        else:
            c = load(f"{prefix}/cas.json")
            snapshot(c["before"]); snapshot(c["after"])
            assert c["before"] == receipts["snapshot"] and c["winner"]["revision"] != p["policy_revision"]
            assert len(c["after"]["audit"]) == len(c["before"]["audit"]) + 1
            def text(value):
                return {"text": value.encode().hex()}
            before, after, winner = c["before"], c["after"], c["winner"]
            assert winner["coglet"] == p["coglet"]
            assert after["policy_current"] == [[text(p["coglet"]), text(winner["revision"])]]
            raw = wire.encode(winner)
            added = [text(p["coglet"]), text(winner["revision"]),
                     {"blob_sha256": hashlib.sha256(raw).hexdigest(), "bytes": len(raw)}, text(p["policy_revision"])]
            assert len(after["policy_revisions"]) == len(before["policy_revisions"]) + 1
            assert added in after["policy_revisions"] and all(row in after["policy_revisions"] for row in before["policy_revisions"])
            assert before["promotion_proposals"] and all(row[-1] == text("proposed") for row in before["promotion_proposals"])
            assert after["promotion_proposals"] == [row[:-1] + [text("invalidated")] for row in before["promotion_proposals"]]
    for mode in range(12, 20):
        p = load(f"policy/mode-{mode}.json")
        if mode == 19:
            fields(p, "version coglet revision status control_role human_approval gates probation")
            assert p["control_role"] == "factory" and p["human_approval"] is False
            assert p["gates"] and p["probation"]["window_ms"] > 0
            assert p["revision"] == reports[mode]["policy_revision"]
        elif mode == 18:
            assert p["report"] == reports[mode] and p["receiver_refusal"].startswith("Err(")
        else:
            assert p["original_native_report"] == reports[mode] and p["reply"]["ok"] is False
            assert p["reply"]["error"]["code"]
            if mode == 16:
                assert p["allocator_watermark"] == "18446744073709551615"
            else:
                a = p["audit"]
                assert a["phase"] == "rejected" and a["before_commit"] == a["after_commit"]
                assert p["proposal"]["op"] == "propose" and p["proposal"]["gates"]
                assert a["before_commit"] == reports[mode]["base"]
                gate = p["proposal"]["gates"][0]
                if mode == 12: assert p["proposal"]["policy_revision"] != reports[mode]["policy_revision"]
                if mode == 13: assert gate["evidence_ref"] != reports[mode]["evidence_ref"]
                if mode == 14: assert gate["checked_at_ms"] > reports[mode]["checked_at_ms"]
                if mode in (15, 17): assert gate == reports[mode]
    def probation(v, mode):
        r, w = v["reducer"], v["water"]
        fields(r, "decision started_at last_now expires_at step_failures consecutive_failures budget_violations last_sample limits")
        fields(r["limits"], "health_interval_ms health_timeout_ms max_step_failures max_consecutive_failures max_budget_violations window_ms")
        assert (r["limits"]["max_step_failures"], r["limits"]["max_consecutive_failures"], r["limits"]["max_budget_violations"]) == (3, 2, 1)
        assert all(isinstance(r[k], str) and r[k].isdigit() for k in ("started_at", "last_now", "expires_at", "step_failures", "consecutive_failures", "budget_violations"))
        expected = {21: (1, 1, 0, 0), 22: (4, 1, 3, 0), 23: (0, 0, 0, 0), 24: (0, 0, 0, 0)}
        assert r["decision"] == ("Stable" if mode == 21 else "Rollback")
        assert tuple(w[k] for k in ("attempted", "committed", "failed", "budget_exceeded")) == tuple(map(str, expected[mode]))
        assert (r["step_failures"], r["consecutive_failures"], r["budget_violations"]) == ("3" if mode == 22 else "0", "2" if mode == 23 else "1" if mode == 24 else "0", "0")
        assert (int(r["last_now"]) >= int(r["expires_at"])) == (mode in (21, 24))
        assert r["last_sample"]["healthy"] is (mode in (21, 22))
    for mode in range(20, 25):
        for side in ("A", "B"):
            v = load(f"rollback-{mode}/native-{side}.json")
            evaluation(v["evaluation"], bytes.fromhex(v["raw"]))
            assert (v["patch"] is None if side == "B" else bool(bytes.fromhex(v["patch"]))) and v["corpus"]["records"]
            journals(v["corpus"]["records"])
        stage = {20: "timeout", 21: "stable", 22: "counter-equality", 23: "counter-equality", 24: "unhealthy-at-completion"}[mode]
        v = load(f"rollback-{mode}/{stage}.json")
        retained = dict(v["retained"])
        assert retained["audit"] and retained["promotion_probation_history"]
        for row in retained["promotion_probation_history"]:
            h = json.loads(row)
            fields(h, "operation decision snapshot health")
            assert isinstance(json.loads(h["snapshot"]), dict) and isinstance(json.loads(h["health"]), dict)
        for a in retained["audit"]: assert isinstance(json.loads(a), dict)
        if mode == 20:
            assert v["observation"]["decision"].startswith("RollbackRequired(")
            h = json.loads(retained["promotion_probation_history"][-1])
            r = json.loads(h["snapshot"])["reducer"]
            assert r["decision"] == "Rollback" and int(r["started_at"]) + 100 <= int(r["last_now"]) < int(r["expires_at"])
        else:
            o = v["observation"]
            h = json.loads(retained["promotion_probation_history"][-1])
            saved = json.loads(h["snapshot"])
            assert h["decision"] == ("stable" if mode == 21 else "rollback_required")
            if mode in (22, 23, 24): assert saved == (o["snapshot"] if mode in (22, 23) else o)
            if mode in (22, 23): probation(o["snapshot"], mode)
            elif mode == 24: probation(o, mode)
            else:
                probation(saved, mode)
                healthy = load("rollback-21/healthy-and-stale.json")
                fields(healthy, "observation retained limitation")
                assert healthy["retained"] == v["retained"]
                o = healthy["observation"]
                assert o["stale_generation_refused"] is True and o["healthy_applied"] == v["observation"]
            if mode == 23: assert o["journals"] is None
            if mode in (21, 22):
                journals(o["journals"])
                assert [j["status"] for j in o["journals"]] == ["committed"] + (["aborted"] * 3 if mode == 22 else [])


def inventory(root):
    assert not any(p.is_symlink() for p in root.rglob("*"))
    return {p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file()}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def validate_report(text, expected, filtered=0):
    rows = re.findall(r"^test ([\w:]+) \.\.\. (\w+)$", text, re.M)
    assert len(rows) == len(expected) and {n for n, _ in rows} == expected, rows
    assert all(outcome == "ok" for _, outcome in rows), rows
    summaries = re.findall(r"test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out", text)
    assert summaries == [(str(len(expected)), "0", "0", "0", str(filtered))], summaries


def identity():
    subprocess.run(["git", "diff", "--exit-code", "HEAD"], cwd=ROOT, check=True, stdout=subprocess.DEVNULL)
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    return head, os.environ["GITHUB_RUN_ID"], os.environ["GITHUB_RUN_ATTEMPT"]


def seal(out, expected):
    assert inventory(out) == expected
    head, run_id, attempt = identity()
    manifest = {"head": head, "run_id": run_id, "run_attempt": attempt,
                "arch": platform.machine(), "mode": "native",
                "files": {n: digest(out / n) for n in sorted(expected)}}
    (out / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")


def verify_manifest(path, expected, head, run_id, attempt):
    assert inventory(path) == expected | {"manifest.json"}
    manifest = json.loads((path / "manifest.json").read_text())
    assert manifest["head"] == head
    assert manifest["run_id"] == run_id and manifest["run_attempt"] == attempt
    assert manifest["mode"] == "native"
    assert set(manifest["files"]) == expected
    for name, pin in manifest["files"].items():
        file = path / name
        assert file.is_file() and not file.is_symlink() and file.stat().st_size > 0
        assert digest(file) == pin, name
    return manifest


def verify_runtime_pair(root, head, run_id, attempt):
    dirs = sorted(p for p in root.iterdir() if p.is_dir())
    assert len(dirs) == 2, "both native replay architectures are mandatory"
    legs = {}
    raw = {}
    for path in dirs:
        m = verify_manifest(path, RUNTIME_FILES, head, run_id, attempt)
        arch = m["arch"]
        assert arch in {"x86_64", "aarch64"} and arch not in legs
        validate_report((path / "runtime.log").read_text(), RUNTIME_TESTS)
        r = json.loads((path / "runtime.json").read_text())
        records = json.loads((path / "records.json").read_text())
        assert r["arch"] == arch and r["mode"] == "native" and r["cases"] == 3
        assert r["statuses"] == ["committed", "committed", "aborted"]
        assert len(r["state_hashes"]) == 3 and r["replay_hashes"] == r["state_hashes"]
        assert r["state_hashes"][0] != r["state_hashes"][1] == r["state_hashes"][2]
        assert len(records) == 3
        assert [rec["status"] for rec in records] == r["statuses"]
        assert [rec["output_hash"] for rec in records] == r["state_hashes"]
        assert all(rec["engine"] == APPROVED_ENGINE for rec in records)
        assert records[2]["failure"]["kind"] == "trap"
        raw[arch] = [{key: rec[key] for key in ("engine", "calls", "seed", "logical_time", "events", "input_hash", "output_hash", "code_hash", "manifest_hash")} for rec in records]
        for pin in [r["wasm_sha256"], r["setup_sha256"], r["publication_sha256"], r["initial_hash"], *r["state_hashes"]]:
            assert re.fullmatch(r"[a-f0-9]{64}", pin), pin
        legs[arch] = r
    assert set(legs) == {"x86_64", "aarch64"}
    assert raw["x86_64"] == raw["aarch64"], "raw journal calls/inputs/engine must match, including rolled-back trap observations"
    paths = {json.loads((p / "manifest.json").read_text())["arch"]: p for p in dirs}
    assert (paths["x86_64"] / "Cargo.lock").read_bytes() == (paths["aarch64"] / "Cargo.lock").read_bytes()
    compiler = lambda p: "\n".join(line for line in (p / "rustc.txt").read_text().splitlines() if not line.startswith("host:"))
    assert compiler(paths["x86_64"]) == compiler(paths["aarch64"])
    left, right = legs["x86_64"], legs["aarch64"]
    for key in ("wasm_sha256", "setup_sha256", "publication_sha256", "initial_hash", "state_hashes", "replay_hashes", "statuses", "cases"):
        assert left[key] == right[key], key
    print("native x86_64/aarch64: identical admitted output, initial FS and raw per-step state hashes; 2 commits + 1 rolled-back trap, replay exact")
    return left


def run_inventory(target, log, expected, *, exact=False, ignored=False, env=None):
    original_target = target
    if target in {"build", "operator_saga"}:
        expected = {target + "::" + name for name in expected}
        target = "promotion"
        exact = True
    built = subprocess.run(["cargo", "test", "--locked", "-p", "coglet-hub", "--features", "qualification-test-support", "--test", target, "--no-run", "--message-format=json"], cwd=ROOT, capture_output=True, text=True)
    print(built.stderr, flush=True)
    built.check_returncode()
    bins = [m["executable"] for line in built.stdout.splitlines()
            if (m := json.loads(line)).get("reason") == "compiler-artifact"
            and m.get("target", {}).get("name") == target and m.get("executable")]
    assert len(bins) == 1, bins
    shutil.copy2(bins[0], log.parent / original_target)
    (log.parent / f"{original_target}.build.jsonl").write_text(built.stdout)
    args = [bins[0], "--test-threads=1"]
    if ignored:
        assert exact
        args.append("--ignored")
    filtered = 0
    if exact:
        assert expected
        listed = subprocess.check_output([bins[0], "--list"], cwd=ROOT, text=True)
        names = re.findall(r"^([\w:]+): test$", listed, re.M)
        assert len(names) == len(set(names)) and expected <= set(names), listed
        filtered = len(names) - len(expected)
        args += ["--exact", *sorted(expected)]
    result = subprocess.run(args, cwd=ROOT, capture_output=True, text=True, env=env)
    log.write_text(result.stdout + result.stderr)
    print(result.stdout + result.stderr, flush=True)
    result.check_returncode()
    validate_report(result.stdout, expected, filtered)


def publication():
    assert platform.system() == "Linux" and platform.machine() == "x86_64"
    out = Path(os.environ["COGLET_R3_PUBLICATION_DIR"])
    out.mkdir(parents=True, exist_ok=False)
    subprocess.run(["cargo", "build", "--locked", "-p", "coglet-transform", "--bins"], cwd=ROOT, check=True)
    run_inventory("build", out / "build.log", BUILD_TESTS)
    # These native acceptance cases require retained evidence, just like the
    # subsequent installed-world gates. Keep their directory separate so neither
    # inventory can overwrite or silently admit the other's proof bytes.
    run_inventory("operator_saga", out / "operator-installed.log", INSTALLED_TESTS, exact=True,
                  env={**os.environ, "COGLET_M3_EVIDENCE_DIR": str(out / "factory-installed")})
    factory_installed_files(out / "factory-installed")
    world = subprocess.run(["bash", "scripts/check_m3_installed.sh"], cwd=ROOT, capture_output=True, text=True,
                           env={**os.environ, "COGLET_M3_EVIDENCE_DIR": str(out / "m3-installed")})
    (out / "m3-world.log").write_text(world.stdout + world.stderr)
    print(world.stdout + world.stderr, flush=True)
    world.check_returncode()
    m3_files(out / "m3-installed")
    seal(out, publication_files(out))


def runtime():
    assert platform.system() == "Linux" and platform.machine() in {"x86_64", "aarch64"}
    source = Path(os.environ["COGLET_R3_PUBLICATION_DIR"])
    head, run_id, attempt = identity()
    verify_manifest(source, publication_files(source), head, run_id, attempt)
    build_log = (source / "build.log").read_text()
    build_filtered = re.findall(r"(\d+) filtered out", build_log)
    assert len(build_filtered) == 1
    validate_report(build_log, {"build::" + name for name in BUILD_TESTS}, int(build_filtered[0]))
    out = Path(os.environ["COGLET_R3_RUNTIME_DIR"])
    out.mkdir(parents=True, exist_ok=False)
    (out / "rustc.txt").write_text(subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True))
    shutil.copy2(ROOT / "Cargo.lock", out / "Cargo.lock")
    run_and_seal_runtime(out)


def diagnostics_dir(out):
    """Sibling of the runtime evidence dir; never part of the sealed inventory."""
    return out.with_name(out.name + "-diagnostics")


def _sync_dir(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def _create_new(path, data):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o644)
    with os.fdopen(fd, "wb") as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    _sync_dir(path.parent)


def write_failure_diagnostic(out, exc):
    """Best effort, never overwrites. Caller re-raises the ORIGINAL exception."""
    d = diagnostics_dir(out)
    d.mkdir(parents=True, exist_ok=True)
    text = "".join(traceback.format_exception(type(exc), exc, exc.__traceback__))
    doc = {"schema": "coglet-r3-runner-failure/1", "type": type(exc).__name__, "message": str(exc), "repr": repr(exc), "traceback": text}
    for n in range(100):
        name = "runner-exception.json" if n == 0 else f"runner-exception-{n}.json"
        try:
            _create_new(d / name, json.dumps(doc, indent=2).encode())
            return d / name
        except FileExistsError:
            continue
    raise FileExistsError("no free diagnostic name")


def run_and_seal_runtime(out):
    try:
        run_inventory("r3_runtime", out / "runtime.log", RUNTIME_TESTS)
    except BaseException as exc:
        try:
            write_failure_diagnostic(out, exc)
        except BaseException as secondary:
            print(f"secondary failure writing R3 diagnostic: {secondary!r}", file=sys.stderr)
        raise  # the original exception; never seal after failure
    seal(out, RUNTIME_FILES)


if __name__ == "__main__":
    if sys.argv[1:] == ["--publication"]:
        publication()
    elif sys.argv[1:] == ["--runtime"]:
        runtime()
    elif len(sys.argv) == 3 and sys.argv[1] == "--aggregate":
        verify_runtime_pair(Path(sys.argv[2]), *identity())
    else:
        raise SystemExit("use --publication, --runtime, or --aggregate SAME_RUN_PAIR_DIR")
