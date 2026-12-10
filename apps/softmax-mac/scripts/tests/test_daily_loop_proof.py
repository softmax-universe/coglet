import importlib.util
import json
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
            home = Path(directory)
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

    def test_artifact_digest_mismatch_fails_before_launch(self):
        with tempfile.TemporaryDirectory() as directory:
            app = Path(directory) / "App.app"
            helpers = app / "Contents/Helpers"; helpers.mkdir(parents=True)
            (helpers / "cogletd").write_bytes(b"test")
            with patch.object(proof.subprocess, "run") as run:
                with self.assertRaises(ValueError):
                    proof.verified_helpers(app, {"cogletd": "0" * 64, "coglet-hub": "0" * 64}, "Z7589R323Y")
                self.assertEqual(run.call_count, 1)

    def test_silent_proof_does_not_claim_physical_acceptance(self):
        self.assertIn("authorized_realtime_speech_session", proof.UNESTABLISHED)
        self.assertIn("escape_under_100ms", proof.UNESTABLISHED)
        self.assertIn("artifact_notarization", proof.UNESTABLISHED)
