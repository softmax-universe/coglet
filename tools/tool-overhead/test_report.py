"""Black-box tests: do not import the implementation."""
import copy
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

CLI = Path(__file__).with_name("report.py")
HEADER = {"type": "metadata", "version": 1, "scope_id": "session:1",
          "token_count_basis": "tokenizer:v1"}


def request(name="r1", time=10, tools=None, calls=None):
    return {"type": "request", "request_id": name, "time": time,
            "catalog_complete": True, "invocations_complete": True,
            "tools": tools if tools is not None else [
                {"tool_id": "a:v1", "schema_tokens": 12},
                {"tool_id": "b:v1", "schema_tokens": 7}],
            "invocations": calls if calls is not None else []}


def encode(records):
    return ("\n".join(json.dumps(r) for r in records) + "\n").encode()


class ReportTests(unittest.TestCase):
    def run_cli(self, raw=None, records=None, args=None):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "input.jsonl"
            data = raw if raw is not None else encode(records or [HEADER, request()])
            path.write_bytes(data)
            result = subprocess.run([sys.executable, str(CLI), str(path)] +
                                    (args if args is not None else ["--start", "10", "--end", "20"]),
                                    capture_output=True, timeout=10)
            self.assertEqual(path.read_bytes(), data, "input was mutated")
            self.assertEqual(sorted(p.name for p in Path(directory).iterdir()), ["input.jsonl"])
            return result

    def reject(self, **kwargs):
        result = self.run_cli(**kwargs)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(result.stdout, b"")
        self.assertNotIn(b"Traceback", result.stderr)
        return result

    def test_valid_window_accounting_and_determinism(self):
        records = [HEADER, request("before", 9), request("r1", 10, calls=[
            {"invocation_id": "i1", "tool_id": "a:v1"},
            {"invocation_id": "i2", "tool_id": "a:v1"}]),
            request("r2", 19), request("after", 20)]
        raw = encode(records)
        result = self.run_cli(raw=raw)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertEqual(result.stdout, self.run_cli(raw=raw).stdout)
        data = json.loads(result.stdout)
        self.assertEqual(data["input_sha256"], hashlib.sha256(raw).hexdigest())
        self.assertEqual(data["validated_requests"], 4)
        self.assertEqual(data["selected_requests"], 2)
        self.assertIsNone(data["measured_provider_savings"])
        self.assertEqual(data["accounting_basis"], "caller_supplied_schema_token_counts")
        self.assertEqual(data["tools"], [
            {"tool_id": "a:v1", "schema_tokens": 12, "exposures": 2,
             "invocations": 2, "requests_with_invocation": 1, "unused_exposures": 1,
             "supplied_schema_tokens": 24, "unused_supplied_schema_tokens": 12},
            {"tool_id": "b:v1", "schema_tokens": 7, "exposures": 2,
             "invocations": 0, "requests_with_invocation": 0, "unused_exposures": 2,
             "supplied_schema_tokens": 14, "unused_supplied_schema_tokens": 14}])
        self.assertEqual(data["totals"], {"exposures": 4, "invocations": 2,
            "requests_with_invocation": 1, "unused_exposures": 3,
            "supplied_schema_tokens": 38, "unused_supplied_schema_tokens": 26})

    def test_empty_catalog_and_empty_window(self):
        for records, expected in [([HEADER, request(tools=[])], 1),
                                   ([HEADER, request(time=20)], 0)]:
            result = self.run_cli(records=records)
            self.assertEqual(result.returncode, 0, result.stderr)
            data = json.loads(result.stdout)
            self.assertEqual(data["selected_requests"], expected)
            self.assertEqual(data["tools"], [])
            self.assertTrue(all(v == 0 for v in data["totals"].values()))

    def test_required_fields_and_completeness(self):
        for original in [HEADER, request(), request()["tools"][0]]:
            for key in original:
                changed = copy.deepcopy(original)
                del changed[key]
                records = [changed, request()] if original == HEADER else [HEADER, changed]
                if "tool_id" in original:
                    records = [HEADER, request(tools=[changed])]
                with self.subTest(key=key, original=original):
                    self.reject(records=records)
        for field in ["catalog_complete", "invocations_complete"]:
            for value in [False, None, 1, "true"]:
                r = request()
                r[field] = value
                self.reject(records=[HEADER, r])
        self.reject(records=[HEADER])
        self.reject(raw=b"")
        self.reject(records=[request()])

    def test_malformed_json_and_no_prefix_output(self):
        prefix = encode([HEADER, request()])
        for suffix in [b"\n", b"{", b"[]\n", b"null\n", b'"string"\n',
                       b"NaN\n", b"Infinity\n", b"\xff\n", b"{} {}\n",
                       b'{"type":"request","type":"request"}\n',
                       b"[" * 1500 + b"]" * 1500]:
            with self.subTest(suffix=suffix[:30]):
                self.reject(raw=prefix + suffix)
        self.reject(raw=b"\xef\xbb\xbf" + prefix)

    def test_unknown_fields_no_sensitive_diagnostics(self):
        r = request()
        r["prompt"] = "SENSITIVE-CONTENT"
        result = self.reject(records=[HEADER, r])
        self.assertNotIn(b"SENSITIVE", result.stderr)
        for obj in [HEADER, request(), request()["tools"][0],
                    {"invocation_id": "i", "tool_id": "a:v1"}]:
            obj = dict(obj, extra=0)
            if "version" in obj:
                records = [obj, request()]
            elif "request_id" in obj:
                records = [HEADER, obj]
            elif "schema_tokens" in obj:
                records = [HEADER, request(tools=[obj])]
            else:
                records = [HEADER, request(calls=[obj])]
            self.reject(records=records)

    def test_inconsistent_identities_and_order_even_outside_window(self):
        self.reject(records=[HEADER, request(), request()])
        self.reject(records=[HEADER, request("r1", 9), request("r2", 8)])
        self.reject(records=[HEADER, request(), request("r2", 30, tools=[
            {"tool_id": "a:v1", "schema_tokens": 13}])])
        self.reject(records=[HEADER, request(tools=request()["tools"] * 2)])
        call = {"invocation_id": "i", "tool_id": "a:v1"}
        self.reject(records=[HEADER, request(calls=[call, call])])
        self.reject(records=[HEADER, request(calls=[call]), request("r2", 30, calls=[call])])
        self.reject(records=[HEADER, request(calls=[dict(call, tool_id="missing")])])
        # Nested duplicate fields must be rejected as well.
        self.reject(raw=encode([HEADER]) + b'{"type":"request","request_id":"r","time":10,"catalog_complete":true,"invocations_complete":true,"tools":[{"tool_id":"a","schema_tokens":1,"schema_tokens":2}],"invocations":[]}\n')

    def test_numeric_identity_and_container_types(self):
        for value in [-1, True, 1.5, "1", None, 9007199254740992]:
            r = request()
            r["time"] = value
            self.reject(records=[HEADER, r])
        for value in [-1, True, 1.5, "1", None, 1000000001]:
            self.reject(records=[HEADER, request(tools=[{"tool_id": "a", "schema_tokens": value}])])
        for value in ["", "x" * 129, "with space", "é", "a\n", None, 123]:
            r = request()
            r["request_id"] = value
            self.reject(records=[HEADER, r])
        for field in ["tools", "invocations"]:
            for value in [None, {}, "", True]:
                r = request()
                r[field] = value
                self.reject(records=[HEADER, r])
        for version in [True, 2, "1"]:
            self.reject(records=[dict(HEADER, version=version), request()])

    def test_limits(self):
        # A line of exactly 65536 bytes (including LF) is accepted; +1 is not.
        raw = encode([HEADER, request()])
        header, line = raw.split(b"\n", 1)
        padding = b" " * (65536 - len(line))
        self.assertEqual(self.run_cli(raw=header + b"\n" + padding + line).returncode, 0)
        self.reject(raw=header + b"\n" + b" " + padding + line)
        # A valid file exactly at 8 MiB is accepted, not just a stat refusal.
        lines = encode([HEADER] + [request(str(i), tools=[]) for i in range(128)]).splitlines(keepends=True)
        remaining = 8 * 1024 * 1024 - sum(map(len, lines))
        for i in range(1, len(lines)):
            pad = min(65536 - len(lines[i]), remaining)
            lines[i] = b" " * pad + lines[i]
            remaining -= pad
        self.assertEqual(remaining, 0)
        exact = b"".join(lines)
        self.assertEqual(self.run_cli(raw=exact).returncode, 0)
        self.reject(raw=exact + b" ")
        self.reject(raw=b" " * (8 * 1024 * 1024 + 1))
        tools = [{"tool_id": "t" + str(i), "schema_tokens": 0} for i in range(129)]
        self.assertEqual(self.run_cli(records=[HEADER, request(tools=tools[:128])]).returncode, 0)
        self.reject(records=[HEADER, request(tools=tools)])
        calls = [{"invocation_id": "i" + str(i), "tool_id": "a:v1"} for i in range(257)]
        self.assertEqual(self.run_cli(records=[HEADER, request(calls=calls[:256])]).returncode, 0)
        self.reject(records=[HEADER, request(calls=calls)])
        requests = [request(str(i), 10, tools=[]) for i in range(10001)]
        self.assertEqual(self.run_cli(records=[HEADER] + requests[:10000]).returncode, 0)
        self.reject(records=[HEADER] + requests)
        # Distinct tool IDs across requests have a separate bounded state budget.
        batches = [request(str(n), 10, tools=[{"tool_id": str(i), "schema_tokens": 1}
                    for i in range(n, min(n + 100, 10001))]) for n in range(0, 10001, 100)]
        self.assertEqual(self.run_cli(records=[HEADER] + batches[:-1]).returncode, 0)
        self.reject(records=[HEADER] + batches)

    def test_boundary_values_and_final_lf_optional(self):
        records = [HEADER, request(time=9007199254740990, tools=[
            {"tool_id": "x" * 128, "schema_tokens": 1000000000}])]
        result = self.run_cli(raw=encode(records).rstrip(b"\n"), args=[
            "--start", "0", "--end", "9007199254740991"])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["totals"]["unused_supplied_schema_tokens"], 1000000000)

    def test_arguments_and_missing_or_nonregular_files(self):
        for args in [[], ["--start", "10", "--end", "10"],
                     ["--start", "20", "--end", "10"],
                     ["--start", "-1", "--end", "20"],
                     ["--start", "0.1", "--end", "20"],
                     ["--start", "0", "--end", "9007199254740992"]]:
            self.reject(args=args)
        with tempfile.TemporaryDirectory() as d:
            fifo = Path(d) / "pipe"
            os.mkfifo(fifo)
            for path in [d, str(Path(d) / "missing"), str(fifo), "/dev/null"]:
                result = subprocess.run([sys.executable, str(CLI), path, "--start", "0", "--end", "1"],
                                        capture_output=True, timeout=3)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertEqual(result.stdout, b"")


if __name__ == "__main__":
    unittest.main()
