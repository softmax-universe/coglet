#!/usr/bin/env python3
"""Offline, descriptive raw-P(true) screening; never chooses a threshold."""

import argparse
import json
import os
import stat
import sys

SCALE = 1_000_000
MAX_BYTES = 8 * 1024 * 1024
MAX_LINE_BYTES = 4096
MAX_RECORDS = 10_000
MAX_QUESTIONS = 128
MAX_THRESHOLDS = 32
FIELDS = {"case_id", "question", "p_true_millionths", "should_call"}


class InputError(ValueError):
    """Invalid input; no partial report is published."""


def _pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise InputError("duplicate JSON key")
        result[key] = value
    return result


def _reject_number(_value):
    raise InputError("only integer JSON numbers are accepted")


def _name(value):
    if type(value) is not str or not 1 <= len(value) <= 256:
        raise InputError("identities must be strings of 1..256 characters")
    if any(ord(c) < 32 or 0xD800 <= ord(c) <= 0xDFFF for c in value):
        raise InputError("identities must be printable Unicode scalar strings")


def read_records(path):
    """Read only the explicit regular file, with bounds before JSON allocation."""
    records, identities, questions = [], set(), set()
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as source:
        info = os.fstat(source.fileno())
        if not stat.S_ISREG(info.st_mode):
            raise InputError("input must be a regular file")
        if info.st_size > MAX_BYTES:
            raise InputError("input exceeds byte limit")
        used = 0
        while True:
            # One sentinel byte detects overflow, without unbounded readline/read.
            line = source.readline(min(MAX_LINE_BYTES, MAX_BYTES - used) + 1)
            if not line:
                break
            used += len(line)
            if used > MAX_BYTES or len(line) > MAX_LINE_BYTES:
                raise InputError("input exceeds byte or line limit")
            if len(records) >= MAX_RECORDS:
                raise InputError("input exceeds record limit")
            try:
                record = json.loads(line.decode("utf-8"), object_pairs_hook=_pairs,
                                    parse_float=_reject_number,
                                    parse_constant=_reject_number)
                if type(record) is not dict or set(record) != FIELDS:
                    raise InputError("record has missing or unknown fields")
                _name(record["case_id"])
                _name(record["question"])
                p = record["p_true_millionths"]
                if type(p) is not int or not 0 <= p <= SCALE:
                    raise InputError("p_true_millionths must be integer 0..1000000")
                label = record["should_call"]
                if label is not None and type(label) is not bool:
                    raise InputError("should_call must be true, false, or null")
                if record["case_id"] in identities:
                    raise InputError("duplicate case_id")
                if record["question"] not in questions and len(questions) >= MAX_QUESTIONS:
                    raise InputError("input exceeds question limit")
            except (ValueError, UnicodeError, RecursionError) as error:
                raise InputError(f"line {len(records) + 1}: {error}") from error
            identities.add(record["case_id"])
            questions.add(record["question"])
            records.append(record)
    return records


def validate_thresholds(thresholds):
    if not 1 <= len(thresholds) <= MAX_THRESHOLDS:
        raise InputError("supply 1..32 thresholds")
    if any(type(t) is not int or not 0 <= t <= SCALE for t in thresholds):
        raise InputError("thresholds must be integer millionths in 0..1000000")
    if len(set(thresholds)) != len(thresholds):
        raise InputError("duplicate threshold")
    return sorted(thresholds)


def _rate(numerator, denominator):
    """Millionths rounded nearest, ties upward; undefined is null."""
    return ((2 * numerator * SCALE + denominator) // (2 * denominator)
            if denominator else None)


def build_report(records, thresholds):
    """Aggregate validated records per question, never pooled across questions."""
    thresholds = validate_thresholds(thresholds)
    groups = {}
    for record in records:
        groups.setdefault(record["question"], []).append(record)
    questions = []
    for question, cases in sorted(groups.items()):
        total = len(cases)
        positives = sum(r["should_call"] is True for r in cases)
        negatives = sum(r["should_call"] is False for r in cases)
        labeled = positives + negatives
        rows = []
        for threshold in thresholds:
            calls = false_skips = unnecessary = labeled_calls = 0
            for r in cases:
                call = r["p_true_millionths"] >= threshold
                calls += call
                labeled_calls += call and r["should_call"] is not None
                false_skips += not call and r["should_call"] is True
                unnecessary += call and r["should_call"] is False
            rows.append({
                "threshold_millionths": threshold,
                "call_count": calls, "skip_count": total - calls,
                "labeled_count": labeled, "unknown_count": total - labeled,
                "labeled_call_count": labeled_calls,
                "labeled_skip_count": labeled - labeled_calls,
                "should_call_count": positives, "should_skip_count": negatives,
                "coverage_millionths": _rate(labeled, total),
                "false_skip_count": false_skips,
                "unnecessary_call_count": unnecessary,
                "false_skip_rate_millionths": _rate(false_skips, positives),
                "unnecessary_call_rate_millionths": _rate(unnecessary, negatives),
                "accuracy_millionths": _rate(labeled - false_skips - unnecessary, labeled),
            })
        questions.append({"question": question, "sample_count": total, "thresholds": rows})
    return {"report_version": 1, "scale": SCALE, "questions": questions}


def render_json(report):
    return json.dumps(report, sort_keys=True, ensure_ascii=True, separators=(",", ":")) + "\n"


def render_text(report):
    lines = ["Offline Noul screen comparison (call iff raw p_true >= threshold)",
             "Rates: integer millionths; undefined=null; no threshold recommendation."]
    for group in report["questions"]:
        lines.append("question=" + json.dumps(group["question"], ensure_ascii=True))
        lines.append("sample_count=" + str(group["sample_count"]))
        for row in group["thresholds"]:
            lines.append(" ".join(f"{key}={json.dumps(row[key])}" for key in sorted(row)))
    return "\n".join(lines) + "\n"


class ThresholdAction(argparse.Action):
    def __call__(self, parser, namespace, value, option_string=None):
        values = getattr(namespace, self.dest) or []
        if len(values) >= MAX_THRESHOLDS:
            raise InputError("too many thresholds")
        if not value.isascii() or not value.isdecimal() or len(value) > 7:
            raise InputError("threshold must be decimal integer millionths")
        values.append(int(value))
        setattr(namespace, self.dest, values)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", required=True, help="explicit local JSONL file")
    parser.add_argument("--threshold", required=True, action=ThresholdAction,
                        help="integer millionths; repeat 1..32 times")
    parser.add_argument("--format", choices=("json", "text"), default="json")
    try:
        args = parser.parse_args(argv)
        thresholds = validate_thresholds(args.threshold)
        report = build_report(read_records(args.input), thresholds)
        output = render_json(report) if args.format == "json" else render_text(report)
    except (InputError, OSError, ValueError, RecursionError) as error:
        print(f"noul-screen: {error}", file=sys.stderr)
        return 2
    sys.stdout.write(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
