"""Stdlib-only acceptance and refusal tests for the offline report CLI."""

import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("calibration_report", Path(__file__).with_name("report.py"))
assert SPEC is not None and SPEC.loader is not None
report = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(report)


def decision(identity, confidence, question="route"):
    return {"decision_id": identity, "question": question, "confidence_millionths": confidence}


def outcome(identity, correct, question="route"):
    return {"decision_id": identity, "question": question, "correct": correct}


class CalibrationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.decisions = self.root / "decisions.jsonl"
        self.outcomes = self.root / "outcomes.jsonl"

    def write(self, path, rows):
        path.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")

    def evaluate(self, decisions, outcomes, thresholds=()):
        self.write(self.decisions, decisions)
        self.write(self.outcomes, outcomes)
        return report.build_report(report.read_records(self.decisions, "decisions"),
                                   report.read_records(self.outcomes, "outcomes"), thresholds)

    def test_known_calibration_bins(self):
        question = self.evaluate(
            [decision("a", 800000), decision("b", 850000), decision("c", 1000000),
             decision("d", 0), decision("e", 100000)],
            [outcome("a", True), outcome("b", False), outcome("c", True),
             outcome("d", False), outcome("e", True)],
        )["questions"][0]
        self.assertEqual(question["sample_count"], 5)
        self.assertEqual(question["observed_accuracy_millionths"], 600000)
        bucket = question["bins"][8]
        self.assertEqual(bucket["labeled_count"], 2)
        self.assertEqual(bucket["mean_confidence_millionths"], 825000)
        self.assertEqual(bucket["observed_accuracy_millionths"], 500000)
        self.assertEqual(bucket["calibration_error_millionths"], 325000)
        self.assertEqual(question["expected_calibration_error_millionths"], 310000)
        self.assertEqual(question["bins"][0]["sample_count"], 1)
        self.assertEqual(question["bins"][1]["sample_count"], 1)
        self.assertEqual(question["bins"][9]["sample_count"], 1)
        self.assertTrue(question["bins"][9]["upper_inclusive"])
        self.assertIsNone(question["bins"][2]["observed_accuracy_millionths"])
        self.assertEqual(report._ratio(1, 2), 1)
        self.assertEqual(report._ratio(1, 3), 0)

    def test_per_question_isolation(self):
        result = self.evaluate(
            [decision("a", 900000, "z"), decision("b", 900000, "a")],
            [outcome("a", True, "z"), outcome("b", False, "a")],
        )
        self.assertEqual([q["question"] for q in result["questions"]], ["a", "z"])
        self.assertEqual([q["observed_accuracy_millionths"] for q in result["questions"]],
                         [0, 1000000])
        self.assertEqual([q["expected_calibration_error_millionths"] for q in result["questions"]],
                         [900000, 100000])
        self.assertNotIn("observed_accuracy_millionths", result)

    def test_missing_outcome_coverage(self):
        question = self.evaluate(
            [decision("a", 800000), decision("b", 850000), decision("c", 900000)],
            [outcome("a", True), outcome("b", None)],
        )["questions"][0]
        self.assertEqual(question["labeled_count"], 1)
        self.assertEqual(question["missing_outcome_count"], 2)
        self.assertEqual(question["coverage_millionths"], 333333)
        self.assertEqual(question["observed_accuracy_millionths"], 1000000)
        self.assertEqual(question["expected_calibration_error_millionths"], 200000)
        self.assertEqual(question["bins"][8]["mean_confidence_millionths"], 800000)
        self.assertIsNone(question["bins"][9]["observed_accuracy_millionths"])
        unknown = self.evaluate([decision("a", 1000000)], [])["questions"][0]
        self.assertEqual(unknown["coverage_millionths"], 0)
        self.assertIsNone(unknown["expected_calibration_error_millionths"])
        self.assertEqual(self.evaluate([], []), {"report_version": 1, "scale": 1000000, "questions": []})

    def test_threshold_inclusive_endpoints_and_unknown_denominators(self):
        q = self.evaluate(
            [decision("zero", 0), decision("below", 799999), decision("equal", 800000),
             decision("above", 800001), decision("null", 999999), decision("max", 1000000)],
            [outcome("zero", False), outcome("below", True), outcome("equal", True),
             outcome("above", False), outcome("null", None)],
            [0, 800000, 1000000],
        )["questions"][0]
        self.assertEqual(q["thresholds"], [
            {"threshold_millionths": 0, "acted_count": 6, "escalated_count": 0,
             "acted_labeled_count": 4, "acted_unknown_count": 2,
             "acted_label_coverage_millionths": 666667,
             "acted_observed_accuracy_millionths": 500000},
            {"threshold_millionths": 800000, "acted_count": 4, "escalated_count": 2,
             "acted_labeled_count": 2, "acted_unknown_count": 2,
             "acted_label_coverage_millionths": 500000,
             "acted_observed_accuracy_millionths": 500000},
            {"threshold_millionths": 1000000, "acted_count": 1, "escalated_count": 5,
             "acted_labeled_count": 0, "acted_unknown_count": 1,
             "acted_label_coverage_millionths": 0,
             "acted_observed_accuracy_millionths": None},
        ])

    def test_threshold_all_escalated_and_question_isolation(self):
        result = self.evaluate(
            [decision("a", 800000, "z"), decision("b", 800000, "a"),
             decision("c", 799999, "low")],
            [outcome("a", True, "z"), outcome("b", False, "a"),
             outcome("c", True, "low")], [800000],
        )
        a, low, z = [q["thresholds"][0] for q in result["questions"]]
        self.assertEqual(a["acted_observed_accuracy_millionths"], 0)
        self.assertEqual(z["acted_observed_accuracy_millionths"], 1000000)
        self.assertEqual(low["acted_count"], 0)
        self.assertEqual(low["escalated_count"], 1)
        self.assertEqual(low["acted_labeled_count"], 0)
        self.assertEqual(low["acted_unknown_count"], 0)
        self.assertIsNone(low["acted_label_coverage_millionths"])
        self.assertIsNone(low["acted_observed_accuracy_millionths"])
        self.assertIn("acted_label_coverage=unknown acted_accuracy=unknown",
                      report.text_report(result))
        self.assertEqual(self.evaluate([], [], [0, 1000000])["questions"], [])

    def test_threshold_cli_determinism_default_compatibility_and_read_only(self):
        decisions = [decision("a", 800000), decision("b", 999999), decision("c", 0, "other")]
        outcomes = [outcome("a", True), outcome("c", False, "other")]
        baseline = self.evaluate(decisions, outcomes)
        expected = self.evaluate(decisions, outcomes, [800000, 0, 1000000, 800000])
        reordered = self.evaluate(list(reversed(decisions)), list(reversed(outcomes)),
                                  [1000000, 800000, 0])
        self.assertEqual(expected, reordered)
        without = json.loads(json.dumps(expected))
        for q in without["questions"]:
            del q["thresholds"]
        self.assertEqual(without, baseline)
        self.assertEqual(report.build_report({}, {}), report.build_report({}, {}, []))
        paths = (self.decisions, self.outcomes)
        before = [(p.read_bytes(), p.stat().st_mtime_ns) for p in paths]
        command = [sys.executable, str(Path(__file__).with_name("report.py")),
                   "--decisions", str(paths[0]), "--outcomes", str(paths[1])]
        flags = ["--threshold-millionths", "800000", "--threshold-millionths", "0",
                 "--threshold-millionths", "1000000", "--threshold-millionths", "800000"]
        sorted_flags = ["--threshold-millionths", "0", "--threshold-millionths", "800000",
                        "--threshold-millionths", "1000000"]
        for fmt in ("json", "text"):
            first = subprocess.run(command + flags + ["--format", fmt],
                                   capture_output=True, check=True)
            second = subprocess.run(command + sorted_flags + ["--format", fmt],
                                    capture_output=True, check=True)
            self.assertEqual(first.stdout, second.stdout)
            if fmt == "json":
                self.assertEqual(json.loads(first.stdout), expected)
            else:
                self.assertEqual(first.stdout.decode(), report.text_report(expected))
        maximum = subprocess.run(command + ["--threshold-millionths", "0"] * report.MAX_THRESHOLDS,
                                 capture_output=True, check=True)
        self.assertEqual(len(json.loads(maximum.stdout)["questions"][0]["thresholds"]), 1)
        self.assertEqual(before, [(p.read_bytes(), p.stat().st_mtime_ns) for p in paths])

    def test_invalid_thresholds_fail_before_reading_with_empty_stdout(self):
        self.write(self.decisions, [decision("a", 800000)])
        self.write(self.outcomes, [outcome("a", True)])
        paths = (self.decisions, self.outcomes)
        before = [(p.read_bytes(), p.stat().st_mtime_ns) for p in paths]
        cases = [["--threshold-millionths", value] for value in
                 ("-1", "1000001", "0.5", "1e6", "NaN", "true", "", " 1", "+1",
                  "1_000", "１２", "0" * 10000)]
        cases += [["--threshold-millionths"],
                  ["--threshold-millionths", "0"] * (report.MAX_THRESHOLDS + 1)]
        for flags in cases:
            with self.subTest(flags=str(flags)[:100]):
                with patch.object(report, "read_records", side_effect=AssertionError("read")):
                    with contextlib.redirect_stdout(io.StringIO()) as stdout, \
                            contextlib.redirect_stderr(io.StringIO()):
                        with self.assertRaises(SystemExit) as error:
                            report.main(["--decisions", str(paths[0]), "--outcomes", str(paths[1])] + flags)
                self.assertEqual(error.exception.code, 2)
                self.assertEqual(stdout.getvalue(), "")
                failed = subprocess.run(
                    [sys.executable, str(Path(__file__).with_name("report.py")),
                     "--decisions", str(paths[0]), "--outcomes", str(paths[1])] + flags,
                    capture_output=True,
                )
                self.assertEqual(failed.returncode, 2)
                self.assertEqual(failed.stdout, b"")
                self.assertTrue(failed.stderr)
        for values in ([True], [-1], [1000001], [0.5], ["800000"], [0] * 33):
            with self.assertRaises(report.InputError):
                report.build_report({}, {}, values)
        self.assertEqual(before, [(p.read_bytes(), p.stat().st_mtime_ns) for p in paths])

    def test_duplicate_and_mismatched_outcomes_refused(self):
        cases = [
            ([decision("a", 1), decision("a", 2)], []),
            ([decision("a", 1)], [outcome("a", True), outcome("a", False)]),
            ([decision("a", 1)], [outcome("b", True)]),
            ([decision("a", 1)], [outcome("a", True, "other")]),
            ([decision("a", 1)], [outcome("a", None, "other")]),
            ([decision("a", 1), decision("a", 2, "other")], []),
        ]
        for decisions, outcomes in cases:
            with self.subTest(decisions=decisions, outcomes=outcomes):
                with self.assertRaises(report.InputError):
                    self.evaluate(decisions, outcomes)

    def test_bounded_strict_input(self):
        bad = [
            b'{"decision_id":"a","question":"q","confidence_millionths":1,"question":"q"}',
            b'{"decision_id":"a","question":"q","confidence_millionths":NaN}',
            b'{"decision_id":"a","question":"q","confidence_millionths":Infinity}',
            b'{"decision_id":"a","question":"q","confidence_millionths":1e999}',
            b'{"decision_id":"a","question":"q","confidence_millionths":0.5}',
            b'{"decision_id":"a","question":"q","confidence_millionths":true}',
            b'{"decision_id":"a","question":"q","confidence_millionths":-1}',
            b'{"decision_id":"a","question":"q","confidence_millionths":1000001}',
            b'{"decision_id":"a","question":"q","confidence_millionths":1,"extra":0}',
            b'{"decision_id":"a","question":"q"}',
            b'{"decision_id":"","question":"q","confidence_millionths":1}',
            b'{"decision_id":"a","question":"\\ud800","confidence_millionths":1}',
            b'[]', b'\xff', b'\n', b'{} {}', b'[' * 2000,
        ]
        for raw in bad:
            with self.subTest(raw=raw[:100]):
                self.decisions.write_bytes(raw)
                with self.assertRaises(report.InputError):
                    report.read_records(self.decisions, "decisions")
        self.write(self.decisions, [decision("a", 1)])
        size = self.decisions.stat().st_size
        with patch.object(report, "MAX_BYTES", size):
            self.assertEqual(len(report.read_records(self.decisions, "decisions")), 1)
        with patch.object(report, "MAX_BYTES", size - 1):
            with self.assertRaises(report.InputError):
                report.read_records(self.decisions, "decisions")
        with patch.object(report, "MAX_LINE_BYTES", size - 1):
            with self.assertRaises(report.InputError):
                report.read_records(self.decisions, "decisions")
        with patch.object(report, "MAX_RECORDS", 1):
            self.assertEqual(len(report.read_records(self.decisions, "decisions")), 1)
            with self.decisions.open("ab") as source:
                source.write(b"not json\n")
            with self.assertRaisesRegex(report.InputError, "record limit"):
                report.read_records(self.decisions, "decisions")
        if hasattr(os, "mkfifo"):
            fifo = self.root / "fifo"
            os.mkfifo(fifo)
            with self.assertRaisesRegex(report.InputError, "regular files"):
                report.read_records(fifo, "decisions")
        for correct in (1, "true", [], {}):
            with self.subTest(correct=correct):
                with self.assertRaises(report.InputError):
                    self.evaluate([decision("a", 1)], [outcome("a", correct)])

    def test_deterministic_read_only_report(self):
        decisions = [decision("b", 800000, "z\nline"), decision("a", 900000, "a")]
        outcomes = [outcome("b", True, "z\nline"), outcome("a", None, "a")]
        expected = self.evaluate(decisions, outcomes)
        self.assertEqual(expected, self.evaluate(list(reversed(decisions)), list(reversed(outcomes))))
        paths = (self.decisions, self.outcomes)
        before = [(hashlib.sha256(p.read_bytes()).hexdigest(), p.stat().st_mtime_ns) for p in paths]
        command = [sys.executable, str(Path(__file__).with_name("report.py")), "--decisions", str(paths[0]),
                   "--outcomes", str(paths[1])]
        first = subprocess.run(command, capture_output=True, check=True)
        second = subprocess.run(command, capture_output=True, check=True)
        self.assertEqual(first.stdout, second.stdout)
        self.assertEqual(json.loads(first.stdout), expected)
        text = subprocess.run(command + ["--format", "text"], capture_output=True, check=True)
        self.assertEqual(text.stdout.decode(), report.text_report(expected))
        self.assertIn('question "z\\nline"', text.stdout.decode())
        self.assertIn("accuracy=unknown", text.stdout.decode())
        self.assertEqual(before, [(hashlib.sha256(p.read_bytes()).hexdigest(), p.stat().st_mtime_ns) for p in paths])
        self.assertEqual(sorted(p.name for p in self.root.iterdir()), ["decisions.jsonl", "outcomes.jsonl"])
        self.outcomes.write_text('{"bad":0}\n')
        failed = subprocess.run(command, capture_output=True)
        self.assertEqual(failed.returncode, 2)
        self.assertEqual(failed.stdout, b"")
        self.assertIn(b"calibration:", failed.stderr)
        with contextlib.redirect_stdout(io.StringIO()) as stdout, contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(report.main(["--decisions", str(self.root / "absent"),
                                          "--outcomes", str(paths[1])]), 2)
        self.assertEqual(stdout.getvalue(), "")


if __name__ == "__main__":
    unittest.main()
