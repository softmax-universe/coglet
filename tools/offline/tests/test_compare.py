"""Subprocess acceptance for paired, read-only comparison of supplied policies."""

import hashlib
import io
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from tools.offline import compare
from tools.offline import replay
from tools.offline.tests.test_replay import boundary, request
from tools.offline.tests import command, jsonl, run_file

CLI = command('replay', '--compare')

HERE = Path(__file__).resolve().parent


class ComparisonTests(unittest.TestCase):
    def invoke(self, values=None, raw=None, policies=(90, 80)):
        data = jsonl(values) if raw is None else raw
        return run_file(self, CLI, data, "--ceiling-a", str(policies[0]), "--ceiling-b", str(policies[1]))

    def success(self, values=None, raw=None, policies=(90, 80)):
        result = self.invoke(values, raw, policies)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertEqual(len(result.stdout.splitlines()), 1)
        return json.loads(result.stdout)

    def invalid(self, values=None, raw=None, policies=(90, 80)):
        result = self.invoke(values, raw, policies)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(result.stdout, b"")
        return result

    def test_documented_comparison_leaves_cold_package_unchanged(self):
        with tempfile.TemporaryDirectory() as tmp:
            package = Path(tmp) / "tools/offline"
            shutil.copytree(HERE.parent, package, ignore=shutil.ignore_patterns("__pycache__", "*.pyc"))
            before = set(package.rglob("*"))
            example = next(line for line in (package / "replay.md").read_text().splitlines()
                           if " replay --compare tools/offline/synthetic.jsonl " in line)
            # Ignore inherited Python settings that could hide a missing -B.
            result = subprocess.run([sys.executable, *example.split()[1:]], cwd=tmp,
                                    env={}, capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("paired", json.loads(result.stdout))
            self.assertEqual(set(package.rglob("*")), before)

    def test_equal_policies_and_fixture_totals(self):
        report = self.success(raw=(HERE.parent / "synthetic.jsonl").read_bytes(), policies=(90, 90))
        self.assertEqual(report["policies"]["a"], report["policies"]["b"])
        policy = report["policies"]["a"]
        self.assertEqual(policy["original_input_tokens"], 330)
        self.assertEqual(policy["selected_input_tokens"], 230)
        self.assertEqual(policy["decisions"], dict(preserve=2, swap=2, blocked_unknown=0))
        self.assertEqual(report["paired"]["b_minus_a_input_tokens"], 0)
        self.assertEqual(report["paired"]["known_both_requests"], 4)

    def test_exact_expiry_and_ceiling_and_strict_candidate(self):
        report = self.success([request(time=19), request(time=20),
                               request(time=21, context_tokens=90)])
        self.assertEqual(report["policies"]["a"]["decisions"],
                         dict(preserve=1, swap=2, blocked_unknown=0))
        self.assertEqual(report["policies"]["b"]["decisions"],
                         dict(preserve=0, swap=3, blocked_unknown=0))
        self.assertEqual(report["paired"]["b_minus_a_input_tokens"], -50)
        report = self.success([request(context_tokens=100, prefix_tokens=20)])
        self.assertEqual(report["paired"]["known_both_requests"], 0)
        self.assertIsNone(report["paired"]["b_minus_a_input_tokens"])

    def test_run_boundary_prohibits_swap(self):
        report = self.success([boundary("run_start", 0, 1), request(run=1, time=20),
                               request(run=1, time=21, context_tokens=90),
                               boundary("run_end", 22, 1), request(time=22)])
        self.assertEqual(report["policies"]["a"]["decisions"],
                         dict(preserve=1, swap=1, blocked_unknown=1))
        self.assertEqual(report["policies"]["b"]["decisions"],
                         dict(preserve=0, swap=1, blocked_unknown=2))
        self.assertEqual(report["paired"]["known_both_requests"], 1)
        self.assertEqual(report["paired"]["excluded_unknown_requests"], 2)
        self.assertEqual(report["paired"]["b_minus_a_input_tokens"], 0)

    def test_asymmetric_unknown_is_excluded_not_zero(self):
        values = [request(summary=None), request(time=20)]
        report = self.success(values)
        a, b = (report["policies"][name] for name in ("a", "b"))
        self.assertEqual(a["selected_input_tokens"], 110)
        self.assertIsNone(b["selected_input_tokens"])
        self.assertEqual(b["known_selected_input_tokens"], 30)
        self.assertEqual(b["comparable_original_input_tokens"], 80)
        self.assertEqual(report["paired"], dict(
            known_both_requests=1, excluded_unknown_requests=1,
            a_selected_input_tokens=30, b_selected_input_tokens=30, b_minus_a_input_tokens=0))
        reversed_report = self.success(values, policies=(80, 90))
        self.assertEqual(reversed_report["policies"]["a"], b)
        self.assertEqual(reversed_report["policies"]["b"], a)

    def test_entire_tail_and_unfinished_run_validate_before_output(self):
        prefix = (json.dumps(request()) + "\n").encode()
        for tail in (b'{oops}\n', b'\n', b'[]\n', b'{"x":NaN}\n',
                     b'{"x":1,"x":2}\n', b' ' * 8193,
                     json.dumps(boundary("run_start", 20, 1)).encode()):
            with self.subTest(tail=tail[:40]):
                self.invalid(raw=prefix + tail)
        self.invalid([request(), request(time=9)])
        self.invalid(raw=b"")

    def test_summary_provenance_validates_even_when_unused(self):
        item = request()
        item["summary"]["source_prefix_id"] = "stale"
        item["summary"]["ready_at"] = 999
        self.invalid([item], policies=(100, 100))

    def test_comparison_and_single_policy_flags_cannot_mix(self):
        trace = str(HERE.parent / "synthetic.jsonl")
        ceilings = ["--ceiling-a", "90", "--ceiling-b", "80"]
        for flags in (ceilings, ["--compare", *ceilings, "--ceiling-percent", "90"]):
            with self.subTest(flags=flags):
                result = subprocess.run(command("replay", trace, *flags), capture_output=True, timeout=10)
                self.assertEqual((result.returncode, result.stdout), (2, b""))

    def test_both_policies_validate_before_reading(self):
        for policies in ((0, 90), (90, 101), (True, 90), (90, 1.5)):
            with self.subTest(policies=policies):
                self.invalid([request()], policies=policies)
                with patch.object(compare, "records", side_effect=AssertionError("read")):
                    with self.assertRaises(replay.InvalidTrace):
                        compare.compare("unused", *policies)
        for flags in ([], ["--ceiling-a", "90"], ["--ceiling-b", "90"]):
            result = subprocess.run([*CLI, "unused", *flags],
                                    capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 2)
            self.assertEqual(result.stdout, b"")

    def test_overflow_and_bounded_inputs_fail_without_report(self):
        self.invalid([request(context_tokens=1_000_000_001)])
        self.invalid([request(time=2**53)])
        self.invalid(raw=b'{"x":' + b'9' * 2000 + b'}')
        self.invalid([request()] * 10001)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "large.jsonl"
            with path.open("wb") as output:
                output.truncate(replay.MAX_FILE_BYTES + 1)
            with self.assertRaises(replay.InvalidTrace):
                compare.compare(path, 90, 80)
        # Valid aggregate totals can exceed 32 bits without wrapping.
        report = self.success([request(prefix_tokens=0, context_tokens=900_000_000,
                                       window_tokens=1_000_000_000, summary=None)] * 10,
                              policies=(100, 100))
        self.assertEqual(report["policies"]["a"]["selected_input_tokens"], 9_000_000_000)

    def test_hash_determinism_and_independent_requests(self):
        raw = (HERE.parent / "synthetic.jsonl").read_bytes()
        first, second = self.invoke(raw=raw), self.invoke(raw=raw)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(first.stdout, second.stdout)
        report = json.loads(first.stdout)
        self.assertEqual(report["input_sha256"], hashlib.sha256(raw).hexdigest())
        altered = self.success(raw=raw.replace(b'"event":', b'"event": '))
        self.assertNotEqual(report["input_sha256"], altered["input_sha256"])
        self.assertEqual(report["policies"], altered["policies"])
        self.assertEqual(report["assumptions"]["provider_calls"], 0)
        report = self.success([request(time=20), request(time=21)], policies=(90, 90))
        self.assertEqual(report["policies"]["a"]["selected_input_tokens"], 60)
        self.assertEqual(report["policies"]["a"]["decisions"]["swap"], 2)

    def test_comparison_totals_match_existing_replay(self):
        path = HERE.parent / "synthetic.jsonl"
        report = compare.compare(path, 90, 80)
        for name, ceiling in (("a", 90), ("b", 80)):
            output = io.StringIO()
            replay.replay(path, ceiling, output)
            total = json.loads(output.getvalue().splitlines()[-1])
            for key in ("requests", "original_input_tokens", "selected_input_tokens",
                        "known_selected_input_tokens", "comparable_original_input_tokens"):
                self.assertEqual(report["policies"][name][key], total[key])
