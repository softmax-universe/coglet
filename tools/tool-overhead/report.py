#!/usr/bin/env python3
"""Offline supplied-count tool catalog accounting; no provider measurements."""
import argparse
import hashlib
import json
import os
import re
import stat
import sys

MAX_FILE_BYTES = 8 * 1024 * 1024
MAX_RECORD_BYTES = 64 * 1024
MAX_REQUESTS = 10000
MAX_TOOLS = 128
MAX_INVOCATIONS = 256
MAX_IDENTITIES = 10000
MAX_TIME = 9007199254740991
MAX_TOKENS = 1000000000
ID = re.compile(r"[A-Za-z0-9_.:-]{1,128}\Z")


class Invalid(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise Invalid(message)


def fields(value, names):
    require(type(value) is dict and set(value) == set(names.split()),
            "missing or unknown fields")


def identity(value):
    require(type(value) is str and ID.fullmatch(value), "invalid identity")
    return value


def integer(value, maximum):
    require(type(value) is int and 0 <= value <= maximum, "invalid integer")
    return value


def pairs(items):
    result = {}
    for key, value in items:
        require(key not in result, "duplicate JSON field")
        result[key] = value
    return result


def constant(_):
    raise Invalid("non-finite JSON number")


def records(path):
    # Nonblocking open prevents a mistakenly supplied FIFO from hanging the CLI.
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as source:
        info = os.fstat(source.fileno())
        require(stat.S_ISREG(info.st_mode), "input must be a regular file")
        require(info.st_size <= MAX_FILE_BYTES, "file byte limit exceeded")
        total = 0
        digest = hashlib.sha256()
        while True:
            raw = source.readline(MAX_RECORD_BYTES + 1)
            if not raw:
                break
            total += len(raw)
            require(total <= MAX_FILE_BYTES, "file byte limit exceeded")
            require(len(raw) <= MAX_RECORD_BYTES, "record byte limit exceeded")
            digest.update(raw)
            yield (json.loads(raw.decode("utf-8"), object_pairs_hook=pairs,
                              parse_constant=constant), None)
        yield (None, digest.hexdigest())


def report(path, start, end):
    require(start < end, "start must be less than end")
    stream = records(path)
    header, _ = next(stream)
    fields(header, "type version scope_id token_count_basis")
    require(header["type"] == "metadata" and type(header["version"]) is int
            and header["version"] == 1, "unsupported metadata/version")
    identity(header["scope_id"])
    identity(header["token_count_basis"])
    requests = set()
    invocation_ids = set()
    counts = {}
    rows = {}
    last_time = -1
    selected = 0
    digest = None
    for record, terminal_digest in stream:
        if terminal_digest is not None:
            digest = terminal_digest
            break
        fields(record, "type request_id time catalog_complete invocations_complete tools invocations")
        require(record["type"] == "request", "expected request")
        request_id = identity(record["request_id"])
        require(request_id not in requests, "duplicate request identity")
        requests.add(request_id)
        require(len(requests) <= MAX_REQUESTS, "request limit exceeded")
        time = integer(record["time"], MAX_TIME)
        require(time >= last_time, "request times must be nondecreasing")
        last_time = time
        require(record["catalog_complete"] is True
                and record["invocations_complete"] is True, "incomplete request")
        tools, invocations = record["tools"], record["invocations"]
        require(type(tools) is list and len(tools) <= MAX_TOOLS, "tool limit/type")
        require(type(invocations) is list and len(invocations) <= MAX_INVOCATIONS,
                "invocation limit/type")
        catalog = {}
        used = {}
        for tool in tools:
            fields(tool, "tool_id schema_tokens")
            tool_id = identity(tool["tool_id"])
            tokens = integer(tool["schema_tokens"], MAX_TOKENS)
            require(tool_id not in catalog, "duplicate catalog tool")
            require(tool_id not in counts or counts[tool_id] == tokens,
                    "schema count changed for stable tool identity")
            counts[tool_id] = tokens
            require(len(counts) <= MAX_IDENTITIES, "distinct tool limit exceeded")
            catalog[tool_id] = tokens
        for invocation in invocations:
            fields(invocation, "invocation_id tool_id")
            invocation_id = identity(invocation["invocation_id"])
            tool_id = identity(invocation["tool_id"])
            require(invocation_id not in invocation_ids, "duplicate invocation identity")
            invocation_ids.add(invocation_id)
            require(tool_id in catalog, "invocation tool absent from catalog")
            used[tool_id] = used.get(tool_id, 0) + 1
        if not start <= time < end:
            continue
        selected += 1
        for tool_id, tokens in catalog.items():
            row = rows.setdefault(tool_id, {
                "tool_id": tool_id, "schema_tokens": tokens, "exposures": 0,
                "invocations": 0, "requests_with_invocation": 0,
                "unused_exposures": 0, "supplied_schema_tokens": 0,
                "unused_supplied_schema_tokens": 0})
            row["exposures"] += 1
            row["invocations"] += used.get(tool_id, 0)
            row["requests_with_invocation"] += int(tool_id in used)
            row["unused_exposures"] += int(tool_id not in used)
            row["supplied_schema_tokens"] += tokens
            if tool_id not in used:
                row["unused_supplied_schema_tokens"] += tokens
    require(digest is not None and requests, "input needs at least one request")
    ordered = [rows[key] for key in sorted(rows)]
    total_keys = ("exposures", "invocations", "requests_with_invocation",
                  "unused_exposures", "supplied_schema_tokens",
                  "unused_supplied_schema_tokens")
    return {
        "version": 1, "input_sha256": digest,
        "scope_id": header["scope_id"], "token_count_basis": header["token_count_basis"],
        "window": {"start_inclusive": start, "end_exclusive": end},
        "validated_requests": len(requests), "selected_requests": selected,
        "accounting_basis": "caller_supplied_schema_token_counts",
        "measured_provider_savings": None,
        "tools": ordered,
        "totals": {key: sum(row[key] for row in ordered) for key in total_keys}}


def time_arg(text):
    try:
        require(re.fullmatch(r"[0-9]{1,16}", text), "invalid time argument")
        return integer(int(text), MAX_TIME)
    except Invalid as error:
        raise argparse.ArgumentTypeError(str(error)) from error


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", help="explicit normalized UTF-8 JSONL regular file")
    parser.add_argument("--start", required=True, type=time_arg, help="inclusive logical time")
    parser.add_argument("--end", required=True, type=time_arg, help="exclusive logical time")
    args = parser.parse_args()
    try:
        result = report(args.input, args.start, args.end)
    except (OSError, ValueError, RecursionError, StopIteration):
        # Never echo input fragments, file contents, or decoder exception excerpts.
        print("tool-overhead: invalid, incomplete, inconsistent, or oversized input", file=sys.stderr)
        return 2
    print(json.dumps(result, sort_keys=True, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    sys.exit(main())
