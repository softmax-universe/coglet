#!/usr/bin/env python3
"""Offline pre_expiry counterfactual; supplied counts are not provider receipts."""

import argparse
import hashlib
import json
import os
import re
import stat
import sys

MAX_FILE_BYTES = 16 * 1024 * 1024
MAX_LINE_BYTES = 8192
MAX_RECORDS = 10000
MAX_TOKENS = 1_000_000_000
MAX_TIME = 2**53 - 1
LABEL = "offline_counterfactual_supplied_token_counts_not_provider_savings"


class InvalidTrace(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise InvalidTrace(message)


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True)


def fields(value, expected):
    require(type(value) is dict and set(value) == set(expected.split()),
            "incorrect fields")


def integer(value, maximum, minimum=0):
    require(type(value) is int and minimum <= value <= maximum, "integer out of bounds")
    return value


def identity(value):
    require(type(value) is str and re.fullmatch(r"[A-Za-z0-9_.:-]{1,128}", value),
            "invalid identity (expected 1..128 ASCII identity characters)")


def bounded_int(text):
    require(len(text) <= 16, "numeric field too long")
    return int(text)


def no_duplicates(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "duplicate JSON key")
        result[key] = value
    return result


def reject_number(_):
    raise InvalidTrace("only integer JSON numbers are supported")


def decode(raw):
    # Bound parser nesting and structural work before json allocates containers.
    # Byte framing already bounds all strings/fields before decoding UTF-8.
    depth = structures = 0
    quoted = escaped = False
    for byte in raw:
        if quoted:
            if escaped:
                escaped = False
            elif byte == 92:
                escaped = True
            elif byte == 34:
                quoted = False
        elif byte == 34:
            quoted = True
        elif byte in (91, 123):
            depth += 1
            structures += 1
            require(depth <= 4 and structures <= 32, "JSON structure bound exceeded")
        elif byte in (93, 125):
            depth -= 1
    try:
        return json.loads(raw.decode("utf-8"), parse_int=bounded_int, parse_float=reject_number,
                          parse_constant=reject_number, object_pairs_hook=no_duplicates)
    except (ValueError, UnicodeError, RecursionError) as exc:
        raise InvalidTrace("invalid JSON or bounded JSON value") from exc


class Replay:
    """Constant retained policy state: one active run and scalar counters."""

    def __init__(self, ceiling_percent):
        self.ceiling_percent = ceiling_percent
        self.last_time = 0
        self.last_run = 0
        self.active = None
        self.requests = self.original = self.known_selected = 0
        self.comparable_original = self.blocked = self.warm = 0
        self.digest = hashlib.sha256()
        self.digest.update((canonical({"version": 1, "ceiling_percent": ceiling_percent})
                            + "\n").encode())

    def step(self, record):
        require(type(record) is dict, "record must be an object")
        event = record.get("event")
        if event in ("run_start", "run_end"):
            fields(record, "event time run")
        elif event == "request":
            fields(record, "event time run prefix_id prefix_tokens context_tokens "
                   "window_tokens cache_expires_at summary")
        else:
            raise InvalidTrace("unknown event")
        now = integer(record["time"], MAX_TIME)
        require(now >= self.last_time, "backwards logical time")
        self.last_time = now
        if event == "run_start":
            run = integer(record["run"], MAX_RECORDS, 1)
            require(self.active is None and run == self.last_run + 1,
                    "duplicate or out-of-order run start")
            self.active = self.last_run = run
            return {"event": event, "time": now, "run": run}
        if event == "run_end":
            run = integer(record["run"], MAX_RECORDS, 1)
            require(self.active == run, "duplicate or out-of-order run end")
            self.active = None
            return {"event": event, "time": now, "run": run}
        run = record["run"]
        if run is not None:
            integer(run, MAX_RECORDS, 1)
        require(run == self.active, "request run must match active run (null between runs)")
        identity(record["prefix_id"])
        prefix = integer(record["prefix_tokens"], MAX_TOKENS)
        context = integer(record["context_tokens"], MAX_TOKENS)
        window = integer(record["window_tokens"], MAX_TOKENS, 1)
        require(prefix <= context <= window, "prefix/context/window counts inconsistent")
        expiry = integer(record["cache_expires_at"], MAX_TIME)
        summary = record["summary"]
        if summary is not None:
            fields(summary, "id source_prefix_id tokens ready_at")
            identity(summary["id"])
            identity(summary["source_prefix_id"])
            require(summary["source_prefix_id"] == record["prefix_id"],
                    "stale summary source identity")
            require(summary["id"] != record["prefix_id"], "summary identity equals source")
            integer(summary["tokens"], MAX_TOKENS)
            integer(summary["ready_at"], MAX_TIME)
        # Integer comparison makes the exact configured ceiling unambiguous.
        hard = context * 100 >= window * self.ceiling_percent
        warm = now < expiry
        candidate = None if summary is None else context - prefix + summary["tokens"]
        usable = (summary is not None and summary["ready_at"] <= now
                  and summary["tokens"] < prefix
                  and candidate * 100 < window * self.ceiling_percent)
        selected = context
        selected_id = record["prefix_id"]
        action, reason = "preserve", "warm_prefix" if warm else "no_usable_summary"
        if self.active is not None:
            reason = "in_flight_run"
        elif warm and not hard:
            pass
        elif usable:
            selected, selected_id = candidate, summary["id"]
            action, reason = "compact", "hard_ceiling" if hard else "cache_expired"
        if hard and action != "compact":
            selected = selected_id = None
            action = "blocked_unknown"
            reason = "in_flight_run" if self.active is not None else "no_usable_summary"
        self.requests += 1
        self.original += context
        if selected is None:
            self.blocked += 1
        else:
            self.known_selected += selected
            self.comparable_original += context
        if warm and not hard and action == "preserve":
            self.warm += 1
        return {"event": event, "time": now, "run": run, "decision": action,
                "reason": reason, "original_input_tokens": context,
                "selected_input_tokens": selected, "original_prefix_id": record["prefix_id"],
                "selected_prefix_id": selected_id}

    def totals(self):
        return {"event": "aggregate", "label": LABEL, "requests": self.requests,
                "original_input_tokens": self.original,
                "selected_input_tokens": None if self.blocked else self.known_selected,
                "known_selected_input_tokens": self.known_selected,
                "comparable_original_input_tokens": self.comparable_original,
                "blocked_unknown_requests": self.blocked,
                "warm_prefix_preservations": self.warm,
                "ceiling_percent": self.ceiling_percent,
                "replay_sha256": self.digest.hexdigest()}


