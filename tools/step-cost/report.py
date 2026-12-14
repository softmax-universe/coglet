#!/usr/bin/env python3
"""Validate frozen step-cost JSONL v1 and report measured-only nanoseconds."""

import argparse
import json
from pathlib import Path
import re
import sys


PROVENANCE = (
    "schema_version", "run_id", "source_commit", "host", "engine", "workload",
    "coglets", "rate_hz",
)
REQUIRED = set(PROVENANCE) | {
    "sample_index", "warmup", "step_ns", "event_to_effect_ns", "missed_slot",
    "state_hash", "outcome", "phases_ns",
}


class InvalidRun(ValueError):
    """Input is not a complete, internally consistent v1 sample stream."""


def integer(value, name):
    if type(value) is not int or value < 0:
        raise InvalidRun(f"{name} must be a nonnegative integer (not bool)")


def object_pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise InvalidRun("duplicate JSON object key")
        result[key] = value
    return result


def nonfinite(_value):
    raise InvalidRun("non-finite JSON number")


def validate(sample):
    if type(sample) is not dict or not REQUIRED <= sample.keys():
        raise InvalidRun("sample must be an object with all required v1 fields")
    for name in ("schema_version", "coglets", "rate_hz", "sample_index",
                 "step_ns", "event_to_effect_ns"):
        integer(sample[name], name)
    for name, expected in (("schema_version", 1), ("coglets", 1), ("rate_hz", 10),
                           ("engine", "wamr"), ("workload", "stateful-runtime-v1"),
                           ("outcome", "ok")):
        if sample[name] != expected:
            raise InvalidRun(f"unsupported {name}")
    for name in ("run_id", "host"):
        if type(sample[name]) is not str or not sample[name].strip():
            raise InvalidRun(f"{name} must be a nonempty string")
    for name, pattern in (("source_commit", r"[0-9a-f]{40}"),
                          ("state_hash", r"[0-9a-fA-F]{64}")):
        if type(sample[name]) is not str or re.fullmatch(pattern, sample[name]) is None:
            raise InvalidRun(f"invalid {name}")
    for name in ("warmup", "missed_slot"):
        if type(sample[name]) is not bool:
            raise InvalidRun(f"{name} must be bool")
    if type(sample["phases_ns"]) is not dict:
        raise InvalidRun("phases_ns must be an object")
    for value in sample["phases_ns"].values():
        integer(value, "phase duration")


def distribution(values):
    ordered = sorted(values)
    n = len(ordered)
    # Integer ceil(p*n)-1, without floating-point rounding or interpolation.
    return {"p50": ordered[(50 * n + 99) // 100 - 1],
            "p99": ordered[(99 * n + 99) // 100 - 1], "max": ordered[-1]}


def report(lines, expected_steps=None):
    if expected_steps is not None:
        integer(expected_steps, "expected_steps")
        if expected_steps == 0:
            raise InvalidRun("expected_steps must be positive")
    provenance = None
    warmup_count = 0
    timings = {"step_ns": [], "event_to_effect_ns": []}
    missed_slots = 0
    for index, line in enumerate(lines):
        try:
            sample = json.loads(line, object_pairs_hook=object_pairs,
                                parse_constant=nonfinite)
            validate(sample)
            if sample["sample_index"] != index:
                raise InvalidRun("sample_index must start at zero and be contiguous in file order")
            current = {key: sample[key] for key in PROVENANCE}
            if provenance is None:
                provenance = current
            elif current != provenance:
                raise InvalidRun("mixed run provenance/config")
            if sample["warmup"]:
                if timings["step_ns"]:
                    raise InvalidRun("warmup after measurement begins")
                warmup_count += 1
            else:
                for name in timings:
                    timings[name].append(sample[name])
                missed_slots += int(sample["missed_slot"])
        except (InvalidRun, ValueError, RecursionError) as error:
            # Never echo input rows (which may contain private data).
            reason = str(error) if isinstance(error, InvalidRun) else "malformed JSON"
            raise InvalidRun(f"line {index + 1}: {reason}") from error
    measured_count = len(timings["step_ns"])
    if not measured_count:
        raise InvalidRun("run has no measured samples")
    if expected_steps is not None and measured_count < expected_steps:
        raise InvalidRun(f"partial run: expected at least {expected_steps} measured samples, got {measured_count}")
    return {"provenance": provenance, "warmup_count": warmup_count,
            "measured_count": measured_count,
            **{name: distribution(values) for name, values in timings.items()},
            "missed_slots": missed_slots}


def positive_integer(text):
    try:
        value = int(text)
    except ValueError as error:
        raise argparse.ArgumentTypeError("must be a positive integer") from error
    if value <= 0:
        raise argparse.ArgumentTypeError("must be a positive integer")
    return value


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path, help="raw UTF-8 JSONL v1 samples (read only)")
    parser.add_argument("--json", action="store_true", help="emit a JSON report")
    parser.add_argument("--expected-steps", type=positive_integer,
                        help="reject fewer than N measured samples; warmup does not count")
    args = parser.parse_args(argv)
    try:
        with args.input.open(encoding="utf-8") as source:
            result = report(source, args.expected_steps)
    except (OSError, UnicodeError, InvalidRun) as error:
        reason = str(error) if isinstance(error, InvalidRun) else "cannot read UTF-8 input"
        print(f"step-cost: {reason}", file=sys.stderr)
        return 1
    if args.json:
        print(json.dumps(result, sort_keys=True, allow_nan=False))
    else:
        print("Provenance: " + json.dumps(result["provenance"], sort_keys=True))
        print(f"Warmup: {result['warmup_count']}; measured: {result['measured_count']}; "
              f"measured missed slots: {result['missed_slots']}")
        for name in ("step_ns", "event_to_effect_ns"):
            stats = result[name]
            print(f"{name}: p50={stats['p50']} p99={stats['p99']} max={stats['max']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
