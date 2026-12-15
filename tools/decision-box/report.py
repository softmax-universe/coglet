#!/usr/bin/env python3
"""Exact, bounded offline localization evaluation; no providers or images read."""

import argparse
import hashlib
import json
import os
import stat
import sys
from fractions import Fraction

SCALE = 1_000_000
MAX_DIMENSION = 2**31 - 1
MAX_BYTES = 4 * 1024 * 1024
MAX_LINE_BYTES = 16 * 1024
MAX_RECORDS = 10_000
MAX_THRESHOLDS = 32


class InputError(ValueError):
    """Invalid input; the CLI emits no partial report."""


def _pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise InputError("duplicate JSON key")
        result[key] = value
    return result


def _integer(token):
    # Bound conversion work as well as values, including on older Python.
    if len(token.lstrip("-")) > 10:
        raise InputError("integer token exceeds 10 digits")
    return int(token)


def _no_float(_token):
    raise InputError("only integer JSON numbers are accepted")


def _fields(value, fields):
    if type(value) is not dict or set(value) != set(fields):
        raise InputError("missing or unknown fields")


def _bounded_int(value, low, high):
    if type(value) is not int or not low <= value <= high:
        raise InputError("integer outside permitted range")
    return value


def _box(value, width, height):
    if type(value) is not list or len(value) != 4:
        raise InputError("box must be four integer edges")
    left, top, right, bottom = value
    for edge, limit in zip(value, (width, height, width, height)):
        _bounded_int(edge, 0, limit)
    if left >= right or top >= bottom:
        raise InputError("box must have positive area and ordered edges")
    return value


def validate_record(record):
    _fields(record, ("record_id", "width", "height", "ground_truth", "prediction"))
    identity = record["record_id"]
    if (type(identity) is not str or not 1 <= len(identity) <= 128
            or not identity.strip()
            or any(ord(c) < 32 or ord(c) == 127 or 0xD800 <= ord(c) <= 0xDFFF
                   for c in identity)):
        raise InputError("invalid record identity")
    width = _bounded_int(record["width"], 1, MAX_DIMENSION)
    height = _bounded_int(record["height"], 1, MAX_DIMENSION)
    _box(record["ground_truth"], width, height)
    prediction = record["prediction"]
    if prediction is None:
        return record  # Explicitly missing, distinct from abstention.
    if type(prediction) is not dict:
        raise InputError("prediction must be null or a status object")
    if prediction.get("status") == "abstained":
        _fields(prediction, ("status",))
    elif prediction.get("status") == "predicted":
        _fields(prediction, ("status", "box", "confidence_millionths"))
        _box(prediction["box"], width, height)
        _bounded_int(prediction["confidence_millionths"], 0, SCALE)
    else:
        raise InputError("invalid prediction status")
    return record


def read_records(source):
    """Read a bounded binary stream, validating all records before returning."""
    data = source.read(MAX_BYTES + 1)
    if len(data) > MAX_BYTES:
        raise InputError("input exceeds byte limit")
    # LF is the only record delimiter; accept CRLF and a final line without LF.
    count = data.count(b"\n") + int(bool(data) and not data.endswith(b"\n"))
    if not 1 <= count <= MAX_RECORDS:
        raise InputError("input must contain 1..10000 records")
    lines = data.split(b"\n")
    if data.endswith(b"\n"):
        lines.pop()
    records = {}
    for number, line in enumerate(lines, 1):
        if len(line) + int(number < count or data.endswith(b"\n")) > MAX_LINE_BYTES:
            raise InputError(f"line {number}: line exceeds byte limit")
        try:
            record = json.loads(line.decode("utf-8"), object_pairs_hook=_pairs,
                                parse_int=_integer, parse_float=_no_float,
                                parse_constant=_no_float)
            validate_record(record)
            if record["record_id"] in records:
                raise InputError("repeated record identity")
        except (ValueError, UnicodeError, RecursionError) as error:
            # Never echo the supplied JSON, identities, paths or parser excerpts.
            raise InputError(f"line {number}: invalid or duplicate record") from error
        records[record["record_id"]] = record
    return records, {"sha256": hashlib.sha256(data).hexdigest(),
                     "bytes": len(data), "records": count}


def iou(first, second):
    """Exact IoU for validated positive-area half-open pixel boxes."""
    intersection = (max(0, min(first[2], second[2]) - max(first[0], second[0]))
                    * max(0, min(first[3], second[3]) - max(first[1], second[1])))
    area = lambda box: (box[2] - box[0]) * (box[3] - box[1])
    return Fraction(intersection, area(first) + area(second) - intersection)


