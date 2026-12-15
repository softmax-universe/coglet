import copy
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import report


def pair(case_id="case", candidates=None, choices=None):
    candidates = candidates if candidates is not None else ["winner", "loser"]
    choices = choices if choices is not None else (candidates[0], candidates[0])
    return [dict(case_id=case_id, order=order, candidates=options,
                 expected=candidates[0], choice=choice)
            for order, options, choice in zip(
                ("original", "reversed"), (candidates, candidates[::-1]), choices)]


def encoded(rows):
    return b"".join(json.dumps(row, ensure_ascii=True).encode() + b"\n" for row in rows)


def evaluate(rows):
    return report.report(io.BytesIO(encoded(rows)))


class PairedOrderTests(unittest.TestCase):
    def assert_fraction(self, result, key, numerator, denominator):
        self.assertEqual(result[key], {"numerator": numerator, "denominator": denominator})

    def test_swapped_order_same_semantic_winner(self):
        result = evaluate(pair())
        for key in ("original_accuracy", "reversed_accuracy", "worse_order_accuracy"):
            self.assert_fraction(result, key, 1, 1)
        for key in ("disagreement_count", "position_following_count"):
            self.assert_fraction(result, key, 0, 1)

    def test_first_position_bias(self):
        result = evaluate(pair(choices=("winner", "loser")))
        self.assert_fraction(result, "original_accuracy", 1, 1)
        self.assert_fraction(result, "reversed_accuracy", 0, 1)
        self.assert_fraction(result, "worse_order_accuracy", 0, 1)
        self.assert_fraction(result, "disagreement_count", 1, 1)
        self.assert_fraction(result, "position_following_count", 1, 1)

    def test_worse_order_is_per_case_not_minimum_aggregate(self):
        rows = pair("a", choices=("winner", "loser"))
        rows += pair("b", choices=("loser", "winner"))
        result = evaluate(rows)
        self.assert_fraction(result, "original_accuracy", 1, 2)
        self.assert_fraction(result, "reversed_accuracy", 1, 2)
        self.assert_fraction(result, "worse_order_accuracy", 0, 2)

    def test_disagreement_does_not_always_follow_position(self):
        result = evaluate(pair(candidates=["a", "b", "c"], choices=("a", "b")))
        self.assert_fraction(result, "disagreement_count", 1, 1)
        self.assert_fraction(result, "position_following_count", 0, 1)

    def test_middle_semantic_winner_is_not_position_following(self):
        rows = pair(candidates=["a", "b", "c"], choices=("b", "b"))
        for row in rows:
            row["expected"] = "b"
        self.assert_fraction(evaluate(rows), "position_following_count", 0, 1)

    def test_duplicate_labels(self):
        with self.assertRaisesRegex(report.InvalidInput, "duplicate candidate"):
            evaluate(pair(candidates=["winner", "winner"]))

    def test_missing_pair(self):
        with self.assertRaisesRegex(report.InvalidInput, "missing order pair"):
            evaluate(pair()[:1])

    def test_duplicate_pair(self):
        with self.assertRaisesRegex(report.InvalidInput, "duplicate case/order"):
            evaluate(pair() + pair())

    def test_mismatched_pair(self):
        for change in ({"candidates": ["winner", "loser"]},
                       {"candidates": ["other", "winner"]},
                       {"expected": "loser"}, {"case_id": "other"}):
            rows = pair()
            rows[1].update(change)
            with self.subTest(change=change), self.assertRaises(report.InvalidInput):
                evaluate(rows)

    def test_unknown_choices_and_expected(self):
        for field in ("choice", "expected"):
            rows = pair()
            rows[0][field] = "unknown"
            with self.subTest(field=field), self.assertRaises(report.InvalidInput):
                evaluate(rows)

    def test_invalid_unicode(self):
        for text in ("\ud800", "\udfff", "a\ud800b"):
            for field in ("case_id", "expected", "choice", "candidates"):
                rows = pair()
                rows[0][field] = [text, "loser"] if field == "candidates" else text
                with self.subTest(text=repr(text), field=field):
                    with self.assertRaisesRegex(report.InvalidInput, "Unicode scalar"):
                        evaluate(rows)
        with self.assertRaises(report.InvalidInput):
            report.report(io.BytesIO(b'\xff\n'))

    def test_scalar_unicode_and_no_normalization(self):
        self.assertEqual(evaluate(pair("\U0001f600", ["é", "e\u0301"]))["case_count"], 1)

    def test_empty_input(self):
        result = report.report(io.BytesIO(b""))
        self.assertEqual(result["case_count"], 0)
        self.assertEqual(result["record_count"], 0)
        for key in result.keys() - {"case_count", "record_count"}:
            self.assert_fraction(result, key, 0, 0)

    def test_schema_and_scalar_types(self):
        for value in (None, [], {}, 7, True, ""):
            for field in ("case_id", "choice", "expected", "candidates", "order"):
                rows = pair()
                rows[0][field] = value
                with self.subTest(field=field, value=value), self.assertRaises(report.InvalidInput):
                    evaluate(rows)
        for row in (None, [], {}, dict(pair()[0], extra=1)):
            with self.subTest(row=row), self.assertRaises(report.InvalidInput):
                evaluate([row])

    def test_invalid_json_duplicate_keys_constants_and_deep_nesting(self):
        for raw in (b'\n', b'{} {}\n', b'{"a":1,"a":2}\n', b'NaN\n',
                    b'Infinity\n', b'[' * 2000 + b']' * 2000):
            with self.subTest(raw=raw[:30]), self.assertRaises(report.InvalidInput):
                report.report(io.BytesIO(raw))

    def test_identity_byte_size_boundaries(self):
        for text in ("a" * report.MAX_ID_BYTES, "é" * (report.MAX_ID_BYTES // 2)):
            self.assertEqual(evaluate(pair(text, [text, "b"]))["case_count"], 1)
        for text in ("a" * (report.MAX_ID_BYTES + 1), "é" * (report.MAX_ID_BYTES // 2 + 1)):
            with self.assertRaisesRegex(report.InvalidInput, "identity byte limit"):
                evaluate(pair(text, [text, "b"]))

    def test_candidate_size_boundaries(self):
        options = [str(i) for i in range(report.MAX_CANDIDATES)]
        self.assertEqual(evaluate(pair(candidates=options, choices=("0", "0")))["case_count"], 1)
        for options in (["a"], [], options + ["overflow"]):
            rows = pair()
            rows[0]["candidates"] = options
            with self.assertRaises(report.InvalidInput):
                evaluate(rows)

    def test_line_size_boundaries_before_json_parse(self):
        rows = pair()
        lines = [json.dumps(r).encode() for r in rows]
        raw = b"".join(line + b" " * (report.MAX_LINE_BYTES - len(line) - 1) + b"\n"
                       for line in lines)
        self.assertEqual(report.report(io.BytesIO(raw))["case_count"], 1)
        with patch.object(report.json, "loads", side_effect=AssertionError("parsed oversized line")):
            with self.assertRaisesRegex(report.InvalidInput, "line byte limit"):
                report.report(io.BytesIO(b" " * (report.MAX_LINE_BYTES + 1)))

    def test_input_size_boundaries_with_bounded_reads(self):
        raw = encoded(pair())
        with patch.object(report, "MAX_INPUT_BYTES", len(raw)):
            self.assertEqual(report.report(io.BytesIO(raw))["case_count"], 1)
        with patch.object(report, "MAX_INPUT_BYTES", len(raw) - 1):
            with self.assertRaisesRegex(report.InvalidInput, "input byte limit"):
                report.report(io.BytesIO(raw))
        class BoundedStream(io.BytesIO):
            def readline(self, size=-1):
                self_test.assertGreater(size, 0)
                self_test.assertLessEqual(size, report.MAX_LINE_BYTES + 1)
                return super().readline(size)
        self_test = self
        with self.assertRaises(report.InvalidInput):
            report.report(BoundedStream(b" " * (report.MAX_INPUT_BYTES + 1)))

    def test_record_size_boundaries_before_json_parse(self):
        with patch.object(report, "MAX_RECORDS", 2):
            self.assertEqual(evaluate(pair())["record_count"], 2)
            # Invalid JSON must not be parsed after the record budget.
            with self.assertRaisesRegex(report.InvalidInput, "record limit"):
                report.report(io.BytesIO(encoded(pair()) + b"not JSON\n"))

    def test_record_order_deterministic_and_input_not_mutated(self):
        rows = pair("a") + pair("b", choices=("loser", "winner"))
        original = copy.deepcopy(rows)
        self.assertEqual(evaluate(rows), evaluate(rows[::-1]))
        self.assertEqual(rows, original)

    def test_cli_deterministic_read_only_and_errors(self):
        script = Path(report.__file__)
        with tempfile.TemporaryDirectory() as temp:
            source = Path(temp) / "input.jsonl"
            raw = encoded(pair())
            source.write_bytes(raw)
            source.chmod(0o444)
            before = source.stat()
            command = [sys.executable, str(script), str(source)]
            first = subprocess.run(command, capture_output=True)
            second = subprocess.run(command, capture_output=True)
            self.assertEqual(first.returncode, 0, first.stderr)
            self.assertEqual(first.stdout, second.stdout)
            self.assertEqual(json.loads(first.stdout), evaluate(pair()))
            self.assertEqual(source.read_bytes(), raw)
            self.assertEqual(source.stat().st_mtime_ns, before.st_mtime_ns)
            source.chmod(0o644)
            source.write_bytes(encoded(pair()[:1]))
            failure = subprocess.run(command, capture_output=True)
            self.assertEqual(failure.returncode, 2)
            self.assertEqual(failure.stdout, b"")
            self.assertIn(b"missing order pair", failure.stderr)
            absent = subprocess.run(command + ["extra"], capture_output=True)
            self.assertNotEqual(absent.returncode, 0)


if __name__ == "__main__":
    unittest.main()