def records(path):
    """Yield bounded decoded records and original bytes; validate framing through EOF."""
    # Reject devices/FIFOs before open (nonblocking also closes the replacement race).
    require(stat.S_ISREG(os.stat(path).st_mode), "trace must be a regular file")
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as source:
        info = os.fstat(source.fileno())
        require(stat.S_ISREG(info.st_mode), "trace must be a regular file")
        require(info.st_size <= MAX_FILE_BYTES, "file byte bound exceeded")
        total = count = 0
        while True:
            raw = source.readline(MAX_LINE_BYTES + 1)
            if not raw:
                break
            count += 1
            total += len(raw)
            require(len(raw) <= MAX_LINE_BYTES, "line byte bound exceeded")
            require(total <= MAX_FILE_BYTES, "file byte bound exceeded")
            require(count <= MAX_RECORDS, "record count bound exceeded")
            try:
                record = decode(raw)
            except InvalidTrace as exc:
                raise InvalidTrace("line %d: %s" % (count, exc)) from exc
            yield count, raw, record
        require(count > 0, "empty trace")


def replay(path, ceiling_percent, output):
    policy = Replay(ceiling_percent)
    for count, raw, record in records(path):
        try:
            decision = policy.step(record)
        except InvalidTrace as exc:
            raise InvalidTrace("line %d: %s" % (count, exc)) from exc
        decision["line"] = count
        decision["label"] = LABEL
        encoded = canonical(decision)
        # Length framing binds raw audit bytes and decisions, including whitespace.
        for value in (raw, encoded.encode()):
            policy.digest.update(len(value).to_bytes(8, "big"))
            policy.digest.update(value)
        output.write(encoded + "\n")
    require(policy.active is None, "unterminated run")
    output.write(canonical(policy.totals()) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", help="normalized JSONL regular file (read-only)")
    parser.add_argument("--ceiling-percent", type=int, default=90,
                        choices=range(1, 101), metavar="1..100")
    args = parser.parse_args()
    try:
        replay(args.trace, args.ceiling_percent, sys.stdout)
    except (InvalidTrace, OSError) as exc:
        # Do not echo trace contents, identities or OS paths into diagnostics.
        message = str(exc) if isinstance(exc, InvalidTrace) else "cannot read trace"
        print("context-replay: " + message, file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
