"""Bounded offline audit of caller-recorded acceptance; no request dispatch."""

import json
import os
import stat
import sys

from .prompt_prefix_lint import PromptPrefixState, observe_prompt_prefix

MAX_TOTAL_BYTES = 1_048_576
MAX_LINE_BYTES = 65_536
MAX_RECORDS = 4096
MAX_STREAMS = 128
MAX_STREAM_BYTES = 256
MAX_OUTPUT_BYTES = 524_288

HELP = "usage: python -m coglet_surface.prefix_audit_cli RECORDS.jsonl\n"
ERROR = "prefix audit: invalid or over-limit recording\n"


class InvalidRecording(ValueError):
    """Payload-free refusal."""


def _object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise InvalidRecording()
        result[key] = value
    return result


def _constant(_value):
    raise InvalidRecording()


def _record(raw):
    record = json.loads(raw.decode("utf-8"), object_pairs_hook=_object,
                        parse_constant=_constant)
    if type(record) is not dict or not {"stream_id", "accepted"} <= record.keys():
        raise InvalidRecording()
    if record.keys() - {"stream_id", "accepted", "system"}:
        raise InvalidRecording()
    stream = record["stream_id"]
    if type(stream) is not str or not stream or len(stream) > MAX_STREAM_BYTES:
        raise InvalidRecording()
    if len(stream.encode("utf-8")) > MAX_STREAM_BYTES:
        raise InvalidRecording()
    if type(record["accepted"]) is not bool:
        raise InvalidRecording()
    if "system" in record:
        system = record["system"]
        if type(system) is not str:
            raise InvalidRecording()
        # Validate Unicode even for rejected requests; never normalize it.
        system.encode("utf-8")
    return record


def audit(path: str) -> bytes:
    """Return a full buffered report or refuse without emitting anything.

    Only regular files are supported. Read at most each cap plus one sentinel
    byte, without buffered read-ahead. Stream IDs are never emitted: their
    first-seen 1-based ordinal is used in warnings instead.
    """
    flags = os.O_RDONLY | os.O_NONBLOCK
    fd = os.open(path, flags)
    with os.fdopen(fd, "rb", buffering=0) as source:
        if not stat.S_ISREG(os.fstat(source.fileno()).st_mode):
            raise InvalidRecording()
        total = 0
        count = 0
        line_index = 0
        streams = {}
        output = bytearray()
        while True:
            raw = source.readline(min(MAX_LINE_BYTES, MAX_TOTAL_BYTES - total) + 1)
            if not raw:
                break
            total += len(raw)
            if total > MAX_TOTAL_BYTES or len(raw) > MAX_LINE_BYTES:
                raise InvalidRecording()
            line_index += 1
            if not raw.strip():
                continue
            if count == MAX_RECORDS:
                raise InvalidRecording()
            count += 1
            record = _record(raw)
            stream = record["stream_id"]
            if stream not in streams:
                if len(streams) == MAX_STREAMS:
                    raise InvalidRecording()
                streams[stream] = (len(streams) + 1, PromptPrefixState(), None)
            ordinal, state, previous_index = streams[stream]
            system = record.get("system")
            next_state, warning = observe_prompt_prefix(state, system, record["accepted"])
            if warning is not None:
                line = (json.dumps({
                    "request_index": line_index,
                    "stream_index": ordinal,
                    "previous_request_index": previous_index,
                    "previous_sha256": warning.previous_sha256,
                    "system_sha256": warning.system_sha256,
                }, sort_keys=True, separators=(",", ":")) + "\n").encode("ascii")
                if len(output) + len(line) > MAX_OUTPUT_BYTES:
                    raise InvalidRecording()
                output.extend(line)
            if record["accepted"] and system is not None:
                previous_index = line_index
            streams[stream] = (ordinal, next_state, previous_index)
        if not count:
            raise InvalidRecording()
        return bytes(output)


def main() -> int:
    args = sys.argv[1:]
    if args == ["--help"]:
        sys.stdout.write(HELP)
        return 0
    if len(args) != 1 or args[0].startswith("-"):
        sys.stderr.write(ERROR)
        return 2
    try:
        report = audit(args[0])
    except (OSError, ValueError, TypeError, RecursionError, OverflowError):
        sys.stderr.write(ERROR)
        return 2
    sys.stdout.buffer.write(report)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
