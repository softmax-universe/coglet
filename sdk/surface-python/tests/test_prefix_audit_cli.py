"""Real subprocess coverage for the offline, buffered prefix auditor."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from coglet_surface import prefix_audit_cli as cli
from coglet_surface.prompt_prefix_lint import PromptPrefixState, observe_prompt_prefix

ROOT = Path(__file__).resolve().parents[1]


def request(system=None, accepted=True, stream="a"):
    record = {"stream_id": stream, "accepted": accepted}
    if system is not None:
        record["system"] = system
    return record


def recording(records):
    return ("\n".join(json.dumps(r, ensure_ascii=True) for r in records) + "\n").encode()


def digest(system):
    state, _ = observe_prompt_prefix(PromptPrefixState(), system, True)
    return state.system_sha256


class PrefixAuditCliTests(unittest.TestCase):
    def run_raw(self, raw):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "requests.jsonl"
            path.write_bytes(raw)
            result = subprocess.run(
                [sys.executable, "-m", "coglet_surface.prefix_audit_cli", str(path)],
                cwd=ROOT, capture_output=True, timeout=15,
            )
            self.assertEqual(path.read_bytes(), raw)
            return result

    def run_records(self, records):
        result = self.run_raw(recording(records))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return [json.loads(line) for line in result.stdout.splitlines()]

    def refused(self, raw):
        result = self.run_raw(raw)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(result.stderr, cli.ERROR.encode())

    def test_rejected_change_does_not_advance_baseline(self):
        reports = self.run_records([request("A"), request("B", False),
                                    request("A"), request("B")])
        self.assertEqual(reports, [{"request_index": 4, "stream_index": 1,
                                   "previous_request_index": 3,
                                   "previous_sha256": digest("A"),
                                   "system_sha256": digest("B")}])

    def test_accepted_empty_is_real_baseline(self):
        reports = self.run_records([request("", False), request(), request(""),
                                    request(), request("B")])
        self.assertEqual(len(reports), 1)
        self.assertEqual(reports[0]["previous_sha256"], digest(""))
        self.assertEqual(reports[0]["previous_request_index"], 3)
        self.assertEqual(reports[0]["request_index"], 5)

    def test_interleaved_streams_remain_independent(self):
        reports = self.run_records([request("A"), request("B", stream="b"),
                                    request("C"), request("B", stream="b"),
                                    request("D", stream="b")])
        self.assertEqual([(r["request_index"], r["stream_index"],
                           r["previous_request_index"]) for r in reports],
                         [(3, 1, 1), (5, 2, 4)])
        self.assertEqual([r["previous_sha256"] for r in reports],
                         [digest("A"), digest("B")])

    def test_return_to_old_prefix_warns_again(self):
        reports = self.run_records([request("A"), request("B"), request("B"), request("A")])
        self.assertEqual([r["request_index"] for r in reports], [2, 4])
        self.assertEqual([r["system_sha256"] for r in reports], [digest("B"), digest("A")])

    def test_unicode_byte_change_matches_existing_helper(self):
        for first, second in [("é", "e\u0301"), ("雪😀", "雪😀 "),
                              ("a\nb", "a\r\nb"), ("a\x00b", "ab")]:
            with self.subTest(first=first):
                reports = self.run_records([request(first), request(second)])
                state, _ = observe_prompt_prefix(PromptPrefixState(), first, True)
                _, warning = observe_prompt_prefix(state, second, True)
                assert warning is not None
                self.assertEqual(reports[0]["previous_sha256"], warning.previous_sha256)
                self.assertEqual(reports[0]["system_sha256"], warning.system_sha256)

    def test_malformed_tail_emits_no_report(self):
        prefix = recording([request("A"), request("B")])
        for tail in [b'{', b'\xff', b'{}', b'[]', b'null', b'{"a":NaN}']:
            with self.subTest(tail=tail):
                self.refused(prefix + tail)

    def test_blank_lines_preserve_physical_indices_and_record_bounds(self):
        raw = b"\n \t\r\n" + recording([request("A")]) + b"\n" + recording([request("B")]) + b" \n"
        result = self.run_raw(raw)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["previous_request_index"], 3)
        self.assertEqual(report["request_index"], 5)
        self.refused(b"\n \t\r\n")
        result = self.run_raw(b"\n" + recording([request()] * cli.MAX_RECORDS))
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_reports_and_errors_do_not_echo_system_text(self):
        private = "PRIVATE_MARKER_7f9"
        raw = recording([request(private, stream=private), request(private + " changed", stream=private)])
        result = self.run_raw(raw)
        self.assertEqual(result.returncode, 0)
        self.assertNotIn(private.encode(), result.stdout + result.stderr)
        for invalid in [raw + b'{"' + private.encode() + b'":',
                        recording([request(private), {"stream_id": private, "accepted": private}])]:
            self.refused(invalid)

    def test_duplicate_keys_types_unknown_fields_and_unicode_refused(self):
        for raw in [b'{"stream_id":"a","accepted":true,"accepted":false}',
                    b'{"stream_id":"a","accepted":true,"system":"x","system":"y"}',
                    b'{"stream_id":"a","accepted":NaN}',
                    b'{"stream_id":"a","accepted":true,"system":"\\ud800"}',
                    b'{"stream_id":"\\udfff","accepted":true}',
                    b'{"stream_id":"a","accepted":false,"system":"\\ud800"}',
                    b'\xef\xbb\xbf{"stream_id":"a","accepted":true}']:
            self.refused(raw)
        for invalid in [None, 1, False, [], {}]:
            for field in ["stream_id", "system", "accepted"]:
                if field == "accepted" and invalid is False:
                    continue
                r = request("A")
                r[field] = invalid
                self.refused(recording([r]))
        for r in [{"stream_id": "a"}, {"accepted": True}, request("A") | {"extra": "x"},
                  request("A", stream="")]:
            self.refused(recording([r]))

    def test_finite_input_line_record_and_stream_bounds(self):
        self.refused(b"")
        self.refused(recording([request("A", stream="x" * (cli.MAX_STREAM_BYTES + 1))]))
        self.refused(recording([request("A", stream="雪" * 86)]))
        self.refused(recording([request("A", stream=str(i)) for i in range(cli.MAX_STREAMS + 1)]))
        self.run_records([request("A", stream=str(i)) for i in range(cli.MAX_STREAMS)])
        self.refused(recording([request()] * (cli.MAX_RECORDS + 1)))
        self.run_records([request()] * cli.MAX_RECORDS)
        self.refused(b" " * (cli.MAX_LINE_BYTES + 1))
        self.refused((b" " * (cli.MAX_LINE_BYTES - 1) + b"\n") * 17)
        self.refused(b"[" * 2000 + b"]" * 2000)

    def test_exact_line_total_and_output_limits(self):
        base = recording([request("A")]).rstrip(b"\n")
        exact = base + b" " * (cli.MAX_LINE_BYTES - len(base) - 1) + b"\n"
        self.assertEqual(self.run_raw(exact).returncode, 0)
        self.assertEqual(self.run_raw(exact * 16).returncode, 0)
        self.refused(exact * 16 + b"\n")
        self.refused(exact[:-1] + b" \n")
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "input.jsonl"
            path.write_bytes(recording([request("A"), request("B")]))
            report = cli.audit(str(path))
            with patch.object(cli, "MAX_OUTPUT_BYTES", len(report)):
                self.assertEqual(cli.audit(str(path)), report)
            with patch.object(cli, "MAX_OUTPUT_BYTES", len(report) - 1):
                with self.assertRaises(cli.InvalidRecording):
                    cli.audit(str(path))

    def test_output_limit_subprocess_is_all_or_nothing(self):
        # 4096 bounded alternating requests exceed the fixed 512KiB report cap.
        self.refused(recording([request(str(i % 2)) for i in range(cli.MAX_RECORDS)]))

    def test_cli_errors_and_nonregular_files_are_payload_free(self):
        with tempfile.TemporaryDirectory() as directory:
            fifo = Path(directory) / "fifo"
            os.mkfifo(fifo)
            for args in [[], ["PRIVATE_PATH_MISSING"], [directory], [str(fifo)], ["a", "b"]]:
                result = subprocess.run([sys.executable, "-m", "coglet_surface.prefix_audit_cli", *args],
                                        cwd=ROOT, capture_output=True, timeout=15)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertEqual(result.stderr, cli.ERROR.encode())

    def test_deterministic_fixture_and_help(self):
        fixture = ROOT / "examples" / "prefix_audit.jsonl"
        raw = fixture.read_bytes()
        first, second = self.run_raw(raw), self.run_raw(raw)
        self.assertEqual(first.returncode, 0)
        self.assertEqual(first.stdout, second.stdout)
        self.assertEqual([json.loads(line)["request_index"] for line in first.stdout.splitlines()], [4, 6, 7])
        result = subprocess.run([sys.executable, "-m", "coglet_surface.prefix_audit_cli", "--help"],
                                cwd=ROOT, capture_output=True, timeout=15)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stdout, cli.HELP.encode())


if __name__ == "__main__":
    unittest.main()
