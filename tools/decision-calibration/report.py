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
MAX_THRESHOLDS = 32  # Supplied values, before deduplication.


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


def _threshold(value):
    if not value or len(value) > 7 or any(c not in "0123456789" for c in value):
        raise argparse.ArgumentTypeError("threshold must be integer millionths in 0..1000000")
    number = int(value)
    if number > SCALE:
        raise argparse.ArgumentTypeError("threshold must be integer millionths in 0..1000000")
    return number


class _Thresholds(argparse.Action):
    def __call__(self, parser, namespace, value, option_string=None):
        values = list(getattr(namespace, self.dest) or ())
        if len(values) >= MAX_THRESHOLDS:
            parser.error(f"at most {MAX_THRESHOLDS} threshold arguments are allowed")
        values.append(value)
        setattr(namespace, self.dest, values)


def build_report(decisions, outcomes, thresholds=()):
    """Inputs are validated records from read_records; no pooled accuracy."""
    if len(thresholds) > MAX_THRESHOLDS:
        raise InputError(f"at most {MAX_THRESHOLDS} threshold arguments are allowed")
    if any(type(t) is not int or not 0 <= t <= SCALE for t in thresholds):
        raise InputError("threshold must be integer millionths in 0..1000000")
    thresholds = sorted(set(thresholds))
    for identity, outcome in outcomes.items():
        decision = decisions.get(identity)
        if decision is None:
            raise InputError("outcome references an unknown decision identity")
        if decision["question"] != outcome["question"]:
            raise InputError("outcome question mismatches decision")

    questions = {}
    routing = {}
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
        if thresholds:
            rows = routing.setdefault(decision["question"], [
                {"threshold_millionths": t, "acted_count": 0,
                 "acted_labeled_count": 0, "correct_count": 0} for t in thresholds
            ])
            for row in rows:
                if confidence >= row["threshold_millionths"]:
                    row["acted_count"] += 1
                    if outcome is not None and outcome["correct"] is not None:
                        row["acted_labeled_count"] += 1
                        row["correct_count"] += int(outcome["correct"])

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
        if thresholds:
            result[-1]["thresholds"] = [{
                "threshold_millionths": row["threshold_millionths"],
                "acted_count": row["acted_count"],
                "escalated_count": count - row["acted_count"],
                "acted_labeled_count": row["acted_labeled_count"],
                "acted_unknown_count": row["acted_count"] - row["acted_labeled_count"],
                "acted_label_coverage_millionths": _ratio(
                    row["acted_labeled_count"] * SCALE, row["acted_count"]),
                "acted_observed_accuracy_millionths": _ratio(
                    row["correct_count"] * SCALE, row["acted_labeled_count"]),
            } for row in routing[question]]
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
        for row in question.get("thresholds", ()):
            lines.append(
                f"  threshold={row['threshold_millionths']} "
                f"acted={row['acted_count']} escalated={row['escalated_count']} "
                f"acted_labeled={row['acted_labeled_count']} "
                f"acted_unknown={row['acted_unknown_count']} "
                f"acted_label_coverage={number(row['acted_label_coverage_millionths'])} "
                f"acted_accuracy={number(row['acted_observed_accuracy_millionths'])}"
            )
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--decisions", required=True, type=Path)
    parser.add_argument("--outcomes", required=True, type=Path)
    parser.add_argument("--format", choices=("json", "text"), default="json")
    parser.add_argument(
        "--threshold-millionths", dest="thresholds", action=_Thresholds,
        type=_threshold, default=(), metavar="INTEGER",
        help=f"descriptive confidence >= cutoff report; repeat at most {MAX_THRESHOLDS} times",
    )
    args = parser.parse_args(argv)
    try:
        decisions = read_records(args.decisions, "decisions")
        outcomes = read_records(args.outcomes, "outcomes")
        report = build_report(decisions, outcomes, args.thresholds)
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
