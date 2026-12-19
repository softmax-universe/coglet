#!/usr/bin/env python3
"""Deterministic harness/parser controls; never live acquisition proof."""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("r3_capture", HERE / "r3_capture.py")
assert spec is not None and spec.loader is not None
capture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(capture)
check = capture.check
_fixture_spec = importlib.util.spec_from_file_location("r3_parser_fixtures", capture.ROOT / "crates/coglet-hub/test_check_r3.py")
assert _fixture_spec is not None and _fixture_spec.loader is not None
fixtures = importlib.util.module_from_spec(_fixture_spec)
_fixture_spec.loader.exec_module(fixtures)
ID = ("a" * 40, "123", "1")
ENV = {"GITHUB_SHA": ID[0], "GITHUB_RUN_ID": ID[1], "GITHUB_RUN_ATTEMPT": ID[2],
       "GH_TOKEN": "secret-parser-control", "GITHUB_TOKEN": "other-secret", "CARGO_BUILD_JOBS": "2"}


def fake_publication(p, index):
    p.mkdir()
    blob = b"synthetic parser control only"
    pin = __import__("hashlib").sha256(blob).hexdigest()
    (p / "evidence").mkdir()
    (p / "evidence" / pin).write_bytes(blob)
    for name in check.PUBLICATION_FILES | {"build", "build.build.jsonl", "operator_saga", "operator_saga.build.jsonl", "operator-installed.log"}:
        (p / name).write_text("synthetic parser control only")
    (p / "publication.json").write_text(json.dumps({"sample": index, "reproduction": {"evidence": {"blobs": {"raw-ci": pin}}}}))
    (p / "build.log").write_text(report(check.BUILD_TESTS))
    # Extend the synthetic publication inventory, never a native-execution claim.
    root = p / "m3-installed"; root.mkdir()
    for name in ("operator_saga", "operator_saga.build.jsonl"):
        (root / name).write_text("synthetic parser control only")
    for control in check.M3_SEAM_TESTS | check.M3_ROLLBACK_TESTS | check.M3_REMAINING_TESTS:
        (root / f"{control}.log").write_text(report({f"operator_saga::{control}"}))
    for world, gate in check.M3_TESTS.items():
        target = root / world; target.mkdir()
        (target / pin).write_bytes(blob)
        for name in ("factory.json", "proposal.json", "evaluation.cbor"):
            (target / name).write_text("synthetic parser control only")
        (target / "evaluated.json").write_text(json.dumps({"evaluation": {"acquisition":
            dict.fromkeys(("request_sha256", "report_sha256", "archive_sha256"), pin)}}))
        for name in (("applied.json", "patch.json") if world == "gridbot" else ("rejected.json",)):
            (target / name).write_text("synthetic parser control only")
        (root / f"{gate}.log").write_text(report({f"operator_saga::{gate}"}))
    for mode in range(1, 5):
        target = root / f"rollback-{mode}"; target.mkdir()
        for name in ("stable", "threshold", "final", "native-A", "native-B"):
            record = {"synthetic": True, "raw": "01", "patch": "01", "corpus": {"synthetic": True},
                      "evaluation": {"report": {"status": "passed"}, "scorecard": {"synthetic": True}},
                      "observation": {"key_invocations": 0 if mode in (2, 3) else 1}}
            (target / f"{name}.json").write_text(json.dumps(record))
    fixtures.synthetic_m3_extras(root)  # Shared synthetic shapes, never native proof.
    for name in check.FACTORY_INSTALLED_FILES:
        target = p / "factory-installed" / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(b"synthetic parser control only")
    seal(p, "x86_64")


def report(names):
    return "\n".join(f"test {name} ... ok" for name in sorted(names)) + f"\ntest result: ok. {len(names)} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n"


def seal(p, arch):
    files = {f.relative_to(p).as_posix(): check.digest(f) for f in p.rglob("*") if f.is_file() and f.name != "manifest.json"}
    (p / "manifest.json").write_text(json.dumps(dict(head=ID[0], run_id=ID[1], run_attempt=ID[2], arch=arch, mode="native", files=files)))


