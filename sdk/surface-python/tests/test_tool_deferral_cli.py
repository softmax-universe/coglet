"""Real subprocess coverage for the offline tool-deferral byte report."""

from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from coglet_surface import tool_deferral_cli as cli
from coglet_surface.tool_deferral import GrantedCatalog, Tool

ROOT = Path(__file__).resolve().parents[1]
SCHEMAS = {"used": '{ "a" : "雪" }', "requested": '{"b":1}', "unused": '{"c":"x\\ny"}',
           "always": "{}"}


def make(history_complete=True, invocations=None, requested=("requested",)):
    tools = [Tool(k, v.encode(), hashlib.sha256(v.encode()).hexdigest(), k != "always")
             for k, v in SCHEMAS.items()]
    sha = GrantedCatalog.from_tools("cat", 2, tools).identity.sha256
    ident = {"catalog_id": "cat", "revision": 2, "sha256": sha}
    return {
        "catalog": {"identity": dict(ident), "tools": [
            {"tool_id": t.tool_id, "schema": SCHEMAS[t.tool_id],
             "schema_sha256": t.schema_sha256, "eligible": t.eligible} for t in tools]},
        "history": {"identity": dict(ident), "start": 0, "through": 9,
                    "complete": history_complete,
                    "invocations": [{"tool_id": "used", "logical_time": 3}]
                    if invocations is None else invocations},
        "request": {"identity": dict(ident), "tool_ids": list(requested)},
        "logical_time": 9, "previous_logical_time": 8,
    }


def enc(value):
    return json.dumps(value, ensure_ascii=False).encode()


