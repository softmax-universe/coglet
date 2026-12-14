#!/usr/bin/env python3
"""Bounded, offline per-question calibration over explicitly supplied JSONL."""

import argparse
import json
import os
from pathlib import Path
import stat
import sys

SCALE = 1_000_000
BIN_WIDTH = 100_000
MAX_BYTES = 8 * 1024 * 1024  # Per input, including whitespace/newlines.
MAX_RECORDS = 100_000  # Per input, checked before parsing the next record.
MAX_LINE_BYTES = 16 * 1024


class InputError(ValueError):
    """Invalid or over-budget input; no partial report is emitted."""


def _pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise InputError("duplicate JSON key")
        result[key] = value
    return result


def _not_integer(_value):
    raise InputError("only integer JSON numbers are accepted")


def _name(value):
    if not isinstance(value, str) or not 1 <= len(value) <= 256:
        raise InputError("identities must be strings of 1..256 characters")
    if any(0xD800 <= ord(char) <= 0xDFFF for char in value):
        raise InputError("identities must contain Unicode scalar values")
    return value


def read_records(path, kind):
    """Validate each bounded line before retaining it; never mutate inputs."""
    fields = {"decision_id", "question"}
    fields.add("confidence_millionths" if kind == "decisions" else "correct")
    records = {}
    # Nonblocking open ensures a mistakenly supplied FIFO cannot hang before
    # the regular-file check. It does not change reads from regular files.
    descriptor = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    with os.fdopen(descriptor, "rb") as source:
        info = os.fstat(source.fileno())
        if not stat.S_ISREG(info.st_mode):
            raise InputError("inputs must be regular files")
        if info.st_size > MAX_BYTES:
            raise InputError("input exceeds byte limit")
        used = 0
        line_number = 0
        while True:
            line = source.readline(min(MAX_LINE_BYTES, MAX_BYTES - used) + 1)
            if not line:
                break
            used += len(line)
            if used > MAX_BYTES or len(line) > MAX_LINE_BYTES:
                raise InputError("input exceeds byte or line limit")
            if line_number >= MAX_RECORDS:
                raise InputError("input exceeds record limit")
            line_number += 1
            try:
                record = json.loads(
                    line.decode("utf-8"), object_pairs_hook=_pairs,
                    parse_float=_not_integer, parse_constant=_not_integer,
                )
                if not isinstance(record, dict) or set(record) != fields:
                    raise InputError("record has missing or unknown fields")
                identity = _name(record["decision_id"])
                _name(record["question"])
                if identity in records:
                    raise InputError("duplicate decision/outcome identity")
                if kind == "decisions":
                    confidence = record["confidence_millionths"]
                    if type(confidence) is not int or not 0 <= confidence <= SCALE:
                        raise InputError("confidence must be integer millionths in 0..1000000")
                elif record["correct"] is not None and type(record["correct"]) is not bool:
                    raise InputError("correct must be true, false, or null")
            except (ValueError, UnicodeError, RecursionError) as error:
                raise InputError(f"{kind} line {line_number}: {error}") from error
            records[identity] = record
    return records


def _ratio(numerator, denominator):
    """Nearest integer, ties upward; null when no observations exist."""
    if not denominator:
        return None
    return (2 * numerator + denominator) // (2 * denominator)


