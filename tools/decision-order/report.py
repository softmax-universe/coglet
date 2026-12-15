#!/usr/bin/env python3
"""Bounded, offline paired-order Choice evaluation; no inference or effects."""

import argparse
import json
import sys

MAX_INPUT_BYTES = 8 * 1024 * 1024
MAX_LINE_BYTES = 64 * 1024
MAX_RECORDS = 20_000
MAX_ID_BYTES = 256
MAX_CANDIDATES = 255
FIELDS = {"case_id", "order", "candidates", "expected", "choice"}


class InvalidInput(ValueError):
    """The recorded evaluation is incomplete, ambiguous, or over budget."""


def identity(value):
    """Compare exact scalar Unicode strings, without normalization/coercion."""
    if not isinstance(value, str) or not value:
        raise InvalidInput("identities must be nonempty strings")
    try:
        size = len(value.encode("utf-8", errors="strict"))
    except UnicodeEncodeError:
        raise InvalidInput("identities must contain only Unicode scalar values") from None
    if size > MAX_ID_BYTES:
        raise InvalidInput("identity byte limit exceeded")
    return value


def unique_object(items):
    result = {}
    for key, value in items:
        if key in result:
            raise InvalidInput("duplicate JSON object key")
        result[key] = value
    return result


def invalid_constant(_):
    raise InvalidInput("non-JSON numeric constant")


def validate(row):
    if not isinstance(row, dict) or row.keys() != FIELDS:
        raise InvalidInput("record must contain exactly case_id, order, candidates, expected, choice")
    identity(row["case_id"])
    if row["order"] not in ("original", "reversed"):
        raise InvalidInput("order must be original or reversed")
    candidates = row["candidates"]
    if not isinstance(candidates, list) or not 2 <= len(candidates) <= MAX_CANDIDATES:
        raise InvalidInput("candidates must be an array of 2..255 identities")
    for candidate in candidates:
        identity(candidate)
    if len(set(candidates)) != len(candidates):
        raise InvalidInput("duplicate candidate identity")
    if identity(row["expected"]) not in candidates:
        raise InvalidInput("expected identity must be a supplied legal candidate")
    if identity(row["choice"]) not in candidates:
        raise InvalidInput("unknown choice")
    return row


def fraction(numerator, denominator):
    return {"numerator": numerator, "denominator": denominator}


def report(stream):
    """Consume binary JSONL with bounded reads before JSON materialization.

    Limits count raw bytes including line endings, and every physical line is
    one record (blank lines are invalid). The stream is never written or closed.
    """
    pairs = {}
    total = count = 0
    while True:
        raw = stream.readline(min(MAX_LINE_BYTES, MAX_INPUT_BYTES - total) + 1)
        if not raw:
            break
        total += len(raw)
        if total > MAX_INPUT_BYTES:
            raise InvalidInput("input byte limit exceeded")
        if len(raw) > MAX_LINE_BYTES:
            raise InvalidInput("line byte limit exceeded")
        # Refuse the next record before parsing or retaining it.
        if count >= MAX_RECORDS:
            raise InvalidInput("record limit exceeded")
        count += 1
        try:
            row = validate(json.loads(raw.decode("utf-8", errors="strict"),
                                      object_pairs_hook=unique_object,
                                      parse_constant=invalid_constant))
        except (UnicodeDecodeError, json.JSONDecodeError, RecursionError, ValueError) as exc:
            if isinstance(exc, InvalidInput):
                raise
            raise InvalidInput("invalid UTF-8 JSON record") from None
        case = pairs.setdefault(row["case_id"], {})
        if row["order"] in case:
            raise InvalidInput("duplicate case/order record")
        case[row["order"]] = row

    original_correct = reversed_correct = both_correct = 0
    disagreements = position_following = 0
    for case in pairs.values():
        if case.keys() != {"original", "reversed"}:
            raise InvalidInput("missing order pair")
        original, reverse = case["original"], case["reversed"]
        if reverse["candidates"] != original["candidates"][::-1]:
            raise InvalidInput("paired candidates must be exact opposite orders")
        if original["expected"] != reverse["expected"]:
            raise InvalidInput("paired expected identities differ")
        a = original["choice"] == original["expected"]
        b = reverse["choice"] == reverse["expected"]
        original_correct += a
        reversed_correct += b
        both_correct += a and b
        differs = original["choice"] != reverse["choice"]
        disagreements += differs
        position_following += differs and (
            original["candidates"].index(original["choice"])
            == reverse["candidates"].index(reverse["choice"]))
    n = len(pairs)
    return {
        "case_count": n,
        "record_count": count,
        "original_accuracy": fraction(original_correct, n),
        "reversed_accuracy": fraction(reversed_correct, n),
        "worse_order_accuracy": fraction(both_correct, n),
        "disagreement_count": fraction(disagreements, n),
        "position_following_count": fraction(position_following, n),
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", help="read-only UTF-8 JSONL recorded Choice pairs")
    args = parser.parse_args(argv)
    try:
        with open(args.input, "rb") as source:
            result = report(source)
    except (OSError, InvalidInput) as exc:
        print("decision-order: " + str(exc), file=sys.stderr)
        return 2
    print(json.dumps(result, sort_keys=True, separators=(",", ":"), ensure_ascii=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
