"""Synthetic tests only: no real provider or performance evidence."""
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

from tools.offline import prefix_cache as report
from tools.offline.tests import command

CLI = command('cost', 'prefix-cache')


SECRET = "PRIVATE-user-api-key-identity"


def row(prompt="stable dynamic", route="route-a", mind="mind-a", time=0, kit="kit-a", usage=None):
    value = dict(route=route, mind=mind, time_ms=time, kit=kit, prompt=prompt)
    if usage is not None:
        value["usage"] = usage
    return value


def data(rows):
    return b"".join((json.dumps(r, ensure_ascii=False) + "\n").encode() for r in rows)


def analyze(rows, **limits):
    return report.analyze(io.BytesIO(data(rows)), report.Limits(**limits))


class AnalysisTests(unittest.TestCase):
    def test_mixed_routes_and_minds_preserve_group_order(self):
        rows = [row("abcd"), row("ZZ", route="b", time=1),
                row("abcX", time=2), row("other", mind="b", time=3),
                row("ZY", route="b", time=4)]
        result = analyze(rows)
        self.assertEqual((result["records"], result["routes"], result["minds"], result["route_mind_groups"]), (5, 2, 2, 3))
        prefix = result["exact_byte_prefix"]
        self.assertEqual(prefix["adjacent_group_pairs"], 2)
        self.assertEqual(prefix["cold_records"], 3)
        self.assertEqual(prefix["shared_bytes"], 4)
        self.assertEqual(prefix["compared_current_prompt_bytes"], 6)
        self.assertAlmostEqual(prefix["shared_byte_fraction"], 4 / 6)

    def test_kit_changes_do_not_invent_byte_misses(self):
        p = analyze([row("abc"), row("abc", kit="new", time=1)])["exact_byte_prefix"]
        self.assertEqual(p["kit_changes"], 1)
        self.assertEqual(p["shared_bytes"], 3)

    def test_utf8_exact_bytes_not_characters(self):
        p = analyze([row("éA"), row("êB", time=1)])["exact_byte_prefix"]
        self.assertEqual(p["shared_bytes"], 1)  # shared leading UTF-8 byte
        self.assertEqual(p["compared_current_prompt_bytes"], 3)
        p = analyze([row("🌲x"), row("🌲y", time=1)])["exact_byte_prefix"]
        self.assertEqual(p["shared_bytes"], 4)

    def test_no_reuse_and_empty_prompts(self):
        for prompts in [("abc", "XYZ"), ("", "")]:
            p = analyze([row(prompts[0]), row(prompts[1])])["exact_byte_prefix"]
            self.assertEqual(p["shared_bytes"], 0)
        self.assertIsNone(analyze([row(""), row("")])["exact_byte_prefix"]["shared_byte_fraction"])

    def test_empty_input_is_unknown(self):
        result = analyze([])
        self.assertEqual(result["records"], 0)
        self.assertEqual(result["recorded_provider_usage"]["coverage"], "unknown")
        comparison = report.compare(result, result)["comparison"]
        self.assertIsNone(comparison["exact_byte_fraction_delta"])
        self.assertIsNone(comparison["provider_cached_fraction_delta"])
        self.assertEqual(comparison["provider_outcome"], "unknown")

    def test_missing_usage_is_not_zero_or_inferred_hits(self):
        result = analyze([row("same"), row("same", usage={"input_tokens": 20})])
        usage = result["recorded_provider_usage"]
        self.assertEqual(usage["input_known_records"], 1)
        self.assertEqual(usage["cached_unknown_records"], 2)
        self.assertIsNone(usage["known_cached_input_tokens"])
        self.assertIsNone(usage["cached_token_fraction"])
        self.assertEqual(usage["coverage"], "unknown")
        self.assertEqual(result["exact_byte_prefix"]["shared_bytes"], 4)

    def test_provider_paired_denominator_and_incomplete_comparison(self):
        result = analyze([row(usage={"input_tokens": 10, "cached_input_tokens": 5}),
                          row(usage={"input_tokens": 100}), row()])
        u = result["recorded_provider_usage"]
        self.assertEqual((u["input_known_records"], u["cached_known_records"], u["paired_records"]), (2, 1, 1))
        self.assertEqual(u["known_input_tokens"], 110)
        self.assertEqual(u["paired_input_tokens"], 10)
        self.assertEqual(u["cached_token_fraction"], .5)
        self.assertEqual(u["coverage"], "incomplete")
        self.assertIsNone(report.compare(result, result)["comparison"]["provider_cached_fraction_delta"])
        self.assertEqual(report.compare(result, result)["comparison"]["provider_outcome"], "incomplete")

    def test_independent_complete_comparison_and_zero_denominator(self):
        before = analyze([row(usage={"input_tokens": 10, "cached_input_tokens": 0})])
        after = analyze([row(usage={"input_tokens": 20, "cached_input_tokens": 10})] * 2)
        c = report.compare(before, after)
        self.assertEqual(c["comparison"]["provider_cached_fraction_delta"], .5)
        self.assertEqual(c["before"]["records"], 1)
        self.assertEqual(c["after"]["records"], 2)
        zero = analyze([row(usage={"input_tokens": 0, "cached_input_tokens": 0})])
        self.assertIsNone(zero["recorded_provider_usage"]["cached_token_fraction"])
        self.assertIsNone(report.compare(zero, zero)["comparison"]["provider_cached_fraction_delta"])

    def test_invalid_usage(self):
        cases = [None, [], 4, {"extra": 1}, {"input_tokens": -1},
                 {"input_tokens": 1.0}, {"input_tokens": True},
                 {"input_tokens": "1"}, {"cached_input_tokens": 1},
                 {"input_tokens": 1, "cached_input_tokens": 2},
                 {"input_tokens": 2, "cached_input_tokens": -1},
                 {"input_tokens": 2, "cached_input_tokens": False},
                 {"input_tokens": 2**63}]
        for usage in cases:
            with self.subTest(usage=usage), self.assertRaises(report.Invalid):
                r = row()
                r["usage"] = usage
                analyze([r])

    def test_invalid_fields(self):
        cases = [[], {}, {**row(), "extra": SECRET}]
        for field in ["route", "mind", "kit", "prompt", "time_ms"]:
            for value in [None, [], {}, True, -1, 1.2]:
                cases.append({**row(), field: value})
            r = row()
            del r[field]
            cases.append(r)
        for field in ["route", "mind", "kit"]:
            cases.append({**row(), field: ""})
        for r in cases:
            with self.subTest(row=r), self.assertRaises(report.Invalid):
                analyze([r])

    def test_invalid_json(self):
        for raw in [b"\n", b"{", b"null\n", b"\xff", b'{"a":1,"a":2}',
                    b'{"time_ms":NaN}', b"[" * 2000,
                    json.dumps(row(prompt="\ud800")).encode()]:
            with self.subTest(raw=raw[:20]), self.assertRaises(report.Invalid):
                report.analyze(io.BytesIO(raw), report.Limits())

    def test_regression_across_routes_not_sorted_away(self):
        with self.assertRaisesRegex(report.Invalid, "time_regression"):
            analyze([row(time=2), row(time=1, route="different")])
        self.assertEqual(analyze([row(time=2), row(time=2)])["records"], 2)

    def test_line_total_record_exact_and_over_limits(self):
        raw = data([row()])
        for name, exact in [("line_bytes", len(raw)), ("total_bytes", len(raw)), ("records", 1)]:
            with self.subTest(name=name):
                limits = report.Limits(**{name: exact})
                self.assertEqual(report.analyze(io.BytesIO(raw), limits)["records"], 1)
                too_big = raw + raw if name != "line_bytes" else raw[:-1] + b" \n"
                with self.assertRaises(report.Invalid):
                    report.analyze(io.BytesIO(too_big), limits)
        self.assertEqual(report.analyze(io.BytesIO(raw[:-1]), report.Limits(line_bytes=len(raw)-1))["records"], 1)

    def test_record_limit_probes_only_one_byte_before_rejecting(self):
        first = data([row()])

        class Guard(io.BytesIO):
            def readline(self, size: int | None = -1):
                if self.tell() >= len(first) and size != 1:
                    raise AssertionError("record limit must only probe EOF")
                return super().readline(size)

        for extra in [b"", data([row()]), b"X" * report.Limits().line_bytes]:
            with self.subTest(extra_bytes=len(extra)):
                stream = Guard(first + extra)
                limits = report.Limits(records=1)
                if extra:
                    with self.assertRaisesRegex(report.Invalid, "^record_limit$"):
                        report.analyze(stream, limits)
                    self.assertEqual(stream.tell(), len(first) + 1)
                else:
                    self.assertEqual(report.analyze(stream, limits)["records"], 1)
                    self.assertEqual(stream.tell(), len(first))

    def test_prefix_retention_exact_and_over_limits(self):
        self.assertEqual(analyze([row("é")], prefix_bytes=2)["records"], 1)
        with self.assertRaisesRegex(report.Invalid, "prefix_limit"):
            analyze([row("é")], prefix_bytes=1)
        self.assertEqual(analyze([row("abc"), row("xy")], prefix_bytes=3)["records"], 2)
        with self.assertRaisesRegex(report.Invalid, "prefix_limit"):
            analyze([row("ab"), row("ab", mind="second")], prefix_bytes=3)

    def test_report_exact_and_over_limits(self):
        result = report.compare(analyze([]), analyze([]))
        encoded = report.render(result, 16384)
        self.assertEqual(report.render(result, len(encoded)), encoded)
        with self.assertRaisesRegex(report.Invalid, "report_limit"):
            report.render(result, len(encoded)-1)

    def test_limits_cannot_raise_hard_caps(self):
        for name in report.Limits.__dataclass_fields__:
            for value in [0, -1, True, 1.5, getattr(report.Limits(), name)+1]:
                with self.subTest(name=name, value=value), self.assertRaises(report.Invalid):
                    report.Limits(**{name: value}).validate()

    def test_reads_are_bounded_before_parse(self):
        class Guard(io.BytesIO):
            def readline(self, size=-1):
                if not 0 <= size <= 9:
                    raise AssertionError("unbounded read")
                return super().readline(size)
        with self.assertRaises(report.Invalid):
            report.analyze(Guard(b"X" * 100), report.Limits(line_bytes=8))


