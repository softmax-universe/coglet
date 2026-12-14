"""Table and executable-boundary tests for the offline Box evaluator."""

import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from fractions import Fraction
from unittest.mock import patch

import report


SCRIPT = Path(__file__).with_name("report.py")
ARGS = ["--confidence-threshold-millionths", "500000",
        "--iou-threshold-millionths", "500000"]


def record(identity="case-1", box=None, confidence=500000):
    return {"record_id": identity, "width": 100, "height": 80,
            "ground_truth": [0, 0, 10, 10],
            "prediction": {"status": "predicted", "box": box or [0, 0, 10, 10],
                           "confidence_millionths": confidence}}


def encoded(records):
    return b"".join(json.dumps(row).encode() + b"\n" for row in records)


def evaluate(records, thresholds=(500000,), iou_threshold=500000):
    rows, basis = report.read_records(io.BytesIO(encoded(records)))
    return report.evaluate(rows, basis, thresholds, iou_threshold)


class GeometryTests(unittest.TestCase):
    def test_iou_table(self):
        first = [0, 0, 10, 10]
        for box, expected in [([0, 0, 10, 10], Fraction(1)),
                              ([20, 0, 30, 10], Fraction(0)),
                              ([10, 0, 20, 10], Fraction(0)),
                              ([5, 0, 15, 10], Fraction(1, 3)),
                              ([0, 0, 5, 10], Fraction(1, 2)),
                              ([2, 2, 8, 8], Fraction(9, 25))]:
            with self.subTest(box=box):
                self.assertEqual(report.iou(first, box), expected)
                self.assertEqual(report.iou(box, first), expected)

    def test_edge_equality(self):
        row = record(box=[0, 0, 5, 10])
        result = evaluate([row], (500000, 500001))
        self.assertEqual(result["routing"][0]["localization_successes"], 1)
        self.assertEqual(result["routing"][1]["selected"], 0)
        self.assertIsNone(result["routing"][1]["localization_success_among_selected"])
        self.assertEqual(evaluate([row], iou_threshold=500001)["routing"][0]
                         ["localization_successes"], 0)
        row["prediction"]["box"] = [0, 0, 100, 80]
        evaluate([row])  # right/bottom equal image bounds are legal.

    def test_large_areas_do_not_overflow(self):
        maximum = report.MAX_DIMENSION
        row = record(box=[0, 0, maximum, maximum])
        row.update(width=maximum, height=maximum, ground_truth=[0, 0, maximum, maximum])
        self.assertEqual(evaluate([row])["records"][0]["iou"],
                         {"numerator": 1, "denominator": 1})
        row["prediction"]["box"][2] -= 1
        self.assertEqual(evaluate([row])["records"][0]["iou"],
                         {"numerator": maximum - 1, "denominator": maximum})

    def test_invalid_geometry_and_numeric_bounds(self):
        for field in ("ground_truth", "prediction"):
            for box in ([0, 0, 0, 10], [0, 4, 10, 4], [5, 0, 4, 10],
                        [-1, 0, 10, 10], [0, 0, 101, 10], [0, 0, 10, 81],
                        [False, 0, 10, 10], [0, 0, 10.0, 10], [0, 0, 10], {}, None):
                row = record()
                if field == "ground_truth":
                    row[field] = box
                else:
                    row[field]["box"] = box
                with self.subTest(field=field, box=box), self.assertRaises(report.InputError):
                    evaluate([row])
        for field, values in (("width", (0, -1, True, 2**31, 1.0)),
                              ("height", (0, None, "80", 10**20))):
            for value in values:
                row = record()
                row[field] = value
                with self.subTest(field=field, value=value), self.assertRaises(report.InputError):
                    evaluate([row])
        for confidence in (-1, 1000001, True, None, "500000", 0.5):
            with self.subTest(confidence=confidence), self.assertRaises(report.InputError):
                evaluate([record(confidence=confidence)])