def fake_runtime(p, publication, arch):
    # Production r3_runtime.rs persists these siblings even on success. These
    # synthetic parser controls are deliberately outside the sealed inventory.
    diagnostics = p.with_name(p.name + "-diagnostics")
    diagnostics.mkdir()
    for step in range(3):
        (diagnostics / f"step-{step}.json").write_text(json.dumps(dict(synthetic=True, step=step)))
    p.mkdir()
    for name in check.RUNTIME_FILES:
        (p / name).write_text("synthetic parser control only")
    (p / "runtime.log").write_text(report(check.RUNTIME_TESTS))
    r = {key: check.digest(publication / file) for key, file in [("publication_sha256", "publication.json"), ("setup_sha256", "runtime-setup.json"), ("wasm_sha256", "step.wasm")]}
    r.update(arch=arch, mode="native", cases=3, initial_hash="d" * 64,
             state_hashes=["1" * 64, "2" * 64, "2" * 64],
             replay_hashes=["1" * 64, "2" * 64, "2" * 64],
             statuses=["committed", "committed", "aborted"])
    records = [dict(status=s, output_hash=h, engine=check.APPROVED_ENGINE,
                    calls=[dict(op="log", result=0, argument=dict(message="synthetic parser control only"))],
                    seed=n, logical_time=10+n, events=[], input_hash="d" * 64,
                    code_hash=r["wasm_sha256"], manifest_hash="b" * 64)
               for n, (s, h) in enumerate(zip(r["statuses"], r["state_hashes"]))]
    records[2]["failure"] = dict(kind="trap")
    (p / "records.json").write_text(json.dumps(records))
    (p / "runtime.json").write_text(json.dumps(r))
    seal(p, arch)