def _fraction(value):
    if value is None:
        return None
    return {"numerator": value.numerator, "denominator": value.denominator}


def _rate(numerator, denominator):
    return _fraction(Fraction(numerator, denominator)) if denominator else None


def evaluate(records, basis, confidence_thresholds, iou_threshold):
    """Thresholds are caller supplied; equality selects and succeeds."""
    if not 1 <= len(confidence_thresholds) <= MAX_THRESHOLDS:
        raise InputError("supply 1..32 confidence thresholds")
    for threshold in confidence_thresholds:
        _bounded_int(threshold, 0, SCALE)
    _bounded_int(iou_threshold, 0, SCALE)
    rows = []
    predictions = []
    abstained = missing = 0
    for identity, record in sorted(records.items()):
        prediction = record["prediction"]
        if prediction is None:
            missing += 1
            status, overlap = "missing", None
        elif prediction["status"] == "abstained":
            abstained += 1
            status, overlap = "abstained", None
        else:
            status = "predicted"
            overlap = iou(prediction["box"], record["ground_truth"])
            predictions.append((prediction["confidence_millionths"], overlap))
        rows.append({"record_id": identity, "status": status, "iou": _fraction(overlap)})
    routes = []
    total = len(records)
    for threshold in sorted(set(confidence_thresholds)):
        selected = [overlap for confidence, overlap in predictions if confidence >= threshold]
        successes = sum(overlap * SCALE >= iou_threshold for overlap in selected)
        routes.append({"confidence_threshold_millionths": threshold,
                       "selected": len(selected), "not_selected": total - len(selected),
                       "coverage": _rate(len(selected), total),
                       "localization_successes": successes,
                       "localization_failures": len(selected) - successes,
                       "localization_success_among_selected": _rate(successes, len(selected)),
                       "mean_iou_among_selected": _fraction(
                           sum(selected, Fraction()) / len(selected) if selected else None)})
    return {"schema_version": 1, "input": basis,
            "coordinate_convention": "integer-pixels-xyxy-half-open",
            "iou_threshold_millionths": iou_threshold,
            "summary": {"records": total, "predicted": len(predictions),
                        "abstained": abstained, "missing": missing},
            "routing": routes, "records": rows}


def _threshold(token):
    # Decimal integer millionths only; no float conversion, signs or whitespace.
    if not token.isascii() or not token.isdecimal() or len(token) > 7:
        raise argparse.ArgumentTypeError("threshold must be integer millionths in 0..1000000")
    value = int(token)
    if not 0 <= value <= SCALE:
        raise argparse.ArgumentTypeError("threshold must be integer millionths in 0..1000000")
    return value


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", help="caller-supplied regular UTF-8 JSONL file, or - for stdin")
    parser.add_argument("--confidence-threshold-millionths", type=_threshold, action="append",
                        required=True, help="repeat for up to 32 supplied routing thresholds")
    parser.add_argument("--iou-threshold-millionths", type=_threshold, required=True)
    args = parser.parse_args(argv)
    try:
        if len(args.confidence_threshold_millionths) > MAX_THRESHOLDS:
            raise InputError("too many confidence thresholds")
        if args.input == "-":
            records, basis = read_records(sys.stdin.buffer)
        else:
            # Refuse FIFOs/devices without blocking on their open/read paths.
            fd = os.open(args.input, os.O_RDONLY | os.O_NONBLOCK)
            with os.fdopen(fd, "rb") as source:
                info = os.fstat(source.fileno())
                if not stat.S_ISREG(info.st_mode) or info.st_size > MAX_BYTES:
                    raise InputError("input must be a bounded regular file")
                records, basis = read_records(source)
        result = evaluate(records, basis, args.confidence_threshold_millionths,
                          args.iou_threshold_millionths)
    except (InputError, OSError):
        print("error: invalid, unreadable or over-limit input; no report produced", file=sys.stderr)
        return 2
    # Only this standalone CLI changes the interpreter's decimal-output guard.
    # Exact aggregate fractions can exceed its default 4300 digits even though
    # every input integer is bounded by _integer. Do this after full validation,
    # restore the process setting, and keep all JSON input conversions guarded.
    old_limit = sys.get_int_max_str_digits() if hasattr(sys, "get_int_max_str_digits") else None
    try:
        if old_limit is not None:
            sys.set_int_max_str_digits(0)
        output = json.dumps(result, ensure_ascii=True, sort_keys=True, separators=(",", ":"))
    finally:
        if old_limit is not None:
            sys.set_int_max_str_digits(old_limit)
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