class CLITests(unittest.TestCase):
    def run_cli(self, before, after, *args):
        with tempfile.TemporaryDirectory(prefix="synthetic-prefix-cache-") as tmp:
            b, a = Path(tmp) / (SECRET + "-before.jsonl"), Path(tmp) / "after.jsonl"
            b.write_bytes(before)
            a.write_bytes(after)
            return subprocess.run([*CLI,
                                   "--before", str(b), "--after", str(a), *args],
                                  capture_output=True, timeout=10)

    def test_actual_cli_synthetic_sanitized_output(self):
        rows = [row(SECRET, route=SECRET, mind=SECRET, kit=SECRET), row(SECRET)]
        result = self.run_cli(data(rows), data([row()]))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertLessEqual(len(result.stdout), report.Limits().report_bytes)
        self.assertNotIn(SECRET.encode(), result.stdout)
        parsed = json.loads(result.stdout)
        self.assertEqual(parsed["before"]["records"], 2)
        self.assertEqual(parsed["after"]["records"], 1)
        self.assertEqual(parsed["comparison"]["provider_outcome"], "unknown")

    def test_actual_cli_failure_exits_without_partial_reports_or_secrets(self):
        for raw, args in [(SECRET.encode(), ()),
                          (data([row(SECRET)]), ("--max-report-bytes", "1")),
                          (data([row(SECRET)]), ("--max-line-bytes", "1")),
                          (b"", ("--max-records", SECRET)),
                          (b"", ("--" + SECRET,))]:
            with self.subTest(args=args):
                result = self.run_cli(raw, b"", *args)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertNotIn(SECRET.encode(), result.stderr)
                self.assertLess(len(result.stderr), 80)

    def test_unknown_options_are_sanitized_by_selected_parser(self):
        result = self.run_cli(b"", b"", "--" + SECRET)
        self.assertEqual((result.returncode, result.stdout), (2, b""))
        self.assertEqual(result.stderr, b"prefix-cache: invalid_arguments\n")

    def test_unreadable_path_is_sanitized(self):
        result = subprocess.run([*CLI, "--before", SECRET,
                                 "--after", SECRET], capture_output=True, timeout=10)
        self.assertEqual(result.returncode, 2)
        self.assertNotIn(SECRET.encode(), result.stderr)
        self.assertEqual(result.stdout, b"")


if __name__ == "__main__":
    unittest.main()
