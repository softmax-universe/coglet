"""Exercise the runnable command, not a second attention implementation."""
import copy
import io
import json
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

from tools import attention_replay as cli

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "tools/tests/fixtures/attention.jsonl"
CONFIG = json.loads(FIXTURE.read_text().splitlines()[0])


def operation(op, now=0, expect="ok", **kw):
    return dict(op=op, now=now, expect=expect, **kw)


def event(text="x", now=0, completed=True, tokens=1):
    return operation("event", now, fragment=dict(text=text, tokens=tokens), completed=completed)


def encode(rows):
    return b"".join(json.dumps(r, ensure_ascii=True, separators=(",", ":")).encode() + b"\n"
                    for r in rows)


def command(data, path="-"):
    return subprocess.run([sys.executable, "-m", "tools.attention_replay", str(path)],
                          input=data, cwd=ROOT, capture_output=True, timeout=15)


class AttentionReplayTests(unittest.TestCase):
    def run_rows(self, rows, config=None):
        result = command(encode([config or copy.deepcopy(CONFIG), *rows]))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return [json.loads(line) for line in result.stdout.splitlines()]

    def refuse(self, data):
        result = command(data)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertLess(len(result.stderr), 200)

    def test_fixture_frozen_summary_rollover_and_repeat(self):
        first = command(None, FIXTURE)
        second = command(FIXTURE.read_bytes())
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(first.stdout, second.stdout)
        rows = [json.loads(line) for line in first.stdout.splitlines()]
        self.assertEqual(rows[1]["result"]["prompt"], "old|")
        self.assertEqual(rows[3]["result"]["through"], 1)
        self.assertEqual(rows[4]["result"]["text"], "S|P|N1|new|")
        self.assertEqual(rows[5]["result"]["prompt"], "new|")
        pending = rows[8]
        self.assertEqual(pending["result"]["text"], "S|P|N1|new|later|")
        self.assertEqual(pending["rollover"]["oldest"]["generation"], 1)
        self.assertEqual(pending["rollover"]["replacement"]["through"], 2)
        for refused in rows[9:12]:
            self.assertEqual(refused["status"], "refused")
            self.assertIsNone(refused["result"])
            self.assertEqual(refused["snapshot"], pending["snapshot"])
        ack = rows[13]
        self.assertEqual([n["generation"] for n in ack["snapshot"]["notes"]], [2])
        self.assertEqual([e["seq"] for e in ack["snapshot"]["recent"]], [3])
        self.assertIsNone(ack["rollover"])
        self.assertEqual(rows[14]["result"]["text"], "S|P|N2|later|")
        self.assertEqual(rows[15]["snapshot"], rows[14]["snapshot"])
        self.assertEqual(len(rows[16]["snapshot"]["recent"]), 1)  # TTL exact edge
        self.assertEqual(rows[17]["snapshot"]["recent"], [])

    def test_capacity_each_budget_and_completed_prefix(self):
        for field, cap, raw, charge in [("recent_max", 2, "x", 1),
                                        ("recent_bytes", 4, "é", 1),
                                        ("recent_tokens", 4, "x", 2)]:
            config = copy.deepcopy(CONFIG)
            config["limits"][field] = cap
            rows = self.run_rows([event(raw, i, tokens=charge) for i in range(3)], config)
            self.assertEqual([e["seq"] for e in rows[-1]["snapshot"]["recent"]], [2, 3])
        rows = self.run_rows([event("a"), event("b", completed=False), event("c"),
                              operation("begin"), operation("complete", generation=1,
                                                            fragment=dict(text="note", tokens=1)),
                              operation("begin", expect="refused")])
        self.assertEqual(rows[3]["result"]["through"], 1)
        self.assertEqual([e["seq"] for e in rows[4]["snapshot"]["recent"]], [2, 3])

    def test_refusal_clock_and_expiration_atomicity(self):
        rows = self.run_rows([
            event("x", 1), {**event("x" * 33, 100), "expect": "refused"},
            operation("render", 0, "refused"), operation("render", 1)])
        self.assertEqual(rows[0]["snapshot"], rows[1]["snapshot"])
        self.assertEqual(rows[1]["snapshot"], rows[2]["snapshot"])
        self.assertEqual(rows[3]["result"]["text"], "S|P|x")
        self.refuse(encode([CONFIG, event("x", 1), operation("render", 0)]))
        self.refuse(encode([CONFIG, operation("render", 0, "refused")]))

    def test_strict_schema_types_ranges_and_null(self):
        invalid = [None, [], {}, {**CONFIG, "unknown": 1},
                   {**CONFIG, "provenance": ""}, {**CONFIG, "system": None}]
        for value in invalid:
            self.refuse(encode([value]))
        for field in CONFIG["limits"]:
            for bad in (None, True, 0, -1, 1.5, "1", 1 << 64):
                config = copy.deepcopy(CONFIG)
                config["limits"][field] = bad
                self.refuse(encode([config]))
        for row in [operation("unknown"), {**event(), "extra": None},
                    {**event(), "completed": 1}, {**event(), "now": True},
                    {**event(), "now": -1}, {**event(), "now": 1 << 64},
                    {**event(), "expect": None}, {**event(), "fragment": {"text": "x", "tokens": True}},
                    {**event(), "fragment": {"text": "\ud800", "tokens": 1}},
                    operation("complete", generation=0, fragment=dict(text="n", tokens=1)),
                    operation("acknowledge", oldest_generation=1, replacement_generation=2,
                              persisted=True, first=1, through=2)]:
            self.refuse(encode([CONFIG, event(), row]))
        config = {**CONFIG, "provenance": None}
        rows = self.run_rows([event(now=cli.U64), operation("render", cli.U64)], config)
        self.assertIsNone(rows[0]["provenance"])

    def test_malformed_duplicate_truncated_utf8_and_numbers(self):
        prefix = encode([CONFIG, event()])
        for tail in (b'{"op":"render","op":"render"}\n', b'{"x":{"a":1,"a":2}}\n',
                     b'{', b'{}', b'\xff\n', b'\n', b'[]\n', b'NaN\n', b'1e100\n',
                     b'1' * 100 + b'\n', b'[' * 1500 + b'0' + b']' * 1500 + b'\n'):
            self.refuse(prefix + tail)
        self.refuse(b"")

    def test_line_row_and_file_byte_boundaries(self):
        config = encode([CONFIG])
        render = encode([operation("render")])
        exact = config + render * (cli.MAX_ROWS - 1)
        self.assertEqual(command(exact).returncode, 0)
        self.refuse(exact + render)
        padded = config[:-1] + b" " * (cli.MAX_LINE_BYTES - len(config)) + b"\n"
        self.assertEqual(command(padded + render).returncode, 0)
        self.refuse(padded[:-1] + b" \n" + render)
        # Exactly 1MiB, each line exactly 64KiB, all valid rows.
        def pad(raw):
            return raw[:-1] + b" " * (cli.MAX_LINE_BYTES - len(raw)) + b"\n"
        data = pad(config) + pad(render) * 15
        self.assertEqual(len(data), cli.MAX_INPUT_BYTES)
        self.assertEqual(command(data).returncode, 0)
        self.refuse(data + render)

    def test_output_budget_refuses_without_partial_stdout(self):
        config = copy.deepcopy(CONFIG)
        config["system"] = config["presence"] = dict(text="x" * 8192, tokens=8192)
        data = encode([config] + [operation("render")] * (cli.MAX_ROWS - 1))
        self.refuse(data)  # real command exceeds finite output cap
        small = encode([CONFIG, operation("render")])
        expected = cli.replay(io.BytesIO(small))
        with patch.object(cli, "MAX_OUTPUT_BYTES", len(expected)):
            self.assertEqual(cli.replay(io.BytesIO(small)), expected)
        with patch.object(cli, "MAX_OUTPUT_BYTES", len(expected) - 1):
            with self.assertRaises(cli.InputError):
                cli.replay(io.BytesIO(small))


if __name__ == "__main__":
    unittest.main()
