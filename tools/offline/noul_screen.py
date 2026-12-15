"""Offline, descriptive raw-P(true) screening; never chooses a threshold."""

import argparse
import json

from .common import InputError, integer_records

SCALE = 1_000_000
MAX_BYTES = 8 * 1024 * 1024
MAX_LINE_BYTES = 4096
MAX_RECORDS = 10_000
MAX_QUESTIONS = 128
MAX_THRESHOLDS = 32
FIELDS = {"case_id", "question", "p_true_millionths", "should_call"}


def _name(value):
    if type(value) is not str or not 1 <= len(value) <= 256:
        raise InputError("identities must be strings of 1..256 characters")
    if any(ord(c) < 32 or 0xD800 <= ord(c) <= 0xDFFF for c in value):
        raise InputError("identities must be printable Unicode scalar strings")


def read_records(path):
    """Read only the explicit regular file, with bounds before JSON allocation."""
    records, identities, questions = [], set(), set()
    for location, record in integer_records(path, MAX_BYTES, MAX_LINE_BYTES, MAX_RECORDS):
        try:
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
        except InputError as error:
            raise InputError(f"{location}: {error}") from error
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