def build_report(decisions, outcomes):
    """Inputs are validated records from read_records; no pooled accuracy."""
    for identity, outcome in outcomes.items():
        decision = decisions.get(identity)
        if decision is None:
            raise InputError("outcome references an unknown decision identity")
        if decision["question"] != outcome["question"]:
            raise InputError("outcome question mismatches decision")

    questions = {}
    for identity, decision in decisions.items():
        bins = questions.setdefault(decision["question"], [
            {"sample_count": 0, "labeled_count": 0, "correct_count": 0,
             "confidence_sum": 0} for _ in range(10)
        ])
        confidence = decision["confidence_millionths"]
        bucket = bins[min(confidence // BIN_WIDTH, 9)]
        bucket["sample_count"] += 1
        outcome = outcomes.get(identity)
        if outcome is not None and outcome["correct"] is not None:
            bucket["labeled_count"] += 1
            bucket["correct_count"] += int(outcome["correct"])
            bucket["confidence_sum"] += confidence

    result = []
    for question, bins in sorted(questions.items()):
        rendered = []
        total_error = 0
        for index, bucket in enumerate(bins):
            count = bucket["sample_count"]
            labeled = bucket["labeled_count"]
            # Compute error from unrounded sums, not rounded mean/accuracy.
            error = abs(bucket["correct_count"] * SCALE - bucket["confidence_sum"])
            total_error += error
            rendered.append({
                "lower_millionths": index * BIN_WIDTH,
                "upper_millionths": (index + 1) * BIN_WIDTH,
                "upper_inclusive": index == 9,
                "sample_count": count,
                "labeled_count": labeled,
                "missing_outcome_count": count - labeled,
                "coverage_millionths": _ratio(labeled * SCALE, count),
                "mean_confidence_millionths": _ratio(bucket["confidence_sum"], labeled),
                "observed_accuracy_millionths": _ratio(bucket["correct_count"] * SCALE, labeled),
                "calibration_error_millionths": _ratio(error, labeled),
            })
        count = sum(bucket["sample_count"] for bucket in bins)
        labeled = sum(bucket["labeled_count"] for bucket in bins)
        result.append({
            "question": question,
            "sample_count": count,
            "labeled_count": labeled,
            "missing_outcome_count": count - labeled,
            "coverage_millionths": _ratio(labeled * SCALE, count),
            "observed_accuracy_millionths": _ratio(
                sum(bucket["correct_count"] for bucket in bins) * SCALE, labeled),
            "expected_calibration_error_millionths": _ratio(total_error, labeled),
            "bins": rendered,
        })
    return {"report_version": 1, "scale": SCALE, "questions": result}


def text_report(report):
    def number(value):
        return "unknown" if value is None else str(value)

    lines = ["Decision calibration v1 (all rates/confidences in integer millionths)"]
    for question in report["questions"]:
        lines.extend([
            "question " + json.dumps(question["question"], ensure_ascii=True),
            f"  samples={question['sample_count']} labeled={question['labeled_count']} "
            f"missing={question['missing_outcome_count']} "
            f"coverage={number(question['coverage_millionths'])} "
            f"accuracy={number(question['observed_accuracy_millionths'])} "
            f"ece={number(question['expected_calibration_error_millionths'])}",
        ])
        for bucket in question["bins"]:
            close = "]" if bucket["upper_inclusive"] else ")"
            lines.append(
                f"  [{bucket['lower_millionths']},{bucket['upper_millionths']}{close} "
                f"samples={bucket['sample_count']} labeled={bucket['labeled_count']} "
                f"missing={bucket['missing_outcome_count']} "
                f"coverage={number(bucket['coverage_millionths'])} "
                f"confidence={number(bucket['mean_confidence_millionths'])} "
                f"accuracy={number(bucket['observed_accuracy_millionths'])} "
                f"error={number(bucket['calibration_error_millionths'])}"
            )
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--decisions", required=True, type=Path)
    parser.add_argument("--outcomes", required=True, type=Path)
    parser.add_argument("--format", choices=("json", "text"), default="json")
    args = parser.parse_args(argv)
    try:
        decisions = read_records(args.decisions, "decisions")
        outcomes = read_records(args.outcomes, "outcomes")
        report = build_report(decisions, outcomes)
    except (OSError, InputError) as error:
        print(f"calibration: {error}", file=sys.stderr)
        return 2
    if args.format == "json":
        print(json.dumps(report, sort_keys=True, ensure_ascii=True, indent=2, allow_nan=False))
    else:
        print(text_report(report), end="")
    return 0


if __name__ == "__main__":
    sys.exit(main())
