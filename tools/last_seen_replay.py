"""Bounded offline consumer of the shipped Python last-seen SDK.

Run from the repository root: python3 -m tools.last_seen_replay recording.jsonl
See tools/last-seen-replay.md for the frozen command schema and limits.
"""
from __future__ import annotations

import argparse
from dataclasses import asdict
import json
import os
from pathlib import Path
import stat
import sys

# Use the repository SDK, not a second implementation or an installed version.
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'sdk' / 'surface-python'))
from coglet_surface.last_seen import LastSeenTable  # noqa: E402

MAX_INPUT_BYTES = 1_048_576
MAX_LINE_BYTES = 16_384
MAX_RECORDS = 8_192
MAX_OUTPUT_BYTES = 2_097_152
_FIELDS = {'reader', 'thing', 'state', 'now_ms'}


def _object(pairs: list[tuple[str, object]]) -> dict:
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate JSON field')
        result[key] = value
    return result


def _constant(value: str) -> None:
    raise ValueError('non-finite JSON number')


def replay(path: str) -> bytes:
    """Validate the entire finite recording and return a complete report.

    Never writes output. A refusal discards the private SDK table and all diffs.
    """
    table = LastSeenTable()
    diffs = []
    count = 0
    total = 0
    # Nonblocking open avoids hanging on a FIFO before we can reject its type.
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as source:
        info = os.fstat(source.fileno())
        if not stat.S_ISREG(info.st_mode):
            raise ValueError('input must be a regular file')
        if info.st_size > MAX_INPUT_BYTES:
            raise ValueError('input byte limit exceeded')
        while True:
            line = source.readline(MAX_LINE_BYTES + 1)
            if not line:
                break
            total += len(line)
            if total > MAX_INPUT_BYTES:
                raise ValueError('input byte limit exceeded')
            if len(line) > MAX_LINE_BYTES:
                raise ValueError('line byte limit exceeded')
            if not line.endswith(b'\n'):
                raise ValueError('every record must end with LF')
            count += 1
            if count > MAX_RECORDS:
                raise ValueError('record limit exceeded')
            try:
                record = json.loads(line.decode('utf-8'), object_pairs_hook=_object,
                                    parse_constant=_constant)
                if type(record) is not dict or record.keys() != _FIELDS:
                    raise ValueError('expected exactly reader, thing, state, now_ms')
                # SDK owns text/range/capacity/clock validation and state transitions.
                diff = table.look(record['reader'], record['thing'],
                                  record['state'], record['now_ms'])
            except (ValueError, RecursionError) as exc:
                raise ValueError(f'invalid observation at record {count}') from exc
            if diff is not None:
                diffs.append({'reader': record['reader'], 'now_ms': record['now_ms'],
                              **asdict(diff), 'text': diff.render()})
    if not count:
        raise ValueError('at least one observation is required')
    report = {'diffs': diffs, 'now_ms': table.now_ms,
              'rows': [asdict(row) for row in table.snapshot()]}
    # Bound encoded bytes too: escaped strings and rendered diffs can expand.
    output = bytearray()
    encoder = json.JSONEncoder(ensure_ascii=False, sort_keys=True,
                               separators=(',', ':'), allow_nan=False)
    for chunk in encoder.iterencode(report):
        encoded = chunk.encode('utf-8')
        if len(output) + len(encoded) + 1 > MAX_OUTPUT_BYTES:
            raise ValueError('output byte limit exceeded')
        output.extend(encoded)
    output.extend(b'\n')
    return bytes(output)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('recording', help='one local regular UTF-8 JSONL file')
    args = parser.parse_args(argv)
    try:
        output = replay(args.recording)
    except (OSError, ValueError, RecursionError):
        # Do not echo caller data, paths or partially successful reports.
        print('last-seen-replay: recording refused (invalid data or resource limit)',
              file=sys.stderr)
        return 2
    sys.stdout.buffer.write(output)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