class ToolDeferralCliTests(unittest.TestCase):
    def run_raw(self, raw, *extra):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "recording.json"
            path.write_bytes(raw)
            result = subprocess.run(
                [sys.executable, "-m", "coglet_surface.tool_deferral_cli", str(path), *extra],
                cwd=ROOT, capture_output=True, timeout=15)
            self.assertEqual(path.read_bytes(), raw)  # Input is never changed.
            return result

    def ok(self, doc):
        result = self.run_raw(enc(doc))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def refused(self, raw):
        result = self.run_raw(raw if isinstance(raw, bytes) else enc(raw))
        self.assertEqual(result.returncode, 2, raw)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(result.stderr, cli.ERROR.encode())

    def test_complete_unused_defers_and_used_requested_ineligible_stay_full(self):
        report = self.ok(make())
        self.assertEqual(report["deferred_tools"], ["unused"])
        self.assertEqual(report["full_tools"], ["used", "requested", "always"])
        self.assertEqual({r["tool_id"]: r["reason"] for r in report["tools"]},
                         {"used": "used", "requested": "requested",
                          "unused": "unused_complete_history", "always": "ineligible"})
        self.assertEqual(report["basis"], cli.BASIS)

    def test_exact_accounting(self):
        report = self.ok(make())
        full = [{"name": k, "schema": v} for k, v in SCHEMAS.items()]
        proj = [dict(e) if e["name"] != "unused" else {"name": "unused"} for e in full]
        dump = lambda v: json.dumps(v, sort_keys=True, separators=(",", ":"),
                                    ensure_ascii=False).encode()
        self.assertEqual(report["full_encoded_bytes"], len(dump(full)))
        self.assertEqual(report["projected_encoded_bytes"], len(dump(proj)))
        self.assertEqual(report["omitted_encoded_bytes"],
                         len(dump(full)) - len(dump(proj)))
        self.assertEqual(sum(r["full_entry_bytes"] for r in report["tools"])
                         + report["framing_bytes"], report["full_encoded_bytes"])
        self.assertEqual(sum(r["projected_entry_bytes"] for r in report["tools"])
                         + report["framing_bytes"], report["projected_encoded_bytes"])
        self.assertGreater(report["omitted_encoded_bytes"], 0)
        # Digest is computed from schema bytes, so the optional pin may be omitted.
        doc = make()
        for t in doc["catalog"]["tools"]:
            del t["schema_sha256"]
        self.assertEqual(self.ok(doc), report)

    def test_incomplete_history_never_implies_unused(self):
        report = self.ok(make(history_complete=False, invocations=[]))
        self.assertEqual(report["deferred_tools"], [])
        self.assertEqual(report["omitted_encoded_bytes"], 0)
        self.assertEqual(report["projected_encoded_bytes"], report["full_encoded_bytes"])
        self.assertIn("history_incomplete", [r["reason"] for r in report["tools"]])

    def test_requested_expansion_stays_full(self):
        report = self.ok(make(requested=["unused"]))
        self.assertEqual(report["deferred_tools"], ["requested"])
        self.assertIn("unused", report["full_tools"])
        none = self.ok(make(requested=[]))
        self.assertEqual(none["deferred_tools"], ["requested", "unused"])
        self.assertGreater(none["omitted_encoded_bytes"], report["omitted_encoded_bytes"])

    def test_stale_pins_unknown_ids_and_time_refused(self):
        def edit(fn):
            doc = make()
            fn(doc)
            return doc
        bad = [
            edit(lambda d: d["request"]["identity"].update(revision=1)),
            edit(lambda d: d["history"]["identity"].update(sha256="0" * 64)),
            edit(lambda d: d["catalog"]["identity"].update(sha256="0" * 64)),
            edit(lambda d: d["catalog"]["tools"][0].update(schema_sha256="0" * 64)),
            edit(lambda d: d["catalog"]["tools"][0].update(schema="{}")),
            edit(lambda d: d["request"].update(tool_ids=["nope"])),
            edit(lambda d: d["request"].update(tool_ids=["used", "used"])),
            edit(lambda d: d["history"].update(invocations=[{"tool_id": "nope", "logical_time": 1}])),
            edit(lambda d: d["history"].update(invocations=[
                {"tool_id": "used", "logical_time": 5}, {"tool_id": "used", "logical_time": 4}])),
            edit(lambda d: d.update(logical_time=7)),
            edit(lambda d: d["history"].update(through=8)),
            edit(lambda d: d.update(previous_logical_time=10)),
        ]
        for doc in bad:
            self.refused(doc)

    def test_strict_json_types_fields_and_trailing_input(self):
        good = enc(make())
        self.assertEqual(self.run_raw(good).returncode, 0)
        self.assertEqual(self.run_raw(good + b"\n").returncode, 0)
        for raw in [good + b"{}", good + b"x", b"", b"[]", b"null", good[:-1],
                    b"\xef\xbb\xbf" + good, good.replace(b'"cat"', b'"\\ud800"', 1),
                    good.replace(b'"logical_time": 9', b'"logical_time": 9.0'),
                    good.replace(b'"logical_time": 9', b'"logical_time": NaN'),
                    good.replace(b'"logical_time": 9', b'"logical_time": true'),
                    good.replace(b'"logical_time": 9', b'"logical_time": 9, "logical_time": 9'),
                    good.replace(b'"complete": true', b'"complete": 1'),
                    good.replace(b'"eligible": true', b'"eligible": 1', 1),
                    b"[" * 5000 + b"]" * 5000]:
            self.refused(raw)
        for mutate in [lambda d: d.update(extra=1), lambda d: d.pop("request"),
                       lambda d: d["catalog"].update(extra=1),
                       lambda d: d["catalog"]["tools"][0].update(extra=1),
                       lambda d: d["catalog"]["identity"].update(extra=1),
                       lambda d: d["history"]["invocations"][0].update(extra=1),
                       lambda d: d["catalog"]["tools"][0].update(schema=None),
                       lambda d: d["request"].update(tool_ids="used"),
                       lambda d: d.update(previous_logical_time=-1)]:
            doc = make()
            mutate(doc)
            self.refused(doc)

    def test_first_call_previous_time_null(self):
        doc = make()
        doc["previous_logical_time"] = None
        self.assertEqual(self.ok(doc)["deferred_tools"], ["unused"])

    def test_inputs_not_mutated(self):
        doc = make()
        before = deepcopy(doc)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "r.json"
            path.write_bytes(enc(doc))
            first = cli.report(str(path))
            self.assertEqual(cli.report(str(path)), first)
            self.assertEqual(json.loads(path.read_bytes()), before)

    def test_oversized_input_and_output_refused(self):
        raw = enc(make())
        self.refused(raw + b" " * cli.MAX_INPUT_BYTES)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "r.json"
            path.write_bytes(raw + b" " * 10)
            report = cli.report(str(path))
            with patch.object(cli, "MAX_INPUT_BYTES", len(raw) + 10):
                self.assertEqual(cli.report(str(path)), report)
            with patch.object(cli, "MAX_INPUT_BYTES", len(raw) + 9):
                with self.assertRaises(cli.InvalidRecording):
                    cli.report(str(path))
            with patch.object(cli, "MAX_OUTPUT_BYTES", len(report)):
                self.assertEqual(cli.report(str(path)), report)
            with patch.object(cli, "MAX_OUTPUT_BYTES", len(report) - 1):
                with self.assertRaises(cli.InvalidRecording):
                    cli.report(str(path))
        big = make()
        big["catalog"]["tools"][0]["schema"] = "x" * 262145
        self.refused(big)
        many = make()
        many["request"]["tool_ids"] = ["used"] * 257
        self.refused(many)

    def test_cli_errors_do_not_echo_payload(self):
        with tempfile.TemporaryDirectory() as directory:
            fifo = Path(directory) / "fifo"
            os.mkfifo(fifo)
            for args in [[], ["PRIVATE_PATH_MISSING"], [directory], [str(fifo)], ["a", "b"], ["-x"]]:
                result = subprocess.run(
                    [sys.executable, "-m", "coglet_surface.tool_deferral_cli", *args],
                    cwd=ROOT, capture_output=True, timeout=15)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertEqual(result.stderr, cli.ERROR.encode())
        private = make()
        private["catalog"]["tools"][0]["schema"] = "PRIVATE_SCHEMA_MARKER"
        result = self.run_raw(enc(private))
        self.assertEqual(result.returncode, 2)
        self.assertNotIn(b"PRIVATE", result.stderr + result.stdout)

    def test_deterministic_example_and_help(self):
        raw = (ROOT / "examples" / "tool_deferral.json").read_bytes()
        first, second = self.run_raw(raw), self.run_raw(raw)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(first.stdout, second.stdout)
        report = json.loads(first.stdout)
        self.assertEqual(report["deferred_tools"], ["fs.write", "calendar.list"])
        self.assertEqual(report["full_tools"], ["fs.read", "web.search", "shell.run"])
        result = subprocess.run([sys.executable, "-m", "coglet_surface.tool_deferral_cli", "--help"],
                                cwd=ROOT, capture_output=True, timeout=15)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stdout.decode(), cli.HELP)
