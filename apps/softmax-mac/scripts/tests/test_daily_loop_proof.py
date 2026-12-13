import importlib.util
import json
import os
import signal
import subprocess
import sys
import time
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("daily_loop_proof", Path(__file__).parents[1] / "daily_loop_proof.py")
assert SPEC is not None and SPEC.loader is not None
proof = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(proof)


class DailyLoopProofTests(unittest.TestCase):
    def transcript(self, phases=None):
        return "\n".join(json.dumps({"phase": phase, "passed": True}) for phase in (proof.PHASES if phases is None else phases))

    def test_complete_requires_every_ordered_phase_and_zero_exit(self):
        self.assertTrue(proof.evaluate(self.transcript(), 0))
        self.assertFalse(proof.evaluate(self.transcript(), 3))
        for phase in proof.PHASES:
            self.assertFalse(proof.evaluate(self.transcript([p for p in proof.PHASES if p != phase]), 0))
        self.assertFalse(proof.evaluate(self.transcript(list(reversed(proof.PHASES))), 0))
        self.assertFalse(proof.evaluate(self.transcript() + "\n" + self.transcript(), 0))

    def test_unknown_malformed_or_false_receipts_never_pass(self):
        for suffix in ("private provider reply", "{}", "null", "[]", '{"phase":"unexpected","passed":true}'):
            self.assertFalse(proof.evaluate(self.transcript() + "\n" + suffix, 0))
        self.assertFalse(proof.evaluate(self.transcript().replace('true', 'false', 1), 0))
        self.assertFalse(proof.evaluate(self.transcript().replace('true', '1', 1), 0))

    def test_sanitizer_drops_private_or_unknown_payloads(self):
        for line in ('{"phase":"ask","passed":true,"reply":"private"}', 'secret', 'null', '{"phase":"unknown","passed":true}'):
            self.assertIsNone(proof.safe_row(line))
        self.assertEqual(proof.safe_row('{"phase":"ask","passed":false}'), {"phase": "ask", "passed": False})

    def test_runtime_refuses_production_missing_history_and_symlinks(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory).resolve()
            fixture = home / "Library/Caches/hermes-coglet-fixtures/one/runtime"
            fixture.mkdir(parents=True, mode=0o700)
            with patch.object(proof.Path, "home", return_value=home):
                with self.assertRaises((ValueError, FileNotFoundError)):
                    proof.runtime_root(fixture)
                (fixture / "surface").mkdir(mode=0o700)
                for name in ("runtime.json", "binding.json", "surface/ledger.cbor"):
                    path = fixture / name; path.write_text("fixture"); path.chmod(0o600)
                self.assertEqual(proof.runtime_root(fixture), fixture)
                (fixture / "binding.json").chmod(0o644)
                with self.assertRaises(ValueError): proof.runtime_root(fixture)
                (fixture / "binding.json").chmod(0o600)
                alias = fixture.parent / "alias"; alias.symlink_to(fixture)
                with self.assertRaises(ValueError): proof.runtime_root(alias)
                with self.assertRaises(ValueError): proof.runtime_root(home)

    def test_work_inputs_require_explicit_guest_selections_and_router_files(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            setup = {"manifest": {"required_capabilities": ["intent.request", "intent.cancel", "speech.work_result", "speech.work_state"],
                                  "subscriptions": ["intent.report", "speech.work_intent", "speech.work_done"]},
                     "initial_files": {"/code/face/work.json": "00"}}
            def save():
                (root / "runtime.json").write_text(json.dumps({"setup": setup}))
            save()
            for name in ("router_binding.json", "work_router.json"):
                with self.assertRaisesRegex(ValueError, "Work inputs missing"):
                    proof.require_work_inputs(root)
                (root / name).write_text("{}")
            proof.require_work_inputs(root)
            for field in ("required_capabilities", "subscriptions"):
                original = setup["manifest"][field][:]
                for selection in original:
                    setup["manifest"][field] = [s for s in original if s != selection]
                    save()
                    with self.assertRaisesRegex(ValueError, "Work inputs missing"):
                        proof.require_work_inputs(root)
                setup["manifest"][field] = original
            setup["initial_files"].clear(); save()
            with self.assertRaisesRegex(ValueError, "Work inputs missing"):
                proof.require_work_inputs(root)
            self.assertFalse((root / proof.ATTEMPT_MARKER).exists())
            self.assertFalse((root / "runtime.wal").exists())

    def test_missing_setup_and_manifest_diagnose_without_reserving(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for runtime in ({}, {"setup": {}}, {"setup": None}, {"setup": {"manifest": None}}, []):
                (root / "runtime.json").write_text(json.dumps(runtime))
                with self.assertRaisesRegex(ValueError, "Work inputs missing"):
                    proof.require_work_inputs(root)
                self.assertFalse((root / proof.ATTEMPT_MARKER).exists())
                self.assertFalse((root / "runtime.wal").exists())

    def test_clock_preflight_failure_does_not_reserve_or_launch(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            wrapper = root / "clock"; wrapper.write_text("#!/bin/sh\nexit 1\n"); wrapper.chmod(0o700)
            evidence = root / "evidence.json"
            args = ["daily_loop_proof", "--runtime", str(root), "--app", str(root),
                    "--cogletd-sha256", "a" * 64, "--hub-sha256", "b" * 64,
                    "--team", "Z7589R323Y", "--evidence", str(evidence), "--acknowledge-live-write",
                    "--peer-clock-command", str(wrapper), "--peer", "hub:peer", "--receiver", "coglet:receiver"]
            def run(command, **kwargs):
                if "--check-peer-clock" in command:
                    raise subprocess.CalledProcessError(2, command)
            with patch.object(sys, "argv", args), patch.object(proof.platform, "system", return_value="Darwin"), \
                 patch.object(proof, "runtime_root", return_value=root), patch.object(proof, "require_work_inputs"), \
                 patch.object(proof, "verified_helpers", return_value={"cogletd": {"path": "d"}, "coglet-hub": {"path": "h"}}), \
                 patch.object(proof.subprocess, "run", side_effect=run) as commands, \
                 patch.object(proof, "reserve_attempt") as reserve, patch.object(proof, "run_bounded") as launch:
                with self.assertRaises(subprocess.CalledProcessError): proof.main()
                self.assertEqual(commands.call_count, 2)  # build, then read-only sample
                reserve.assert_not_called(); launch.assert_not_called()
            self.assertFalse(evidence.exists())
            self.assertFalse((root / proof.ATTEMPT_MARKER).exists())
            self.assertFalse((root / "runtime.wal").exists())

    def test_consumed_fixture_refuses_even_with_new_evidence_name(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            proof.require_fresh_attempt(root)
            (root / "runtime.wal").write_bytes(b"retained state")
            with self.assertRaisesRegex(ValueError, "retained runtime WAL"):
                proof.require_fresh_attempt(root)
            self.assertEqual((root / "runtime.wal").read_bytes(), b"retained state")
            (root / "runtime.wal").unlink()
            (root / "runtime.wal").symlink_to(root / "missing")
            with self.assertRaises(ValueError):
                proof.require_fresh_attempt(root)
            with self.assertRaises(ValueError):
                proof.reserve_attempt(root)

    def test_attempt_reservation_is_exclusive_and_survives_interruption(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            proof.reserve_attempt(root)
            with self.assertRaises(FileExistsError):
                proof.reserve_attempt(root)
            with self.assertRaisesRegex(ValueError, "prior daily-loop attempt"):
                proof.require_fresh_attempt(root)

    def test_artifact_digest_mismatch_fails_before_launch(self):
        with tempfile.TemporaryDirectory() as directory:
            app = Path(directory).resolve() / "App.app"
            helpers = app / "Contents/Helpers"; helpers.mkdir(parents=True)
            (helpers / "cogletd").write_bytes(b"test")
            with patch.object(proof.subprocess, "run") as run:
                with self.assertRaises(ValueError):
                    proof.verified_helpers(app, {"cogletd": "0" * 64, "coglet-hub": "0" * 64}, "Z7589R323Y")
                self.assertEqual(run.call_count, 1)

    def test_cancellation_reaps_real_owner_and_separately_grouped_child(self):
        # A real cooperative owner models the native custody fence: its child is
        # outside the owner's group and must be explicitly reaped on SIGTERM.
        owner_code = '''
import os, signal, subprocess, sys, time
child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"], start_new_session=True)
def stop(number, frame):
    child.kill(); child.wait(); sys.exit(128 + number)
signal.signal(signal.SIGTERM, stop)
print(child.pid, flush=True)
while True: time.sleep(1)
'''
        for interruption in (KeyboardInterrupt, InterruptedError, subprocess.TimeoutExpired):
            with self.subTest(interruption=interruption):
                real_popen = subprocess.Popen
                processes = []
                children = []
                def launch(*args, **kwargs):
                    process = real_popen(*args, **kwargs)
                    processes.append(process)
                    communicate = process.communicate
                    def first(*unused_args, **unused_kwargs):
                        children.append(int(process.stdout.readline()))
                        process.communicate = communicate
                        if interruption is subprocess.TimeoutExpired:
                            raise interruption("probe", 240)
                        raise interruption()
                    process.communicate = first
                    return process
                try:
                    with patch.object(proof.subprocess, "Popen", side_effect=launch):
                        with self.assertRaises(interruption):
                            proof.run_bounded([sys.executable, "-c", owner_code], os.environ.copy())
                    self.assertIsNotNone(processes[0].poll())
                    with self.assertRaises(ProcessLookupError): os.kill(children[0], 0)
                finally:
                    for process in processes:
                        if process.poll() is None: process.kill(); process.wait()
                    for pid in children:
                        try: os.kill(pid, signal.SIGKILL)
                        except ProcessLookupError: pass

    def test_silent_proof_does_not_claim_physical_acceptance(self):
        self.assertIn("authorized_realtime_speech_session", proof.UNESTABLISHED)
        self.assertIn("escape_under_100ms", proof.UNESTABLISHED)
        self.assertIn("artifact_notarization", proof.UNESTABLISHED)
