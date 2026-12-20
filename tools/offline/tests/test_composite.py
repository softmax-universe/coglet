import copy
import io
import itertools
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from tools.offline import composite as report
from tools.offline.tests import command

CLI = command('decision', 'composite')


def config(w1=3, w2=1, orientation="higher"):
    return {"questions": {
        "quality": {"kind": "score", "weight": w1, "orientation": orientation},
        "fit": {"kind": "noul", "weight": w2, "orientation": "higher"}}}


def record(candidate="A", quality=800000, fit=200000, case="one"):
    return {"case_id": case, "candidate_id": candidate,
            "answers": {"quality": quality, "fit": fit}}


def rows(cfg, records):
    return report.evaluate(cfg, records)["cases"][0]["candidates"]


class CompositeTests(unittest.TestCase):
    def test_known_three_to_one_score_noul(self):
        result = rows(config(), [record(), record("B", 600000, 900000)])
        self.assertEqual([r["candidate_id"] for r in result], ["B", "A"])
        self.assertEqual([r["rounded_millionths"] for r in result], [675000, 650000])
        self.assertEqual([r["weighted_total"] for r in result], [2700000, 2600000])

    def test_lower_orientation_inversion_and_endpoints(self):
        result = rows(config(1, 0, "lower"), [record("low", 0), record("high", 1000000)])
        self.assertEqual([(r["candidate_id"], r["rounded_millionths"]) for r in result],
                         [("low", 1000000), ("high", 0)])
        self.assertEqual(rows(config(1, 0), [record("end", 1000000)])[0]["rounded_millionths"],
                         1000000)
        self.assertEqual(rows(config(1, 0, "lower"), [record()])[0]["rounded_millionths"],
                         200000)

    def test_unrounded_ranking_not_display_or_lexical_order(self):
        result = rows(config(1, 3), [record("A", 0, 0), record("Z", 1, 0)])
        self.assertEqual([r["rounded_millionths"] for r in result], [0, 0])
        self.assertEqual([r["rank"] for r in result], [1, 2])
        self.assertEqual([r["candidate_id"] for r in result], ["Z", "A"])

    def test_exact_ties_keep_equal_competition_rank(self):
        result = rows(config(1, 1), [record("Z", 1, 0), record("A", 0, 1), record("C", 0, 0)])
        self.assertEqual([r["rank"] for r in result], [1, 1, 3])
        self.assertEqual([r["candidate_id"] for r in result], ["A", "Z", "C"])
        self.assertEqual(set(result[0]), {"candidate_id", "rank", "weighted_total", "rounded_millionths"})

    def test_half_up_rounding_is_integer_only(self):
        self.assertEqual(rows(config(1, 1), [record("A", 1, 0)])[0]["rounded_millionths"], 1)
        self.assertEqual(rows(config(1000000, 999999), [record("A", 1000000, 1000000)])[0]
                         ["weighted_total"], 1999999000000)

    def test_deterministic_case_isolation_and_input_immutability(self):
        records = [record("B"), record("A"), record("A", 0, 0, "two")]
        cfg = config()
        before = copy.deepcopy((cfg, records))
        expected = report.evaluate(cfg, records)
        for order in itertools.permutations(records):
            self.assertEqual(report.evaluate(cfg, list(order)), expected)
        cfg_reversed = {"questions": dict(reversed(list(cfg["questions"].items())))}
        self.assertEqual(report.evaluate(cfg_reversed, records), expected)
        self.assertEqual((cfg, records), before)
        self.assertEqual([r["rank"] for r in expected["cases"][1]["candidates"]], [1])

    def test_config_strict_fields_types_and_positive_weight(self):
        invalid = [None, [], {}, {"questions": []}, {"questions": {}},
                   {**config(), "extra": 1}, config(0, 0)]
        for field, values in {
            "kind": [None, [], "choice", True],
            "orientation": [None, [], "up", True],
            "weight": [-1, 1000001, True, 0.5, "3", None, []],
        }.items():
            for value in values:
                cfg = config()
                cfg["questions"]["quality"][field] = value
                invalid.append(cfg)
        for change in ({"extra": 1}, {}):
            cfg = config()
            cfg["questions"]["quality"] = change
            invalid.append(cfg)
        for cfg in invalid:
            with self.subTest(cfg=cfg), self.assertRaises(report.InputError):
                report.evaluate(cfg, [record()])

    def test_exact_question_set_even_zero_weight(self):
        for answers in ({"quality": 1}, {"quality": 1, "fit": 2, "extra": 3}, [], None):
            r = record()
            r["answers"] = answers
            with self.subTest(answers=answers), self.assertRaises(report.InputError):
                report.evaluate(config(1, 0), [r])
        for value in (-1, 1000001, True, False, 0.0, "1", None, {}, []):
            with self.subTest(value=value), self.assertRaises(report.InputError):
                report.evaluate(config(1, 0), [record(fit=value)])

    def test_identity_grammar_and_record_shape(self):
        for value in (None, [], "", " ", "a b", "a\n", "é", "\ud800", "x" * 129):
            for field in ("case_id", "candidate_id"):
                r = record()
                r[field] = value
                with self.subTest(value=value, field=field), self.assertRaises(report.InputError):
                    report.evaluate(config(), [r])
            cfg = config()
            cfg["questions"][value if isinstance(value, str) else "bad name"] = cfg["questions"].pop("quality")
            with self.assertRaises(report.InputError):
                report.validate_config(cfg)
        for r in ([], None, {}, {**record(), "extra": 1}):
            with self.assertRaises(report.InputError):
                report.evaluate(config(), [r])
        r = record(case="a" * 128, candidate="_.:-09AZaz")
        report.evaluate(config(), [r])

    def test_duplicate_candidate_refuses_whole_report(self):
        with self.assertRaises(report.InputError):
            report.evaluate(config(), [record(), record()])

    def test_duplicate_json_keys_at_every_level(self):
        for raw in (b'{"questions":{},"questions":{}}',
                    b'{"questions":{"q":{},"q":{}}}',
                    b'{"questions":{"q":{"weight":1,"weight":2}}}'):
            with self.assertRaises(report.InputError):
                report.load_config(io.BytesIO(raw))
        for raw in (b'{"case_id":"a","case_id":"b"}',
                    b'{"answers":{"x":1,"x":2}}'):
            with self.assertRaises(report.InputError):
                report.load_records(io.BytesIO(raw))

    def test_jsonl_utf8_floats_nonfinite_blank_and_depth_refusals(self):
        for raw in (b"", b"\n", b"{}\n\n", b"\xff", b"{", b"1.0", b"1e999", b"NaN",
                    b"[" * 2000 + b"]" * 2000, b"9" * 10000):
            with self.subTest(raw=raw[:20]), self.assertRaises(report.InputError):
                report.load_records(io.BytesIO(raw))
        data = json.dumps(record()).encode()
        self.assertEqual(report.load_records(io.BytesIO(data)), [record()])
        self.assertEqual(report.load_records(io.BytesIO(data + b"\n")), [record()])

    def test_real_byte_and_count_bounds(self):
        for loader, limit in ((report.load_config, report.MAX_CONFIG_BYTES),
                              (report.load_records, report.MAX_INPUT_BYTES)):
            with self.assertRaises(report.InputError):
                loader(io.BytesIO(b" " * (limit + 1)))
        with self.assertRaises(report.InputError):
            report.load_records(io.BytesIO(b"{}\n" * (report.MAX_RECORDS + 1)))
        with self.assertRaises(report.InputError):
            report.evaluate(config(), [record()] * (report.MAX_RECORDS + 1))
        cfg = {"questions": {f"q{i}": {"kind": "noul", "weight": 1, "orientation": "higher"}
                              for i in range(report.MAX_QUESTIONS)}}
        report.validate_config(cfg)
        cfg["questions"]["overflow"] = cfg["questions"]["q0"]
        with self.assertRaises(report.InputError):
            report.validate_config(cfg)
        for constant, records in (("MAX_CASES", [record(case="a"), record(case="b")]),
                                  ("MAX_CANDIDATES", [record("a"), record("b")])):
            with patch.object(report, constant, 1):
                report.evaluate(config(), records[:1])
                with self.assertRaises(report.InputError):
                    report.evaluate(config(), records)

    def test_cli_offline_immutable_deterministic_and_no_partial_output(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cfg, data = root / "config.json", root / "records.jsonl"
            cfg.write_text(json.dumps(config()), encoding="utf-8")
            data.write_text(json.dumps(record()) + "\n", encoding="utf-8")
            # Abort network attempts, including attempts caught by application code.
            (root / "sitecustomize.py").write_text(
                "import sys, os\ndef audit(event, args):\n"
                "    if event.startswith('socket.') or event in ('subprocess.Popen', 'os.system'):\n"
                "        os._exit(99)\nsys.addaudithook(audit)\n", encoding="utf-8")
            env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1", "PYTHONPATH": str(root)}
            command = [*CLI,
                       str(data), "--config", str(cfg)]
            before = {p.name: p.read_bytes() for p in root.iterdir()}
            first = subprocess.run(command, capture_output=True, env=env)
            second = subprocess.run(command, capture_output=True, env=env)
            self.assertEqual(first.returncode, 0, first.stderr)
            self.assertEqual(first.stdout, second.stdout)
            self.assertEqual(json.loads(first.stdout), report.evaluate(config(), [record()]))
            stdin = subprocess.run(CLI + ["-", "--config", str(cfg)],
                                   input=data.read_bytes(), capture_output=True, env=env)
            self.assertEqual(stdin.stdout, first.stdout)
            invalid = subprocess.run(CLI + ["-", "--config", str(cfg)],
                                     input=data.read_bytes() + b"{}", capture_output=True, env=env)
            self.assertEqual(invalid.returncode, 2)
            self.assertEqual(invalid.stdout, b"")
            self.assertIn(b"decision-composite:", invalid.stderr)
            self.assertEqual({p.name: p.read_bytes() for p in root.iterdir()}, before)


if __name__ == "__main__":
    unittest.main()