class CaptureTests(unittest.TestCase):
    def test_publication_extras_reject_corruption_even_after_resealing(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "publication"; fake_publication(p, 1)
            def verify():
                seal(p, "x86_64")  # Corruption must fail semantics, not just hashes.
                check.publication_files(p)
            fixtures.assert_extra_corruptions(self, p / "m3-installed", verify)

    def test_six_m3_gates_and_missing_execution_or_custody_refuse(self):
        gates = set(check.M3_TESTS.values()) | check.M3_ROLLBACK_TESTS | check.M3_REMAINING_TESTS
        self.assertEqual(gates, {
            "gridbot_candidate_promotes_after_native_evaluation",
            "cartpole_candidate_rejects_failed_evaluation",
            "rollback_restores_last_known_good_with_new_generation",
            "audit_and_receipts_survive_restart_atomically",
            "policy_clock_and_authority_fail_closed",
            "probation_checks_timeout_before_expiry"})
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "publication"
            fake_publication(p, 1)
            root = p / "m3-installed"
            check.m3_files(root)
            for gate in check.M3_REMAINING_TESTS:
                log = root / f"{gate}.log"
                original = log.read_text()
                log.write_text("test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out\n")
                with self.assertRaises(AssertionError):
                    check.m3_files(root)
                log.write_text(original)
            missing = root / "rollback-22/counter-equality.json"
            missing.unlink()
            with self.assertRaises(FileNotFoundError):
                check.m3_files(root)

    def run_capture(self, root, arch="x86_64", fail=None):
        calls = []
        def runner(argv, **kwargs):
            env = kwargs["env"]
            calls.append((argv, env.copy()))
            if fail == len(calls):
                return subprocess.CompletedProcess(argv, 101)
            pub = Path(env["COGLET_R3_PUBLICATION_DIR"])
            if argv[-1] == "--publication":
                fake_publication(pub, len(calls))
            elif argv[-1] == "--runtime":
                fake_runtime(Path(env["COGLET_R3_RUNTIME_DIR"]), pub, arch)
            elif argv[-2] == "--aggregate":
                check.verify_runtime_pair(Path(argv[-1]), *ID)
            return subprocess.CompletedProcess(argv, 0)
        with mock.patch.dict(os.environ, ENV, clear=True), mock.patch.object(check, "identity", return_value=ID), mock.patch.object(capture.platform, "machine", return_value=arch), mock.patch.object(capture.platform, "system", return_value="Linux"):
            capture.capture(root, arch, runner=runner)
        return calls

    def test_exact_twenty_separate_complete_invocations_and_tokens(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d) / "capture"
            calls = self.run_capture(root)
            self.assertEqual(len(calls), 40)
            self.assertEqual(capture.SAMPLES, 20)
            self.assertEqual({p.name for p in (root / "samples").iterdir()}, {f"{i:02}" for i in range(1, 21)})
            for i, (argv, env) in enumerate(calls):
                self.assertEqual(argv, [capture.sys.executable, str(capture.CHECK), "--publication" if i % 2 == 0 else "--runtime"])
                self.assertEqual(env["GITHUB_RUN_ID"], "123")
                self.assertEqual(env["GITHUB_SHA"], ID[0])
                if i % 2 == 0:
                    self.assertEqual(env["GH_TOKEN"], ENV["GH_TOKEN"])
                else:
                    self.assertNotIn("GH_TOKEN", env)
                    self.assertNotIn("GITHUB_TOKEN", env)
            self.assertTrue((root / "capture-complete-x86_64.json").exists())
            ledger = (root / "ledger-x86_64.jsonl").read_text()
            self.assertNotIn("secret-parser-control", ledger)
            self.assertEqual(len(ledger.splitlines()), 40)

    def test_failure_stops_once_retains_prior_and_no_complete(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d) / "capture"
            with self.assertRaises(subprocess.CalledProcessError):
                self.run_capture(root, fail=5)
            self.assertTrue((root / "samples/02/publication/manifest.json").exists())
            self.assertFalse((root / "samples/03/publication/manifest.json").exists())
            self.assertFalse((root / "samples/04").exists())
            self.assertFalse((root / "capture-complete-x86_64.json").exists())
            rows = [json.loads(s) for s in (root / "ledger-x86_64.jsonl").read_text().splitlines()]
            self.assertEqual(len(rows), 5)
            self.assertEqual(rows[-1]["returncode"], 101)

    def test_refuses_existing_or_internal_root(self):
        with tempfile.TemporaryDirectory() as d:
            with self.assertRaises(FileExistsError): self.run_capture(Path(d))
        with self.assertRaises((ValueError, AssertionError)):
            self.run_capture(capture.ROOT / "untrusted-capture")

    def test_refuses_identity_missing_mismatch_or_wrong_arch_before_children(self):
        for env in [{}, {**ENV, "GITHUB_SHA": "b" * 40}]:
            with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, env, clear=True), mock.patch.object(check, "identity", return_value=ID):
                runner = mock.Mock()
                with self.assertRaises((AssertionError, KeyError, ValueError)):
                    capture.capture(Path(d) / "capture", "x86_64", runner=runner)
                runner.assert_not_called()
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, ENV, clear=True), mock.patch.object(check, "identity", return_value=ID), mock.patch.object(capture.platform, "machine", return_value="aarch64"):
            runner = mock.Mock()
            with self.assertRaises(AssertionError): capture.capture(Path(d) / "capture", "x86_64", runner=runner)
            runner.assert_not_called()

    def test_refuses_tampered_missing_extra_duplicate_and_skipped_samples(self):
        mutations = [
            lambda r: (r / "samples/20/publication/step.wasm").write_bytes(b"tampered"),
            lambda r: (r / "samples/20/publication/manifest.json").unlink(),
            lambda r: (r / "samples/21").mkdir(),
            lambda r: (r / "samples/20/extra-diagnostics").mkdir(),
            lambda r: self.duplicate(r),
            lambda r: self.bad_report(r),
            lambda r: self.wrong_identity(r),
            lambda r: self.wrong_binding(r),
        ]
        for mutate in mutations:
            with self.subTest(mutate=mutate), tempfile.TemporaryDirectory() as d:
                root = Path(d) / "capture"; self.run_capture(root); mutate(root)
                with self.assertRaises((AssertionError, FileNotFoundError)):
                    capture.verify_samples(root, ["x86_64"], ID)

    def duplicate(self, root):
        import shutil
        dst = root / "samples/20"; shutil.rmtree(dst)
        shutil.copytree(root / "samples/01", dst)
    def bad_report(self, root):
        p = root / "samples/20/publication"
        (p / "build.log").write_text(report(check.BUILD_TESTS).replace(" ... ok", " ... ignored", 1)); seal(p, "x86_64")
    def wrong_identity(self, root):
        p = root / "samples/20/publication/manifest.json"
        m = json.loads(p.read_text()); m["run_attempt"] = "2"; p.write_text(json.dumps(m))
    def wrong_binding(self, root):
        p = root / "samples/20/r3-runtime-x86_64"
        r = json.loads((p / "runtime.json").read_text()); r["publication_sha256"] = "f" * 64
        (p / "runtime.json").write_text(json.dumps(r)); seal(p, "x86_64")

    def test_missing_sample_symlink_and_runtime_or_publication_identity_refused(self):
        import shutil
        changes = [
            ("publication", "head", "f" * 40),
            ("publication", "run_id", "999"),
            ("publication", "run_attempt", "2"),
            ("publication", "mode", "emulated"),
            ("publication", "arch", "aarch64"),
            ("r3-runtime-x86_64", "head", "f" * 40),
            ("r3-runtime-x86_64", "run_id", "999"),
            ("r3-runtime-x86_64", "run_attempt", "2"),
            ("r3-runtime-x86_64", "mode", "emulated"),
            ("r3-runtime-x86_64", "arch", "aarch64"),
        ]
        for leg, key, value in changes:
            with self.subTest(leg=leg, key=key), tempfile.TemporaryDirectory() as d:
                root = Path(d) / "capture"; self.run_capture(root)
                p = root / "samples/01" / leg / "manifest.json"
                m = json.loads(p.read_text()); m[key] = value; p.write_text(json.dumps(m))
                with self.assertRaises(AssertionError): capture.verify_samples(root, ["x86_64"], ID)
        for mode in ("missing", "sample-symlink", "samples-symlink"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as d:
                root = Path(d) / "capture"; self.run_capture(root)
                if mode == "missing":
                    shutil.rmtree(root / "samples/20")
                else:
                    p = root / "samples" if mode == "samples-symlink" else root / "samples/20"
                    dst = Path(d) / "saved"; p.rename(dst); p.symlink_to(dst, target_is_directory=True)
                with self.assertRaises(AssertionError): capture.verify_samples(root, ["x86_64"], ID)

    def test_runtime_failure_and_os_error_do_not_retry_or_complete(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d) / "capture"
            with self.assertRaises(subprocess.CalledProcessError): self.run_capture(root, fail=6)
            self.assertTrue((root / "samples/03/publication/manifest.json").exists())
            self.assertFalse((root / "samples/03/r3-runtime-x86_64/manifest.json").exists())
            self.assertFalse((root / "samples/04").exists())
            self.assertFalse((root / "capture-complete-x86_64.json").exists())
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, ENV, clear=True), mock.patch.object(check, "identity", return_value=ID), mock.patch.object(capture.platform, "machine", return_value="x86_64"), mock.patch.object(capture.platform, "system", return_value="Linux"):
            runner = mock.Mock(side_effect=OSError("process-start-control"))
            root = Path(d) / "capture"
            with self.assertRaises(OSError): capture.capture(root, "x86_64", runner=runner)
            runner.assert_called_once()
            self.assertFalse((root / "capture-complete-x86_64.json").exists())
            self.assertIsNone(json.loads((root / "ledger-x86_64.jsonl").read_text())["returncode"])

    def test_arm_executes_twenty_then_original_aggregate_twenty(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d) / "capture"; self.run_capture(root)
            calls = self.run_capture(root, "aarch64")
            self.assertEqual([a[-1] for a, _ in calls[:20]], ["--runtime"] * 20)
            self.assertEqual(len(calls), 40)
            self.assertTrue(all(a[-2] == "--aggregate" for a, _ in calls[20:]))
            self.assertTrue((root / "aggregate-complete.json").exists())
            for _, env in calls:
                self.assertNotIn("GH_TOKEN", env); self.assertNotIn("GITHUB_TOKEN", env)

    def test_success_diagnostics_both_arches_stay_outside_twenty_pairs(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d) / "capture"; self.run_capture(root)
            calls = self.run_capture(root, "aarch64")
            self.assertEqual(sum(argv[-2] == "--aggregate" for argv, _ in calls), 20)
            for sample in capture.sample_dirs(root):
                for arch in ("x86_64", "aarch64"):
                    diagnostic = sample / f"r3-runtime-{arch}-diagnostics"
                    self.assertEqual({p.name for p in diagnostic.iterdir()}, {f"step-{s}.json" for s in range(3)})
                    manifest = json.loads((sample / f"r3-runtime-{arch}/manifest.json").read_text())
                    self.assertFalse(any("diagnostics" in name for name in manifest["files"]))
                self.assertEqual({p.name for p in (root / "pairs" / sample.name).iterdir()}, {"x86_64", "aarch64"})
            self.assertTrue((root / "aggregate-complete.json").exists())

    def test_diagnostics_optional_but_not_authority_or_arbitrary_siblings(self):
        import shutil
        for mode in ("absent", "file", "symlink", "broken-symlink", "nested-symlink", "foreign-arch", "extra", "missing-runtime", "missing-seal", "tampered-records", "bad-report", "bad-binding", "missing-publication"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as d:
                root = Path(d) / "capture"; self.run_capture(root)
                sample = root / "samples/20"
                diagnostic = sample / "r3-runtime-x86_64-diagnostics"
                if mode in {"absent", "file", "symlink", "broken-symlink"}:
                    shutil.rmtree(diagnostic)
                if mode == "file": diagnostic.write_text("not a directory")
                elif mode == "symlink": diagnostic.symlink_to(sample / "publication", target_is_directory=True)
                elif mode == "broken-symlink": diagnostic.symlink_to(sample / "nonexistent", target_is_directory=True)
                elif mode == "nested-symlink": (diagnostic / "nested").symlink_to(sample / "publication", target_is_directory=True)
                elif mode == "foreign-arch": (sample / "r3-runtime-aarch64-diagnostics").mkdir()
                elif mode == "extra": (sample / "arbitrary-diagnostics").mkdir()
                elif mode == "missing-runtime": shutil.rmtree(sample / "r3-runtime-x86_64")
                elif mode == "missing-seal": (sample / "r3-runtime-x86_64/manifest.json").unlink()
                elif mode == "tampered-records": (sample / "r3-runtime-x86_64/records.json").write_text("tampered")
                elif mode == "bad-report": self.bad_report(root)
                elif mode == "bad-binding": self.wrong_binding(root)
                elif mode == "missing-publication": shutil.rmtree(sample / "publication")
                if mode == "absent": capture.verify_samples(root, ["x86_64"], ID)
                else:
                    with self.assertRaises((AssertionError, FileNotFoundError)):
                        capture.verify_samples(root, ["x86_64"], ID)

    def test_arm_refuses_missing_x86_bytes_and_aggregate_failure_no_success(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d) / "capture"; self.run_capture(root)
            (root / "samples/01/r3-runtime-x86_64/runtime.log").unlink()
            with self.assertRaises(AssertionError): self.run_capture(root, "aarch64")
        with tempfile.TemporaryDirectory() as d:
            root = Path(d) / "capture"; self.run_capture(root)
            with self.assertRaises(subprocess.CalledProcessError): self.run_capture(root, "aarch64", fail=21)
            self.assertFalse((root / "aggregate-complete.json").exists())


class WorkflowTests(unittest.TestCase):
    def test_opt_in_permissions_and_all_existing_modes_preserved(self):
        text = (capture.ROOT / ".github/workflows/stability.yml").read_text()
        self.assertIn("r3_acquisition:", text)
        self.assertIn("validate-inputs:", text)
        self.assertIn("inputs.native_simulator && inputs.r3_acquisition", text)
        before, r3 = text.split("  r3-acquisition-x86:")
        self.assertEqual(before.count("!inputs.r3_acquisition"), 5)
        self.assertIn("actions: read", r3)
        self.assertNotIn("inputs.repeats", r3)
        self.assertNotIn("continue-on-error", r3)
        self.assertIn("github.event_name == 'workflow_dispatch' && inputs.r3_acquisition && !inputs.native_simulator", r3)
        self.assertEqual(r3.count("if: always()"), 2)
        self.assertIn("needs: [r3-acquisition-x86]", r3)
        self.assertIn("github.run_attempt", r3)
        self.assertNotIn("--publication", r3)  # one authoritative orchestration path


if __name__ == "__main__":
    unittest.main()
