"""Descriptive comparison of two independently validated frozen v1 recordings."""

import argparse
import sys

from . import step
from .common import InputError, canonical, decision_lines
from .replay import decode as bounded_decode

MAX_BYTES = 16 * 1024 * 1024
MAX_LINE_BYTES = 8192
MAX_RECORDS = 10_000
MAX_OUTPUT_BYTES = 128 * 1024
CONFIG = ("schema_version", "engine", "workload", "coglets", "rate_hz")
METRICS = ("step_ns", "event_to_effect_ns")
LABEL = "descriptive_not_qualification"


def load(path, expected_steps):
    """Apply existing framing/JSON bounds, then the existing frozen validator."""
    def checked(rows):
        for raw in rows:
            # Reuse the offline parser's depth<=4 / structures<=32 and integer
            # token<=16 bounds, including otherwise ignored extension fields.
            bounded_decode(raw)
            yield raw

    with decision_lines(path, MAX_BYTES, MAX_LINE_BYTES, MAX_RECORDS) as rows:
        return step.report(checked(rows), expected_steps)


def report(before, after, expected_steps=None):
    """No pooling, pairing, causal estimate, threshold, or budget decision."""
    first = load(before, expected_steps)
    second = load(after, expected_steps)
    if any(first["provenance"][key] != second["provenance"][key] for key in CONFIG):
        raise InputError("incompatible workload/config")
    for result in (first, second):
        result["missed_slots"] = {"numerator": result["missed_slots"],
                                  "denominator": result["measured_count"]}
    return {
        "label": LABEL,
        "interpretation": "after minus before; independent recordings, not paired or causal improvement",
        "before": first,
        "after": second,
        "provenance_differences": {
            key: first["provenance"][key] != second["provenance"][key]
            for key in ("source_commit", "host", "run_id")
        },
        "delta_ns": {
            name: {stat: second[name][stat] - first[name][stat]
                   for stat in ("p50", "p99", "max")}
            for name in METRICS
        },
    }


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # Do not reflect arbitrary command-line strings into diagnostics.
        self.exit(2, "step-compare: invalid arguments (see --help)\n")


def main(argv=None):
    parser = Parser(description=__doc__)
    parser.add_argument("--before", required=True, help="read-only regular JSONL file")
    parser.add_argument("--after", required=True, help="read-only regular JSONL file")
    parser.add_argument("--expected-steps", type=step.positive_integer,
                        help="minimum measured samples required independently in each run")
    args = parser.parse_args(argv)
    try:
        result = report(args.before, args.after, args.expected_steps)
        output = canonical(result) + "\n"
        if len(output.encode("utf-8")) > MAX_OUTPUT_BYTES:
            raise InputError("output limit exceeded")
    except (OSError, UnicodeError, ValueError, RecursionError):
        # Even malformed tails produce no partial stdout or private payloads.
        print("step-compare: invalid, incompatible, unreadable, or over-budget recording", file=sys.stderr)
        return 1
    sys.stdout.write(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