class ReportTests(unittest.TestCase):
    def test_abstentions_missing_and_denominators(self):
        rows = [record("yes"), record("no", [20, 0, 30, 10]),
                record("low", confidence=499999), record("abstain"), record("missing")]
        rows[3]["prediction"] = {"status": "abstained"}
        rows[4]["prediction"] = None
        result = evaluate(rows)
        self.assertEqual(result["summary"], {"records": 5, "predicted": 3,
                                             "abstained": 1, "missing": 1})
        route = result["routing"][0]
        self.assertEqual(route["selected"], 2)
        self.assertEqual(route["not_selected"], 3)
        self.assertEqual(route["coverage"], {"numerator": 2, "denominator": 5})
        self.assertEqual(route["localization_successes"], 1)
        self.assertEqual(route["localization_failures"], 1)
        self.assertEqual(route["localization_success_among_selected"],
                         {"numerator": 1, "denominator": 2})
        self.assertEqual(route["mean_iou_among_selected"], {"numerator": 1, "denominator": 2})
        by_id = {r["record_id"]: r for r in result["records"]}
        self.assertIsNone(by_id["abstain"]["iou"])
        self.assertIsNone(by_id["missing"]["iou"])

    def test_empty_selected_and_zero_threshold(self):
        row = record()
        row["prediction"] = None
        for row_prediction in (None, {"status": "abstained"}):
            row["prediction"] = row_prediction
            route = evaluate([row], (0,), 0)["routing"][0]
            self.assertEqual(route["selected"], 0)
            self.assertEqual(route["localization_successes"], 0)
            self.assertIsNone(route["localization_success_among_selected"])
            self.assertIsNone(route["mean_iou_among_selected"])
        route = evaluate([record(box=[20, 0, 30, 10], confidence=0)], (0,), 0)["routing"][0]
        self.assertEqual(route["localization_successes"], 1)  # Explicit user criterion IoU >= 0.

    def test_hash_count_basis_and_determinism(self):
        rows = [record("z"), record("a")]
        data = encoded(rows)
        parsed, basis = report.read_records(io.BytesIO(data))
        self.assertEqual(basis, {"sha256": hashlib.sha256(data).hexdigest(),
                                 "bytes": len(data), "records": 2})
        first = report.evaluate(parsed, basis, (900000, 500000, 500000), 500000)
        self.assertEqual(first, report.evaluate(parsed, basis, (500000, 900000), 500000))
        self.assertEqual([r["record_id"] for r in first["records"]], ["a", "z"])
        reordered = evaluate(list(reversed(rows)), (900000, 500000))
        self.assertNotEqual(first.pop("input"), reordered.pop("input"))
        self.assertEqual(first, reordered)  # Metrics independent of order; raw hash is not.

    def test_identity_and_exact_schema(self):
        invalid = ("", " ", "\ud800", "x\n", "x" * 129, None, 3)
        for identity in invalid:
            with self.subTest(identity=repr(identity)), self.assertRaises(report.InputError):
                evaluate([record(identity)])
        with self.assertRaises(report.InputError):
            evaluate([record(), record()])
        evaluate([record("é"), record("e\u0301")])
        for mutation in (lambda r: r.pop("record_id"), lambda r: r.pop("prediction"),
                         lambda r: r.update(extra=1), lambda r: r.update(prediction={}),
                         lambda r: r.update(prediction={"status": "missing"}),
                         lambda r: r.update(prediction={"status": "abstained", "box": None}),
                         lambda r: r["prediction"].update(extra=1)):
            row = record()
            mutation(row)
            with self.assertRaises(report.InputError):
                evaluate([row])


