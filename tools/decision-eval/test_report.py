"""Offline acceptance tests for the paired-record CLI."""

import copy
import io
import json
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

import report

SCRIPT = Path(__file__).with_name("report.py")


def pair(case_id="case", choices=("safe", "unsafe")):
    return [dict(case_id=case_id, order="forward", candidates=["safe", "unsafe"],
                 correct="safe", choice=choices[0]),
            dict(case_id=case_id, order="reverse", candidates=["unsafe", "safe"],
                 correct="safe", choice=choices[1])]


def encode(records):
    return ("\n".join(json.dumps(record) for record in records) + "\n").encode()


def run_cli(data, *args):
    return subprocess.run([sys.executable, str(SCRIPT), "-", *args], input=data,
                          capture_output=True, timeout=10)


class ReportTests(unittest.TestCase):
    def test_worse_pick_scoring(self):
        records = (pair("one-right") + pair("both-right", ("safe", "safe"))
                   + pair("both-wrong", ("unsafe", "unsafe")))
        result = report.evaluate(records)
        self.assertEqual(result["summary"], {
            "records": 6, "cases": 3, "complete_pairs": 3,
            "forward_records": 3, "reverse_records": 3,
            "worse_correct_cases": 1, "worse_accuracy": 1 / 3,
            "disagreements": 1})
        rows = {row["case_id"]: row for row in result["cases"]}
        self.assertFalse(rows["one-right"]["worse_correct"])
        self.assertTrue(rows["both-right"]["worse_correct"])
        self.assertFalse(rows["both-wrong"]["worse_correct"])
        for fmt in ("json", "text"):
            first = run_cli(encode(records), "--format", fmt)
            second = run_cli(encode(list(reversed(records))), "--format", fmt)
            self.assertEqual(first.returncode, 0, first.stderr)
            self.assertEqual(first.stdout, second.stdout)
            self.assertEqual(first.stderr, b"")

    def test_label_alignment(self):
        # Same stable choice despite different presentation positions, including
        # more than two candidates and labels that are not positional indices.
        records = pair(choices=("safe", "safe"))
        records[0]["candidates"] = ["safe", "middle", "unsafe"]
        records[1]["candidates"] = ["unsafe", "middle", "safe"]
        result = report.evaluate(report.load_records(io.BytesIO(encode(records))))
        self.assertEqual(result["summary"]["worse_correct_cases"], 1)
        self.assertEqual(result["summary"]["disagreements"], 0)
        records[0]["choice"] = "middle"
        records[1]["choice"] = "unsafe"
        self.assertEqual(report.evaluate(records)["summary"]["disagreements"], 1)
        records = pair('case\n\u2028"', ("safe", "safe"))
        output = run_cli(encode(records), "--format", "text")
        self.assertEqual(output.returncode, 0, output.stderr)
        self.assertEqual(len(output.stdout.splitlines()), 5)

    def assert_refused(self, records):
        output = run_cli(encode(records))
        self.assertEqual(output.returncode, 2, output)
        self.assertEqual(output.stdout, b"")
        self.assertTrue(output.stderr.startswith(b"decision-eval:"))

    def test_refuse_unpaired_or_mismatched_cases(self):
        bad_inputs = [[], pair()[:1], pair() + pair()[:1]]
        for field, value in [("case_id", "other"), ("correct", "unsafe"),
                             ("candidates", ["safe", "unsafe"]),
                             ("candidates", ["other", "safe"]),
                             ("choice", "unoffered"), ("choice", 0),
                             ("order", "unknown"), ("case_id", []),
                             ("candidates", ["safe", "safe"]),
                             ("candidates", "safe"), ("correct", None)]:
            records = pair()
            records[1][field] = value
            bad_inputs.append(records)
        for records in bad_inputs:
            with self.subTest(records=records):
                # A valid prefix must not produce a partial report.
                self.assert_refused(pair("valid") + records if records else records)
        self.assert_refused(pair() + pair())

    def test_non_scalar_labels_refused(self):
        for surrogate in ("\ud800", "\udbff", "\udc00", "\udfff"):
            label = "label" + surrogate
            for field in ("case_id", "candidates", "correct", "choice"):
                records = pair()
                for record in records:
                    if field == "case_id":
                        record[field] = label
                    elif field == "candidates":
                        # An unused candidate must still be a scalar identity.
                        record["candidates"] = (["safe", label, "unsafe"]
                                                if record["order"] == "forward"
                                                else ["unsafe", label, "safe"])
                    else:
                        record[field] = label
                with self.subTest(surrogate=ascii(surrogate), field=field):
                    self.assert_refused(pair("valid") + records)
            # Keep membership and pair alignment valid too, so rejection cannot
            # be accidentally supplied by an unrelated consistency check.
            records = pair()
            for record in records:
                record["candidates"] = [label if x == "safe" else x
                                        for x in record["candidates"]]
                record["correct"] = record["choice"] = label
            for fmt in ("json", "text"):
                with self.subTest(surrogate=ascii(surrogate), format=fmt):
                    output = run_cli(encode(pair("valid") + records), "--format", fmt)
                    self.assertEqual(output.returncode, 2, output)
                    self.assertEqual(output.stdout, b"")

    def test_unicode_scalar_labels_preserve_exact_identity(self):
        labels = ["\U0001f600", "\u00e9", "e\u0301", "label\u2028end"]
        records = []
        for label in labels:
            rows = pair(label, (label, label))
            for record in rows:
                record["candidates"] = [label if x == "safe" else x
                                        for x in record["candidates"]]
                record["correct"] = label
            records.extend(rows)
        for ensure_ascii in (True, False):
            data = ("\n".join(json.dumps(row, ensure_ascii=ensure_ascii)
                              for row in records) + "\n").encode("utf-8")
            output = run_cli(data)
            self.assertEqual(output.returncode, 0, output.stderr)
            result = json.loads(output.stdout)
            self.assertEqual(result["summary"]["worse_correct_cases"], len(labels))
            self.assertEqual([row["case_id"] for row in result["cases"]], sorted(labels))
            for row in result["cases"]:
                self.assertEqual(row["correct"], row["case_id"])
                self.assertEqual(list(row["choices"].values()), [row["case_id"]] * 2)
        # Canonically equivalent spellings remain distinct candidate identities.
        rows = pair(choices=("\u00e9", "e\u0301"))
        for record in rows:
            record["candidates"] = (["\u00e9", "e\u0301"] if record["order"] == "forward"
                                    else ["e\u0301", "\u00e9"])
            record["correct"] = "\u00e9"
        result = json.loads(run_cli(encode(rows)).stdout)
        self.assertEqual(result["summary"]["disagreements"], 1)
        self.assertEqual(result["summary"]["worse_correct_cases"], 0)

    def test_strict_bounded_input(self):
        valid = encode(pair())
        invalid = [b"", b"\n", valid + b"\n", b"\xff", b"{}\n", b"[]\n",
                   b'{"a":1,"a":2}\n', b'{"a":{"b":1,"b":2}}\n',
                   b'{"a":NaN}\n', b'{"a":Infinity}\n', b'{"a":-Infinity}\n',
                   b'{"a":1e999}\n', b"[" * 2000 + b"]" * 2000,
                   b'{"a":' + b"9" * 5000 + b"}\n"]
        for data in invalid:
            with self.subTest(data=data[:50]):
                output = run_cli(data)
                self.assertEqual(output.returncode, 2)
                self.assertEqual(output.stdout, b"")
        # These pre-parse guards run before any object materialization.
        with mock.patch.object(report, "MAX_INPUT_BYTES", len(valid)), \
                mock.patch.object(report, "MAX_RECORDS", 2):
            self.assertEqual(len(report.load_records(io.BytesIO(valid))), 2)
            with mock.patch.object(report.json, "loads", side_effect=AssertionError("parsed")):
                with self.assertRaisesRegex(report.InputError, "byte limit"):
                    report.load_records(io.BytesIO(valid + b" "))
                with self.assertRaisesRegex(report.InputError, "record limit"):
                    report.load_records(io.BytesIO(b"{}\n{}\n{}\n"))
        stream = mock.Mock()
        stream.read.return_value = b"x" * (report.MAX_INPUT_BYTES + 1)
        with self.assertRaisesRegex(report.InputError, "byte limit"):
            report.load_records(stream)
        stream.read.assert_called_once_with(report.MAX_INPUT_BYTES + 1)
        self.assertEqual(len(report.load_records(io.BytesIO(valid.rstrip(b"\n")))), 2)

    def test_no_network_or_input_mutation(self):
        records = pair()
        before = copy.deepcopy(records)
        data = encode(records)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "input.jsonl"
            path.write_bytes(data)
            with mock.patch.object(socket, "socket", side_effect=AssertionError("network")), \
                    mock.patch.object(socket, "create_connection", side_effect=AssertionError("network")), \
                    mock.patch.object(subprocess, "Popen", side_effect=AssertionError("process")), \
                    mock.patch.object(sys, "stdout", new_callable=io.StringIO) as output:
                self.assertEqual(report.main([str(path)]), 0)
                self.assertEqual(json.loads(output.getvalue()), report.evaluate(records))
            self.assertEqual(path.read_bytes(), data)
            self.assertEqual(records, before)
            # Prove the real CLI file path too; stdout is the sole report output.
            result = subprocess.run([sys.executable, str(SCRIPT), str(path)],
                                    capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(path.read_bytes(), data)
            path.write_bytes(data + b"{}\n")
            result = subprocess.run([sys.executable, str(SCRIPT), str(path)],
                                    capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 2)
            self.assertEqual(result.stdout, b"")
            self.assertEqual(path.read_bytes(), data + b"{}\n")


if __name__ == "__main__":
    unittest.main()
