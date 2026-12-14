"""Contract fixtures only: these timings are not runtime measurements."""

import copy
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import report


def sample(index=0, **changes):
    row = dict(schema_version=1, run_id="fixture-run", source_commit="a" * 40,
               host="fixture-host", engine="wamr", workload="stateful-runtime-v1",
               coglets=1, rate_hz=10, sample_index=index, warmup=False,
               step_ns=index + 1, event_to_effect_ns=1000 - index,
               missed_slot=False, state_hash="b" * 64, outcome="ok", phases_ns={})
    row.update(changes)
    return row


def encode(rows):
    return "".join(json.dumps(row) + "\n" for row in rows)


class ReportTests(unittest.TestCase):
    def parse(self, rows, expected=None):
        return report.report(io.StringIO(encode(rows)), expected)

    def test_hand_checked_nearest_rank_and_warmup_exclusion(self):
        rows = [sample(0, warmup=True, step_ns=999999, missed_slot=True)]
        rows += [sample(i + 1, step_ns=i + 1, event_to_effect_ns=(i + 1) * 10,
                        missed_slot=i in (0, 99)) for i in range(100)]
        result = self.parse(rows, 100)
        self.assertEqual(result["step_ns"], dict(p50=50, p99=99, max=100))
        self.assertEqual(result["event_to_effect_ns"], dict(p50=500, p99=990, max=1000))
        self.assertEqual(result["warmup_count"], 1)
        self.assertEqual(result["measured_count"], 100)
        self.assertEqual(result["missed_slots"], 2)
        self.assertEqual(result["provenance"], {k: rows[0][k] for k in report.PROVENANCE})

    def test_small_odd_even_unsorted_and_zero(self):
        for values, expected in [([0], (0, 0, 0)), ([40, 10, 30, 20], (20, 40, 40)),
                                 ([9, 1, 3], (3, 9, 9))]:
            with self.subTest(values=values):
                result = self.parse([sample(i, step_ns=v) for i, v in enumerate(values)])
                self.assertEqual(result["step_ns"], dict(zip(("p50", "p99", "max"), expected)))

    def test_warmup_after_measurement_rejected(self):
        for flags, line in [([False, True, False], 2),
                            ([True, False, True], 3),
                            ([False, True], 2)]:
            with self.subTest(flags=flags), self.assertRaisesRegex(
                    report.InvalidRun,
                    f"^line {line}: warmup after measurement begins$"):
                self.parse([sample(i, warmup=flag) for i, flag in enumerate(flags)])

    def test_zero_warmup_valid(self):
        result = self.parse([sample(0), sample(1)], 2)
        self.assertEqual(result["warmup_count"], 0)
        self.assertEqual(result["measured_count"], 2)
        self.assertEqual(result["step_ns"], dict(p50=1, p99=2, max=2))

    def test_initial_warmup_prefix_valid(self):
        rows = [sample(i, warmup=i < 2, step_ns=999 if i < 2 else i,
                       missed_slot=i < 2) for i in range(4)]
        result = self.parse(rows, 2)
        self.assertEqual(result["warmup_count"], 2)
        self.assertEqual(result["measured_count"], 2)
        self.assertEqual(result["step_ns"], dict(p50=2, p99=3, max=3))
        self.assertEqual(result["missed_slots"], 0)

    def test_required_fields(self):
        for field in report.REQUIRED:
            row = sample()
            del row[field]
            with self.subTest(field=field), self.assertRaises(report.InvalidRun):
                self.parse([row])

    def test_numeric_types_and_ranges(self):
        for field in ("schema_version", "coglets", "rate_hz", "sample_index", "step_ns",
                      "event_to_effect_ns"):
            for bad in (-1, True, False, 1.0, "1", None, [], {}):
                with self.subTest(field=field, bad=bad), self.assertRaises(report.InvalidRun):
                    self.parse([sample(**{field: bad})])
        for bad in (-1, True, 1.5, None, "0"):
            with self.subTest(phase=bad), self.assertRaises(report.InvalidRun):
                self.parse([sample(phases_ns={"commit": bad})])

    def test_other_invalid_values(self):
        cases = {"schema_version": [0, 2], "coglets": [0, 2], "rate_hz": [0, 11],
                 "engine": ["mock", 1], "workload": ["other", None],
                 "outcome": ["error", None], "host": ["", " ", 1], "run_id": ["", None],
                 "source_commit": ["A" * 40, "a" * 39, "g" * 40, 1, "a" * 40 + "\n"],
                 "state_hash": ["b" * 63, "z" * 64, None, "b" * 64 + "\n"],
                 "warmup": [0, 1, "false", None], "missed_slot": [0, 1, None],
                 "phases_ns": [[], 0, None]}
        for field, values in cases.items():
            for bad in values:
                with self.subTest(field=field, bad=bad), self.assertRaises(report.InvalidRun):
                    self.parse([sample(**{field: bad})])

    def test_mixed_provenance(self):
        for field, value in (("run_id", "other"), ("host", "other"),
                             ("source_commit", "c" * 40), ("rate_hz", 11),
                             ("coglets", 2), ("engine", "mock"),
                             ("workload", "other"), ("schema_version", 2)):
            with self.subTest(field=field), self.assertRaises(report.InvalidRun):
                self.parse([sample(0, warmup=True), sample(1, **{field: value})])

    def test_duplicate_gap_and_out_of_order(self):
        for indexes in ([1], [0, 0], [0, 2], [0, 2, 1]):
            with self.subTest(indexes=indexes), self.assertRaises(report.InvalidRun):
                self.parse([sample(i) for i in indexes])

    def test_malformed_nonfinite_duplicate_keys_and_blank_rows(self):
        valid = encode([sample()])
        cases = ["", "\n", "{}", "[]", "null", valid + "\n", valid[:-4],
                 valid + '{"sample_index":', valid.replace('"step_ns": 1', '"step_ns": NaN'),
                 valid.replace('"step_ns": 1', '"step_ns": Infinity'),
                 valid.replace('"step_ns": 1', '"step_ns": -Infinity'),
                 valid.replace('"step_ns": 1', '"step_ns": 0, "step_ns": 1'),
                 valid.replace('"phases_ns": {}', '"phases_ns": {"x": 0, "x": 1}')]
        for text in cases:
            with self.subTest(text=text[:40]), self.assertRaises(report.InvalidRun):
                report.report(io.StringIO(text))

    def test_expected_steps_and_zero_measured(self):
        with self.assertRaises(report.InvalidRun):
            self.parse([sample(warmup=True)])
        with self.assertRaises(report.InvalidRun):
            self.parse([sample(0, warmup=True), sample(1)], 2)
        for bad in (0, -1, True, 1.0):
            with self.subTest(expected=bad), self.assertRaises(report.InvalidRun):
                self.parse([sample()], bad)
        self.assertEqual(self.parse([sample(0), sample(1)], 1)["measured_count"], 2)

    def test_no_equal_timing_boundary_assumption(self):
        result = self.parse([sample(step_ns=100, event_to_effect_ns=1,
                                    phases_ns={"admission": 0, "commit": 500})])
        self.assertEqual(result["event_to_effect_ns"]["max"], 1)

    def test_report_does_not_mutate_objects(self):
        rows = [sample()]
        original = copy.deepcopy(rows)
        self.parse(rows)
        self.assertEqual(rows, original)


