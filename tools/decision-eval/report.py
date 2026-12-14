#!/usr/bin/env python3
"""Offline paired-order decision scoring; no provider or runtime integration."""

import argparse
import json
import sys

MAX_INPUT_BYTES = 4 * 1024 * 1024
MAX_RECORDS = 10_000
FIELDS = {"case_id", "order", "candidates", "correct", "choice"}
ORDERS = ("forward", "reverse")


class InputError(ValueError):
    """The entire input is refused; no partial report is usable."""


def _object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise InputError("duplicate JSON key")
        result[key] = value
    return result


def _nonfinite(value):
    raise InputError("nonfinite JSON number")


def _float(value):
    # JSON's valid number grammar can still overflow Python's binary float.
    import math

    result = float(value)
    if not math.isfinite(result):
        raise InputError("nonfinite JSON number")
    return result


def _label(value):
    return (isinstance(value, str) and 0 < len(value) <= 128
            and not value.isspace()
            and not any(0xD800 <= ord(char) <= 0xDFFF for char in value))


def load_records(stream):
    """Bound bytes and physical record count before decoding/parsing records.

    Input is UTF-8 JSONL, one object per line, with an optional final newline.
    Blank lines are not records and are refused rather than silently dropped.
    """
    data = stream.read(MAX_INPUT_BYTES + 1)
    if len(data) > MAX_INPUT_BYTES:
        raise InputError("input byte limit exceeded")
    count = data.count(b"\n") + (1 if data and not data.endswith(b"\n") else 0)
    if not count:
        raise InputError("input must contain paired records")
    if count > MAX_RECORDS:
        raise InputError("record limit exceeded")
    try:
        text = data.decode("utf-8")
        records = []
        # Split only on LF: other Unicode line separators can be valid in labels.
        for number, line in enumerate(text.split("\n"), 1):
            if number > count:  # optional final newline
                break
            if not line.strip():
                raise InputError("blank record")
            record = json.loads(line, object_pairs_hook=_object,
                                parse_constant=_nonfinite, parse_float=_float)
            if not isinstance(record, dict) or set(record) != FIELDS:
                raise InputError("record must have exactly the documented fields")
            records.append(record)
        return records
    except (UnicodeError, json.JSONDecodeError, RecursionError, ValueError) as exc:
        if isinstance(exc, InputError):
            raise
        raise InputError("invalid UTF-8 or JSON record") from exc


def evaluate(records):
    """Validate all records/pairs, then return a deterministic label-based report."""
    cases = {}
    for record in records:
        case_id, order = record["case_id"], record["order"]
        candidates = record["candidates"]
        if not _label(case_id) or order not in ORDERS:
            raise InputError("invalid case_id or order")
        if (not isinstance(candidates, list) or len(candidates) < 2
                or not all(_label(label) for label in candidates)
                or len(set(candidates)) != len(candidates)):
            raise InputError("candidates must be distinct nonempty stable labels")
        if (not _label(record["choice"]) or record["choice"] not in candidates
                or not _label(record["correct"]) or record["correct"] not in candidates):
            raise InputError("choice and correct must be offered candidate labels")
        pair = cases.setdefault(case_id, {})
        if order in pair:
            raise InputError("duplicate case/order")
        pair[order] = record

    if not cases:
        raise InputError("input must contain paired records")
    rows = []
    for case_id, pair in sorted(cases.items()):
        if set(pair) != set(ORDERS):
            raise InputError("incomplete pair")
        forward, reverse = pair["forward"], pair["reverse"]
        if (forward["candidates"] != list(reversed(reverse["candidates"]))
                or forward["correct"] != reverse["correct"]):
            raise InputError("mismatched pair: reverse candidates or correct label changed")
        choices = [pair[order]["choice"] for order in ORDERS]
        correctness = [choice == forward["correct"] for choice in choices]
        rows.append({"case_id": case_id, "choices": dict(zip(ORDERS, choices)),
                     "correct": forward["correct"],
                     "correctness": dict(zip(ORDERS, correctness)),
                     "worse_correct": min(correctness),
                     "disagreement": choices[0] != choices[1]})
    correct = sum(row["worse_correct"] for row in rows)
    return {"cases": rows, "summary": {
        "records": 2 * len(rows), "cases": len(rows), "complete_pairs": len(rows),
        "forward_records": len(rows), "reverse_records": len(rows),
        "worse_correct_cases": correct, "worse_accuracy": correct / len(rows),
        "disagreements": sum(row["disagreement"] for row in rows)}}


def render_text(report):
    summary = report["summary"]
    lines = [f"complete_pairs: {summary['complete_pairs']}",
             f"records: {summary['records']} (forward={summary['forward_records']}, "
             f"reverse={summary['reverse_records']})",
             f"worse_correct_cases: {summary['worse_correct_cases']}/{summary['cases']}",
             f"disagreements: {summary['disagreements']}"]
    for row in report["cases"]:
        # JSON escaping keeps labels from injecting lines into text reports.
        lines.append(f"case {json.dumps(row['case_id'], ensure_ascii=True)}: "
                     f"worse_correct={int(row['worse_correct'])} "
                     f"disagreement={int(row['disagreement'])} "
                     f"choices={json.dumps(row['choices'], sort_keys=True, ensure_ascii=True)}")
    return "\n".join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", help="UTF-8 JSONL file, or - for stdin")
    parser.add_argument("--format", choices=("json", "text"), default="json")
    args = parser.parse_args(argv)
    try:
        if args.input == "-":
            records = load_records(sys.stdin.buffer)
        else:
            with open(args.input, "rb") as stream:
                records = load_records(stream)
        report = evaluate(records)
    except (OSError, InputError) as exc:
        print(f"decision-eval: {exc}", file=sys.stderr)
        return 2
    print(json.dumps(report, sort_keys=True, ensure_ascii=True, allow_nan=False)
          if args.format == "json" else render_text(report))
    return 0


if __name__ == "__main__":
    sys.exit(main())
