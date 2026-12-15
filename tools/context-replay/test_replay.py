"""Black-box subprocess acceptance for the offline CLI (synthetic inputs)."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
CLI = HERE / "replay.py"


def request(**changes):
    value = dict(event="request", time=10, run=None, prefix_id="p1", prefix_tokens=60,
                 context_tokens=80, window_tokens=100, cache_expires_at=20,
                 summary=dict(id="s1", source_prefix_id="p1", tokens=10, ready_at=5))
    value.update(changes)
    return value


def boundary(event, time, run):
    return dict(event=event, time=time, run=run)


class CLITests(unittest.TestCase):
    def invoke(self, values=None, raw=None, options=()):
        if raw is None:
            raw = ("".join(json.dumps(x) + "\n" for x in values)).encode()
        with tempfile.TemporaryDirectory() as tmp:
            trace = Path(tmp) / "adversarial.jsonl"
            trace.write_bytes(raw)
            before = hashlib.sha256(raw).hexdigest()
            result = subprocess.run([sys.executable, str(CLI), str(trace), *options],
                                    capture_output=True, timeout=10)
            self.assertEqual(hashlib.sha256(trace.read_bytes()).hexdigest(), before)
        return result

    def success(self, values, options=()):
        result = self.invoke(values, options=options)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return [json.loads(line) for line in result.stdout.splitlines()]

    def invalid(self, values=None, raw=None, options=()):
        result = self.invoke(values, raw, options)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertNotIn(b'"event":"aggregate"', result.stdout)
        self.assertIn(b"context-replay:", result.stderr)
        return result

    def test_warm_expired_and_exact_ceiling(self):
        steps = self.success([request(), request(time=20), request(time=21, context_tokens=90)])
        self.assertEqual([s["decision"] for s in steps[:-1]], ["preserve", "compact", "compact"])
        self.assertEqual([s["selected_input_tokens"] for s in steps[:-1]], [80, 30, 40])
        self.assertEqual(steps[-1]["original_input_tokens"], 250)
        self.assertEqual(steps[-1]["selected_input_tokens"], 150)
        self.assertEqual(steps[-1]["warm_prefix_preservations"], 1)
        warm_ceiling = self.success([request(context_tokens=90)])[0]
        self.assertEqual(warm_ceiling["reason"], "hard_ceiling")

    def test_missing_unready_and_nonreducing_summary(self):
        for summary in (None, dict(id="s1", source_prefix_id="p1", tokens=10, ready_at=50),
                        dict(id="s1", source_prefix_id="p1", tokens=60, ready_at=0)):
            with self.subTest(summary=summary):
                steps = self.success([request(time=30, summary=summary),
                                      request(time=31, context_tokens=90, summary=summary)])
                self.assertEqual(steps[0]["decision"], "preserve")
                self.assertEqual(steps[1]["decision"], "blocked_unknown")
                self.assertIsNone(steps[-1]["selected_input_tokens"])
                self.assertEqual(steps[-1]["known_selected_input_tokens"], 80)
                self.assertEqual(steps[-1]["comparable_original_input_tokens"], 80)

    def test_candidate_must_be_strictly_below_ceiling(self):
        item = request(context_tokens=100, prefix_tokens=20)
        self.assertEqual(self.success([item])[0]["decision"], "blocked_unknown")
        item["summary"]["tokens"] = 9
        self.assertEqual(self.success([item])[0]["selected_input_tokens"], 89)

    def test_custom_ceiling_integer_comparison(self):
        steps = self.success([request(context_tokens=79), request(context_tokens=80)],
                             options=("--ceiling-percent", "80"))
        self.assertEqual([s["decision"] for s in steps[:-1]], ["preserve", "compact"])
        self.assertEqual(self.invoke([request()], options=("--ceiling-percent", "101")).returncode, 2)

    def test_stale_summary_rejected_even_if_warm_or_unready(self):
        item = request()
        item["summary"]["source_prefix_id"] = "old"
        self.invalid([item])
        item["summary"]["ready_at"] = 999
        self.invalid([item])

    def test_in_flight_run_never_compacts_and_boundary_allows_next_request(self):
        steps = self.success([boundary("run_start", 0, 1), request(run=1),
                              request(run=1, time=20), request(run=1, time=21, context_tokens=90),
                              boundary("run_end", 22, 1), request(time=22)])
        self.assertEqual([s["decision"] for s in steps if s["event"] == "request"],
                         ["preserve", "preserve", "blocked_unknown", "compact"])
        self.assertEqual(steps[-1]["blocked_unknown_requests"], 1)
        self.assertIsNone(steps[-1]["selected_input_tokens"])

    def test_invalid_boundaries_and_time(self):
        sequences = [
            [boundary("run_end", 0, 1)], [boundary("run_start", 0, 2)],
            [boundary("run_start", 0, 1), boundary("run_start", 0, 1)],
            [boundary("run_start", 0, 1), boundary("run_end", 1, 2)],
            [boundary("run_start", 0, 1), boundary("run_end", 1, 1), boundary("run_start", 2, 1)],
            [boundary("run_start", 0, 1)], [request(run=1)],
            [boundary("run_start", 0, 1), request()],
            [request(), request(time=9)],
            [boundary("run_start", 10, 1), boundary("run_end", 9, 1)],
            [boundary("run_start", 0, True)],
        ]
        for values in sequences:
            with self.subTest(values=values):
                self.invalid(values)

    def test_malformed_json_and_structure(self):
        for raw in (b"", b"\n", b"{oops}\n", b"[]\n", b"null\n", b"\xff\n",
                    b'{"event":"request","event":"run_start"}\n',
                    b'{"x":NaN}\n', b'{"x":1.5}\n', b'[' * 1000 + b']' * 1000,
                    b'{"x":' + b'9' * 2000 + b'}', b'{"x":' + b'[],' * 40 + b'0}'):
            with self.subTest(raw=raw[:80]):
                self.invalid(raw=raw)

    def test_only_utf8_input_supported(self):
        text = json.dumps(request())
        for encoding in ("utf-16le", "utf-16be", "utf-32le", "utf-32be"):
            with self.subTest(encoding=encoding):
                self.invalid(raw=text.encode(encoding))

    def test_field_types_ranges_and_unknown_fields(self):
        changes = [dict(prefix_id="x" * 129), dict(prefix_id="secret\n"), dict(prefix_tokens=-1),
                   dict(prefix_tokens=True), dict(context_tokens=101), dict(window_tokens=0),
                   dict(prefix_tokens=81), dict(context_tokens=1_000_000_001),
                   dict(time=2**53), dict(time=-1), dict(cache_expires_at=False),
                   dict(summary={}), dict(extra=0), dict(event="unknown"), dict(run=False)]
        for change in changes:
            with self.subTest(change=change):
                self.invalid([request(**change)])
        for key, value in (("id", "p1"), ("tokens", -1), ("ready_at", True)):
            item = request()
            item["summary"][key] = value
            self.invalid([item])

    def test_line_file_record_and_field_bounds(self):
        self.invalid(raw=b" " * 8193)
        self.invalid(raw=b'{"x":"' + b'x' * 1000 + b'"}\n')
        # Sparse file exceeds the file cap without allocating its full contents.
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "large.jsonl"
            with path.open("wb") as file:
                file.truncate(16 * 1024 * 1024 + 1)
            result = subprocess.run([sys.executable, str(CLI), str(path)], capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 2)
            self.assertIn(b"file byte bound", result.stderr)
        self.invalid([request()] * 10001)
        self.assertEqual(self.success([request(prefix_id="x" * 128, summary=None)])[-1]["requests"], 1)

    def test_repeated_replay_byte_identical_and_fixture_totals(self):
        path = HERE / "synthetic.jsonl"
        raw = path.read_bytes()
        first = self.invoke(raw=raw)
        second = self.invoke(raw=raw)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(first.stdout, second.stdout)
        totals = json.loads(first.stdout.splitlines()[-1])
        self.assertEqual((totals["requests"], totals["original_input_tokens"],
                          totals["selected_input_tokens"], totals["warm_prefix_preservations"]),
                         (4, 330, 230, 1))
        altered = self.invoke(raw=raw.replace(b'"event":', b'"event": '))
        self.assertNotEqual(totals["replay_sha256"],
                            json.loads(altered.stdout.splitlines()[-1])["replay_sha256"])


if __name__ == "__main__":
    unittest.main()