class CliTests(unittest.TestCase):
    def invoke(self, data, *args):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "samples.jsonl"
            path.write_bytes(data)
            before = path.read_bytes()
            result = subprocess.run([sys.executable, str(Path(report.__file__)), str(path), *args],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(path.read_bytes(), before)
            return result

    def test_json_and_text(self):
        data = encode([sample()]).encode()
        result = self.invoke(data, "--json", "--expected-steps", "1")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        self.assertEqual(json.loads(result.stdout)["measured_count"], 1)
        text = self.invoke(data)
        self.assertEqual(text.returncode, 0, text.stderr)
        self.assertIn("step_ns: p50=1 p99=1 max=1", text.stdout)

    def test_interleaved_warmup_cli_nonzero(self):
        private = "private-row-value-not-for-diagnostics"
        data = encode([sample(i, warmup=flag, run_id=private, host=private,
                              phases_ns={private: 1})
                       for i, flag in enumerate([False, True, False])]).encode()
        for args in ((), ("--json",)):
            with self.subTest(args=args):
                result = self.invoke(data, *args)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, "")
                self.assertEqual(result.stderr,
                                 "step-cost: line 2: warmup after measurement begins\n")
                self.assertNotIn(private, result.stderr)

    def test_negative_cli_no_partial_output(self):
        for data, args in [(b"{", []), (b"\xff", []),
                           (encode([sample()]).encode(), ["--expected-steps", "100"]),
                           (encode([sample()]).encode(), ["--expected-steps", "0"]),
                           (encode([sample()]).encode(), ["--expected-steps", "true"]),
                           (encode([sample(0), sample(2)]).encode(), [])]:
            with self.subTest(data=data, args=args):
                result = self.invoke(data, "--json", *args)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")
                self.assertTrue(result.stderr)

    def test_missing_input(self):
        with tempfile.TemporaryDirectory() as directory:
            result = subprocess.run([sys.executable, str(Path(report.__file__)),
                                     str(Path(directory) / "missing"), "--json"],
                                    capture_output=True, text=True, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")


if __name__ == "__main__":
    unittest.main()
