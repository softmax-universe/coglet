#!/usr/bin/env python3
"""Offline weighted comparison of caller-normalized atomic Score/Noul values."""

import argparse
import json
import re
import sys

SCALE = 1_000_000
MAX_CONFIG_BYTES = 64 * 1024
MAX_INPUT_BYTES = 4 * 1024 * 1024
MAX_QUESTIONS = 64
MAX_WEIGHT = 1_000_000
MAX_RECORDS = 10_000
MAX_CASES = 1_000
MAX_CANDIDATES = 256
IDENTITY = re.compile(r"[A-Za-z0-9_.:-]{1,128}\Z")


class InputError(ValueError):
    """Refuse the entire input, without a partial comparison."""


def _object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise InputError("duplicate JSON key")
        result[key] = value
    return result


def _not_integer(value):
    raise InputError("only integer JSON numbers are accepted")


def _decode(data):
    try:
        return json.loads(data.decode("utf-8"), object_pairs_hook=_object,
                          parse_float=_not_integer, parse_constant=_not_integer)
    except (UnicodeError, ValueError, RecursionError) as exc:
        if isinstance(exc, InputError):
            raise
        raise InputError("invalid UTF-8 or JSON") from exc


def _read(stream, limit):
    data = stream.read(limit + 1)
    if len(data) > limit:
        raise InputError("input byte limit exceeded")
    return data


def _identity(value):
    return isinstance(value, str) and IDENTITY.fullmatch(value) is not None


def _fields(value, names):
    return isinstance(value, dict) and set(value) == set(names)


def validate_config(config):
    if not _fields(config, ("questions",)):
        raise InputError("config must contain exactly questions")
    questions = config["questions"]
    if not isinstance(questions, dict) or not 1 <= len(questions) <= MAX_QUESTIONS:
        raise InputError("question count outside bounds")
    for name, question in questions.items():
        if not _identity(name) or not _fields(question, ("kind", "weight", "orientation")):
            raise InputError("invalid question name or fields")
        if question["kind"] not in ("score", "noul"):
            raise InputError("question kind must be score or noul")
        if question["orientation"] not in ("higher", "lower"):
            raise InputError("orientation must be higher or lower")
        weight = question["weight"]
        if type(weight) is not int or not 0 <= weight <= MAX_WEIGHT:
            raise InputError("weight must be a bounded nonnegative integer")
    if not any(question["weight"] > 0 for question in questions.values()):
        raise InputError("at least one weight must be positive")
    return questions


def load_config(stream):
    config = _decode(_read(stream, MAX_CONFIG_BYTES))
    validate_config(config)
    return config


def load_records(stream):
    data = _read(stream, MAX_INPUT_BYTES)
    count = data.count(b"\n") + int(bool(data) and not data.endswith(b"\n"))
    if not 1 <= count <= MAX_RECORDS:
        raise InputError("record count outside bounds")
    lines = data.split(b"\n")
    if data.endswith(b"\n"):
        lines.pop()
    records = [_decode(line) for line in lines]
    if any(not _fields(record, ("case_id", "candidate_id", "answers")) for record in records):
        raise InputError("record must have exactly case_id, candidate_id, answers")
    return records


def evaluate(config, records):
    """Return exact weighted totals and competition ranks; never choose an action.

    Display means are rounded half up to integer millionths. Ranking uses only
    the unrounded numerator (all candidates share the same denominator).
    """
    questions = validate_config(config)
    weight_sum = sum(question["weight"] for question in questions.values())
    if not isinstance(records, list) or not 1 <= len(records) <= MAX_RECORDS:
        raise InputError("record count outside bounds")
    cases = {}
    for record in records:
        if not _fields(record, ("case_id", "candidate_id", "answers")):
            raise InputError("record must have exactly case_id, candidate_id, answers")
        case_id, candidate_id = record["case_id"], record["candidate_id"]
        if not _identity(case_id) or not _identity(candidate_id):
            raise InputError("invalid case_id or candidate_id")
        answers = record["answers"]
        if not isinstance(answers, dict) or set(answers) != set(questions):
            raise InputError("answers must match the exact configured question set")
        total = 0
        for name, question in questions.items():
            value = answers[name]
            if type(value) is not int or not 0 <= value <= SCALE:
                raise InputError("answers must be integer millionths in 0..1000000")
            oriented = value if question["orientation"] == "higher" else SCALE - value
            total += question["weight"] * oriented
        candidates = cases.setdefault(case_id, {})
        if candidate_id in candidates:
            raise InputError("duplicate case_id/candidate_id")
        candidates[candidate_id] = total
        if len(candidates) > MAX_CANDIDATES or len(cases) > MAX_CASES:
            raise InputError("case or candidate count outside bounds")

    rows = []
    for case_id, candidates in sorted(cases.items()):
        ranked = []
        previous = None
        rank = 0
        for index, (candidate_id, total) in enumerate(
                sorted(candidates.items(), key=lambda item: (-item[1], item[0])), 1):
            if total != previous:
                rank = index
            ranked.append({"candidate_id": candidate_id, "rank": rank,
                           "weighted_total": total,
                           "rounded_millionths": (2 * total + weight_sum) // (2 * weight_sum)})
            previous = total
        rows.append({"case_id": case_id, "candidates": ranked})
    return {"scale": SCALE, "weight_sum": weight_sum, "cases": rows}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", help="UTF-8 JSONL file, or - for stdin")
    parser.add_argument("--config", required=True, help="explicit UTF-8 JSON config file")
    args = parser.parse_args(argv)
    try:
        with open(args.config, "rb") as stream:
            config = load_config(stream)
        if args.input == "-":
            records = load_records(sys.stdin.buffer)
        else:
            with open(args.input, "rb") as stream:
                records = load_records(stream)
        report = evaluate(config, records)
    except (OSError, InputError) as exc:
        print(f"decision-composite: {exc}", file=sys.stderr)
        return 2
    print(json.dumps(report, sort_keys=True, ensure_ascii=True, allow_nan=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
