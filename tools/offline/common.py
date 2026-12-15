"""Bounded input and deterministic report formats."""

import argparse
from contextlib import contextmanager
import json
import os
import stat


class InputError(ValueError):
    """Malformed or over-budget input."""


@contextmanager
def regular_file(path, maximum, *, kind="input must be a regular file", size="input exceeds byte limit"):
    # Refuse FIFOs/devices without blocking before the descriptor check.
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as source:
        info = os.fstat(source.fileno())
        if not stat.S_ISREG(info.st_mode):
            raise InputError(kind)
        if info.st_size > maximum:
            raise InputError(size)
        yield source


def threshold(token):
    if token.isascii() and token.isdecimal() and len(token) <= 7 and int(token) <= 1_000_000:
        return int(token)
    raise argparse.ArgumentTypeError("threshold must be integer millionths in 0..1000000")


def canonical(value, *, ascii_only=True, compact=True, indent=None):
    """Stable JSON for reports and the byte sequences covered by digests."""
    separators = (",", ":") if compact and indent is None else None
    return json.dumps(value, sort_keys=True, allow_nan=False, ensure_ascii=ascii_only,
                      separators=separators, indent=indent)


def format_json(value, **options):
    return canonical(value, **options) + "\n"


def unique_keys(error=InputError, message="duplicate JSON key"):
    """Reject duplicates at every object depth, using the report's safe diagnostic."""
    def collect(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise error(message)
            result[key] = value
        return result
    return collect


def reject_number(_):
    raise InputError("only integer JSON numbers are accepted")


def decode(raw, *, parse_int=int, parse_float=reject_number, parse_constant=reject_number,
           object_pairs_hook=unique_keys()):
    """Decode strict UTF-8, with integer-only numbers unless the schema opts in."""
    text = raw if isinstance(raw, str) else raw.decode("utf-8")
    return json.loads(text, object_pairs_hook=object_pairs_hook,
                      parse_int=parse_int, parse_float=parse_float, parse_constant=parse_constant)


def read_bytes(stream, maximum, message="input byte limit exceeded"):
    data = stream.read(maximum + 1)
    if len(data) > maximum:
        raise InputError(message)
    return data


def buffered_jsonl(stream, maximum, records, *, empty="record count outside bounds",
                   overflow="record count outside bounds", byte_error="input byte limit exceeded"):
    """Check the full input before parsing. Only LF delimits physical records."""
    data = read_bytes(stream, maximum, byte_error)
    count = data.count(b"\n") + int(bool(data) and not data.endswith(b"\n"))
    if not count:
        raise InputError(empty)
    if count > records:
        raise InputError(overflow)
    return data


def lines(stream, maximum, line_limit, record_limit=None, *, error=InputError,
          byte_error="input byte limit exceeded", line_error="line byte limit exceeded",
          record_error="record limit exceeded"):
    """Yield raw JSONL, counting terminators and probing EOF with one sentinel byte."""
    total = count = 0
    while True:
        full = record_limit is not None and count >= record_limit
        raw = stream.readline(1 if full else min(line_limit, maximum - total) + 1)
        if not raw:
            return
        if full:
            raise error(record_error)
        total += len(raw)
        if total > maximum:
            raise error(byte_error)
        if len(raw) > line_limit:
            raise error(line_error)
        count += 1
        yield raw


def integer_records(path, maximum, line_limit, record_limit, *, kind=""):
    """Validate framing and decode one integer-only decision record at a time."""
    regular = "inputs must be regular files" if kind else "input must be a regular file"
    limit = "input exceeds byte or line limit"
    with regular_file(path, maximum, kind=regular) as source:
        rows = lines(source, maximum, line_limit, record_limit, byte_error=limit,
                     line_error=limit, record_error="input exceeds record limit")
        for number, raw in enumerate(rows, 1):
            label = f"{kind} line {number}" if kind else f"line {number}"
            try:
                yield label, decode(raw)
            except (ValueError, RecursionError) as error:
                raise InputError(f"{label}: {error}") from error