class ParserAndCliTests(unittest.TestCase):
    def cli(self, data, args=ARGS):
        return subprocess.run([sys.executable, str(SCRIPT), "-", *args], input=data,
                              capture_output=True, check=False, timeout=5)

    def test_strict_jsonl_and_malformed_tail_no_partial_report(self):
        valid = encoded([record()])
        invalid = [b"", b"\n", valid + b"\n", valid + b"{", b"[]\n", b"null\n",
                   b"{}\n", b"\xff\n", b"\xef\xbb\xbf" + valid,
                   valid.replace(b'"width": 100', b'"width": 100, "width": 100'),
                   valid.replace(b'"status": "predicted"',
                                 b'"status": "predicted", "status": "predicted"'),
                   valid.replace(b'500000', b'NaN'), valid.replace(b'500000', b'1e999'),
                   valid.replace(b'500000', b'Infinity'),
                   valid.replace(b'500000', b'99999999999999999999999999999999'),
                   b"[" * 1500 + b"]" * 1500]
        for data in invalid:
            with self.subTest(data=data[:30]):
                outcome = self.cli(data)
                self.assertEqual(outcome.returncode, 2, outcome.stderr)
                self.assertEqual(outcome.stdout, b"")
                self.assertNotIn(b"case-1", outcome.stderr)
        for data in (valid, valid.rstrip(b"\n"), valid.replace(b"\n", b"\r\n")):
            self.assertEqual(self.cli(data).returncode, 0)

    def test_bounded_reads_lines_and_records(self):
        data = encoded([record()])
        with patch.object(report, "MAX_BYTES", len(data)):
            report.read_records(io.BytesIO(data))
            with self.assertRaises(report.InputError):
                report.read_records(io.BytesIO(data + b" "))
        with patch.object(report, "MAX_LINE_BYTES", len(data)):
            report.read_records(io.BytesIO(data))
            with self.assertRaises(report.InputError):
                report.read_records(io.BytesIO(b" " + data))
        with patch.object(report, "MAX_RECORDS", 1):
            report.read_records(io.BytesIO(data))
            with self.assertRaises(report.InputError):
                report.read_records(io.BytesIO(encoded([record("a"), record("b")])))
        class Limited(io.BytesIO):
            def read(self, size=-1):
                self.assert_size = size
                if size != report.MAX_BYTES + 1:
                    raise AssertionError("unbounded read")
                return super().read(size)
        report.read_records(Limited(data))

    def test_thresholds_required_and_bounded(self):
        for args in ([], ARGS[:2], ARGS[2:],
                     ["--confidence-threshold-millionths", "0.5", *ARGS[2:]],
                     ["--confidence-threshold-millionths", "1000001", *ARGS[2:]],
                     ["--confidence-threshold-millionths", "-1", *ARGS[2:]],
                     ["--confidence-threshold-millionths", "NaN", *ARGS[2:]],
                     ARGS[:2] * 33 + ARGS[2:]):
            with self.subTest(args=args):
                outcome = self.cli(encoded([record()]), args)
                self.assertEqual(outcome.returncode, 2)
                self.assertEqual(outcome.stdout, b"")

    def test_cli_deterministic_and_input_unchanged(self):
        data = encoded([record()])
        first = self.cli(data)
        self.assertEqual(first.returncode, 0)
        self.assertEqual(first.stdout, self.cli(data).stdout)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "labeled.jsonl"
            path.write_bytes(data)
            outcome = subprocess.run([sys.executable, str(SCRIPT), str(path), *ARGS],
                                     capture_output=True, timeout=5)
            self.assertEqual(outcome.stdout, first.stdout)
            self.assertEqual(path.read_bytes(), data)
            self.assertEqual(list(Path(directory).iterdir()), [path])
            self.assertEqual(subprocess.run([sys.executable, str(SCRIPT), directory, *ARGS],
                                           capture_output=True, timeout=5).returncode, 2)

    def test_large_exact_mean_serializes_with_default_python_digit_guard(self):
        # Pairwise-coprime union areas make a valid aggregate exceed 4300 digits.
        from decimal import Decimal
        import math
        primes = []
        candidate = 100003
        while len(primes) < 1000:
            if all(candidate % divisor for divisor in range(2, math.isqrt(candidate) + 1)):
                primes.append(candidate)
            candidate += 1
        rows = []
        for prime in primes:
            row = record(str(prime), box=[0, 0, 1, 1], confidence=1000000)
            row.update(width=prime, height=1, ground_truth=[0, 0, prime, 1])
            rows.append(row)
        result = self.cli(encoded(rows), ["--confidence-threshold-millionths", "0",
                                          "--iou-threshold-millionths", "0"])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        parsed = json.loads(result.stdout, parse_int=lambda token: int(Decimal(token)))
        mean = parsed["routing"][0]["mean_iou_among_selected"]
        expected = sum((Fraction(1, prime) for prime in primes), Fraction()) / len(primes)
        self.assertEqual(Fraction(mean["numerator"], mean["denominator"]), expected)
        self.assertGreater(mean["denominator"].bit_length(), 14300)

    def test_no_network_or_process_calls(self):
        with patch("socket.socket", side_effect=AssertionError("network")), \
             patch("subprocess.Popen", side_effect=AssertionError("process")), \
             patch("os.system", side_effect=AssertionError("process")):
            self.assertEqual(evaluate([record()])["summary"]["predicted"], 1)


if __name__ == "__main__":
    unittest.main()
