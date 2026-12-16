"""Synthetic contract examples, not runtime/capacity measurements."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from tools.offline import step_compare as compare
from tools.offline.common import InputError
from tools.offline.tests.test_step import encode, sample

CLI = [sys.executable, "-B", "-m", "tools.offline.step_compare"]
ROOT = Path(__file__).resolve().parents[3]


class CompareTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.before = Path(self.directory.name) / "before.jsonl"
        self.after = Path(self.directory.name) / "after.jsonl"

    def files(self, before, after):
        self.before.write_text(encode(before), encoding="utf-8")
        self.after.write_text(encode(after), encoding="utf-8")

    def invoke(self, *extra):
        return subprocess.run([*CLI, "--before", str(self.before), "--after", str(self.after),
                               *extra], capture_output=True, text=True, cwd=ROOT, timeout=10)

    def success(self, *extra):
        result = self.invoke(*extra)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def refusal(self, *extra):
        result = self.invoke(*extra)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertTrue(result.stderr)
        self.assertNotIn("private-marker", result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_hand_checked_deltas(self):
        self.files([sample(i, step_ns=x, event_to_effect_ns=x * 10, missed_slot=i == 0)
                    for i, x in enumerate([40, 10, 30, 20])],
                   [sample(i, step_ns=x, event_to_effect_ns=x * 10, missed_slot=True)
                    for i, x in enumerate([5, 50, 15])])
        result = self.success("--expected-steps", "3")
        self.assertEqual(result["delta_ns"], {
            "step_ns": {"p50": -5, "p99": 10, "max": 10},
            "event_to_effect_ns": {"p50": -50, "p99": 100, "max": 100}})
        for metric in result["delta_ns"].values():
            self.assertTrue(all(type(value) is int for value in metric.values()))
        self.assertEqual(result["before"]["missed_slots"], {"numerator": 1, "denominator": 4})
        self.assertEqual(result["after"]["missed_slots"], {"numerator": 3, "denominator": 3})
        self.assertEqual(result["label"], "descriptive_not_qualification")
        self.assertIn("not paired or causal", result["interpretation"])

    def test_warmup_excluded_independently(self):
        self.files([sample(0, warmup=True, step_ns=999999, missed_slot=True),
                    sample(1, step_ns=10)],
                   [sample(0, warmup=True, step_ns=888888, missed_slot=True),
                    sample(1, warmup=True, step_ns=777777, missed_slot=True),
                    sample(2, step_ns=4), sample(3, step_ns=6)])
        result = self.success("--expected-steps", "1")
        for side, warmup, measured in (("before", 1, 1), ("after", 2, 2)):
            self.assertEqual(result[side]["warmup_count"], warmup)
            self.assertEqual(result[side]["measured_count"], measured)
            self.assertEqual(result[side]["missed_slots"]["numerator"], 0)
        self.assertEqual(result["delta_ns"]["step_ns"], {"p50": -6, "p99": -4, "max": -4})
        self.refusal("--expected-steps", "2")  # independently checks before
        self.files([sample(0), sample(1)], [sample(0)])
        self.refusal("--expected-steps", "2")  # independently checks after

    def test_provenance_kept_separate(self):
        before = sample()
        after = sample(run_id="other-run", host="other-host", source_commit="c" * 40)
        self.files([before], [after])
        result = self.success()
        for side, row in (("before", before), ("after", after)):
            self.assertEqual(result[side]["provenance"], {k: row[k] for k in compare.step.PROVENANCE})
        self.assertEqual(result["provenance_differences"], {
            "host": True, "run_id": True, "source_commit": True})
        self.files([before], [before])
        result = self.success()
        self.assertFalse(any(result["provenance_differences"].values()))
        self.assertTrue(all(value == 0 for m in result["delta_ns"].values() for value in m.values()))

    def test_incompatible_config_refused(self):
        # Frozen v1 already refuses every alternate configuration, before comparison.
        for field, value in (("schema_version", 2), ("engine", "wasmtime"),
                             ("workload", "private-marker"), ("coglets", 100), ("rate_hz", 60)):
            for side in ("before", "after"):
                with self.subTest(field=field, side=side):
                    self.files([sample(**{field: value})] if side == "before" else [sample()],
                               [sample(**{field: value})] if side == "after" else [sample()])
                    self.refusal()

    def test_invalid_after_has_no_partial_output(self):
        valid = encode([sample(run_id="private-marker")])
        bad_values = [valid + '{"private-marker":', valid + "\n", valid + valid,
                      valid.replace('"step_ns": 1', '"step_ns": 1, "step_ns": 2'),
                      valid.replace('"phases_ns": {}', '"phases_ns": {"x": NaN}'),
                      valid.replace('"phases_ns": {}', '"extra": ' + '[' * 5 + '0' + ']' * 5 + ', "phases_ns": {}')]
        for value in bad_values:
            self.files([sample()], [sample()])
            self.after.write_text(value, encoding="utf-8")
            self.refusal()
        self.after.write_bytes(b"\xffprivate-marker")
        self.refusal()
        self.after.unlink()
        self.refusal()
        self.refusal("--expected-steps", "private-marker")

    def test_bounded_regular_inputs(self):
        self.files([sample()], [sample()])
        size = self.before.stat().st_size
        with patch.object(compare, "MAX_BYTES", size):
            compare.report(self.before, self.after)
        with patch.object(compare, "MAX_BYTES", size - 1), self.assertRaises(InputError):
            compare.report(self.before, self.after)
        with patch.object(compare, "MAX_LINE_BYTES", size - 1), self.assertRaises(InputError):
            compare.report(self.before, self.after)
        self.files([sample()], [sample(0), sample(1)])
        with patch.object(compare, "MAX_RECORDS", 1), self.assertRaises(InputError):
            compare.report(self.before, self.after)
        self.after.unlink()
        self.after.mkdir()
        self.refusal()
        self.after.rmdir()
        os.mkfifo(self.after)
        self.refusal()  # timeout guards the nonblocking refusal
        self.after.unlink()
        with self.after.open("wb") as stream:
            stream.truncate(compare.MAX_BYTES + 1)
        self.refusal()
        self.after.write_bytes(b"x" * (compare.MAX_LINE_BYTES + 1))
        self.refusal()
        self.after.write_bytes(b"{}\n" * (compare.MAX_RECORDS + 1))
        self.refusal()


if __name__ == "__main__":
    unittest.main()
