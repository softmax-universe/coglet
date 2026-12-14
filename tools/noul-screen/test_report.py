"""Named regressions for the offline-only raw probability comparison."""

import contextlib
import copy
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("noul_report", Path(__file__).with_name("report.py"))
assert SPEC is not None and SPEC.loader is not None
report = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(report)


def case(identity="a", p=800000, label: bool | None = True, question="gate"):
    return dict(case_id=identity, question=question, p_true_millionths=p, should_call=label)


class ReportTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.path = Path(self.tmp.name) / "cases.jsonl"

    def save(self, records):
        self.path.write_text("".join(json.dumps(r) + "\n" for r in records), encoding="utf-8")
        return self.path

    def run_main(self, *args):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = report.main(["--input", str(self.path), *args])
        return code, out.getvalue(), err.getvalue()

    def refused(self, raw):
        self.path.write_bytes(raw)
        code, out, err = self.run_main("--threshold", "800000")
        self.assertEqual((code, out), (2, ""))
        self.assertTrue(err)

    def test_raw_probability_threshold_boundary_acceptance(self):
        records = [case(str(i), p, label) for i, (p, label) in enumerate([
            (900000, True), (800000, False), (799999, True), (100000, False), (850000, None)])]
        self.save(records)
        result = report.build_report(report.read_records(self.path), [800000])
        row = result["questions"][0]["thresholds"][0]
        for key, expected in {"call_count": 3, "skip_count": 2, "labeled_count": 4,
                              "false_skip_count": 1, "unnecessary_call_count": 1,
                              "coverage_millionths": 800000, "accuracy_millionths": 500000,
                              "false_skip_rate_millionths": 500000,
                              "unnecessary_call_rate_millionths": 500000}.items():
            self.assertEqual(row[key], expected, key)

    def test_endpoints_and_inclusive_equality(self):
        records = [case("zero", 0, False), case("one", 1000000, True)]
        rows = report.build_report(records, [1000000, 0])["questions"][0]["thresholds"]
        self.assertEqual([r["call_count"] for r in rows], [2, 1])
        self.assertEqual(rows[1]["false_skip_count"], 0)
        self.assertEqual(rows[1]["unnecessary_call_count"], 0)

    def test_question_isolation_and_unknown_denominators(self):
        records = [case("a", 900000, True, "a"), case("b", 100000, False, "b")]
        base = report.build_report(records, [800000])
        records += [case("u", 100000, None, "a"), case("v", 900000, None, "unknown")]
        result = report.build_report(records, [800000])
        self.assertEqual(result["questions"][1], base["questions"][1])
        a = result["questions"][0]["thresholds"][0]
        self.assertEqual(a["accuracy_millionths"], 1000000)
        self.assertEqual(a["labeled_count"], 1)
        self.assertEqual(a["coverage_millionths"], 500000)
        self.assertIsNone(a["unnecessary_call_rate_millionths"])
        unknown = result["questions"][2]["thresholds"][0]
        for key in ("accuracy_millionths", "false_skip_rate_millionths", "unnecessary_call_rate_millionths"):
            self.assertIsNone(unknown[key])
        self.assertEqual(unknown["coverage_millionths"], 0)
        self.assertEqual(unknown["labeled_call_count"], 0)

    def test_unknowns_never_dilute_existing_errors(self):
        records = [case("a", 0, True), case("b", 1000000, False)]
        before = report.build_report(records, [500000])["questions"][0]["thresholds"][0]
        records.extend(case(str(i), i, None) for i in range(30))
        after = report.build_report(records, [500000])["questions"][0]["thresholds"][0]
        for key in ("false_skip_rate_millionths", "unnecessary_call_rate_millionths", "accuracy_millionths"):
            self.assertEqual(before[key], after[key])

    def test_empty_input_and_rate_rounding(self):
        self.save([])
        code, out, _ = self.run_main("--threshold", "0")
        self.assertEqual(code, 0)
        self.assertEqual(json.loads(out)["questions"], [])
        self.assertIsNone(report._rate(0, 0))
        self.assertEqual(report._rate(1, 3), 333333)
        self.assertEqual(report._rate(1, 128), 7813)

    def test_cli_deterministic_reordered_records_thresholds_keys(self):
        records = [case("z", 0, None, "z"), case("a", 800000, False, "a")]
        self.save(records)
        first = {}
        for fmt in ("json", "text"):
            code, out, _ = self.run_main("--threshold", "900000", "--threshold", "800000", "--format", fmt)
            self.assertEqual(code, 0)
            first[fmt] = out
        self.save([dict(reversed(list(r.items()))) for r in reversed(records)])
        for fmt in first:
            code, out, _ = self.run_main("--format", fmt, "--threshold", "800000", "--threshold", "900000")
            self.assertEqual((code, out), (0, first[fmt]))
        self.assertEqual(first["json"], report.render_json(json.loads(first["json"])))

    def test_reject_duplicate_keys_and_ids_globally(self):
        self.refused(b'{"case_id":"a","case_id":"b","question":"q","p_true_millionths":0,"should_call":true}\n')
        self.save([case(), case(question="other")])
        code, out, _ = self.run_main("--threshold", "1")
        self.assertEqual((code, out), (2, ""))

    def test_reject_unknown_missing_and_invalid_fields(self):
        invalid = [[], {}, {**case(), "unknown": 1}]
        for key in case():
            missing = case()
            del missing[key]
            invalid.append(missing)
        for value in (True, False, -1, 1000001, 0.5, "800000", None):
            invalid.append({**case(), "p_true_millionths": value})
        for value in (0, 1, "true", [], {}):
            invalid.append({**case(), "should_call": value})
        for key in ("case_id", "question"):
            for value in (None, 1, "", "x" * 257, "\ud800", "line\nbreak"):
                invalid.append({**case(), key: value})
        for record in invalid:
            with self.subTest(record=ascii(record)):
                self.refused((json.dumps(record) + "\n").encode())
        for raw in (b"\n", b"\xff\n", b"null\n", b"NaN\n", b"{}{}\n", b"[" * 1500):
            with self.subTest(raw=raw[:30]):
                self.refused(raw)

    def test_reject_invalid_thresholds_before_reading(self):
        for values in ([], [True], [False], [0.5], [-1], [1000001], [1, 1], list(range(33))):
            with self.subTest(values=values), self.assertRaises(report.InputError):
                report.validate_thresholds(values)
        for value in ("NaN", "inf", "0.8", "-1", "1000001", "true", "١", "9" * 10000):
            code, out, _ = self.run_main("--threshold", value)
            self.assertEqual((code, out), (2, ""))
        with patch.object(report, "read_records", side_effect=AssertionError("read")):
            for args in (["--threshold", "1", "--threshold", "1"], ["--threshold", "0"] * 33):
                self.assertEqual(self.run_main(*args)[:2], (2, ""))

    def test_preallocation_byte_line_record_question_bounds(self):
        self.save([case()])
        size = self.path.stat().st_size
        with patch.object(report, "MAX_BYTES", size - 1), patch.object(report.json, "loads", side_effect=AssertionError("parse")):
            self.assertEqual(self.run_main("--threshold", "1")[:2], (2, ""))
        with patch.object(report, "MAX_BYTES", size):
            self.assertEqual(len(report.read_records(self.path)), 1)
        with patch.object(report, "MAX_LINE_BYTES", size - 1), patch.object(report.json, "loads", side_effect=AssertionError("parse")):
            self.assertEqual(self.run_main("--threshold", "1")[:2], (2, ""))
        with patch.object(report, "MAX_LINE_BYTES", size):
            self.assertEqual(len(report.read_records(self.path)), 1)
        self.save([case(), case("b")])
        loads = report.json.loads
        with patch.object(report, "MAX_RECORDS", 1), patch.object(report.json, "loads", wraps=loads) as parse:
            self.assertEqual(self.run_main("--threshold", "1")[:2], (2, ""))
            self.assertEqual(parse.call_count, 1)
        with patch.object(report, "MAX_RECORDS", 2):
            self.assertEqual(len(report.read_records(self.path)), 2)
        self.save([case(), case("b", question="b")])
        with patch.object(report, "MAX_QUESTIONS", 1):
            self.assertEqual(self.run_main("--threshold", "1")[:2], (2, ""))

    def test_late_failure_has_no_partial_stdout(self):
        self.save([case()])
        with self.path.open("ab") as f:
            f.write(b"bad json\n")
        self.assertEqual(self.run_main("--threshold", "800000")[:2], (2, ""))

    def test_nonregular_missing_files_refused_without_blocking(self):
        code, out, _ = self.run_main("--threshold", "0")
        self.assertEqual((code, out), (2, ""))
        os.mkfifo(self.path)
        self.assertEqual(self.run_main("--threshold", "0")[:2], (2, ""))

    def test_inputs_immutable_and_no_network_or_subprocess(self):
        records = [case(), case("u", label=None)]
        self.save(records)
        original = self.path.read_bytes()
        before = hashlib.sha256(original).hexdigest()
        validated = report.read_records(self.path)
        snapshot = copy.deepcopy(validated)
        thresholds = [900000, 800000]
        with contextlib.ExitStack() as stack:
            for owner, name in ((socket, "socket"), (socket, "create_connection"),
                                (subprocess, "Popen"), (subprocess, "run"), (os, "system")):
                stack.enter_context(patch.object(owner, name, side_effect=AssertionError(name)))
            result = report.build_report(validated, thresholds)
            report.render_json(result)
            report.render_text(result)
            for fmt in ("json", "text"):
                self.assertEqual(self.run_main("--threshold", "800000", "--format", fmt)[0], 0)
        self.assertEqual(validated, snapshot)
        self.assertEqual(thresholds, [900000, 800000])
        self.assertEqual(hashlib.sha256(self.path.read_bytes()).hexdigest(), before)
        self.assertEqual(list(Path(self.tmp.name).iterdir()), [self.path])

    def test_real_cli_success_and_refusal_exit_status(self):
        self.save([case()])
        command = [sys.executable, "-B", str(Path(__file__).with_name("report.py")), "--input", str(self.path)]
        result = subprocess.run(command + ["--threshold", "800000"], capture_output=True, timeout=5)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["questions"][0]["thresholds"][0]["call_count"], 1)
        for args in ([], ["--threshold", "NaN"], ["--threshold", "1", "--format", "bad"],
                     ["--threshold", "1", "--unknown"]):
            result = subprocess.run(command + args, capture_output=True, timeout=5)
            self.assertEqual((result.returncode, result.stdout), (2, b""))


if __name__ == "__main__":
    unittest.main()
