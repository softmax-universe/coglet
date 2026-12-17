#!/usr/bin/env python3
"""Offline rendering of explicit, caller-authorized reader recordings.

No selection, membership or authorization is performed here. See
reader-perspective-replay.md for the input and refusal contract.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
from pathlib import Path
import sys

MAX_FILE_BYTES = 1_048_576
MAX_DEPTH = 8
MAX_ITEMS = 256
MAX_REPORT_BYTES = 1_048_576


class Refusal(ValueError):
    pass


def _preflight(text: str) -> None:
    """Bound nesting and every array before JSON builds a container tree.

    This is only a resource scan, not a second JSON parser. The stdlib decoder
    remains responsible for syntax, including escapes and trailing data.
    """
    stack: list[list] = []  # [opener, array item count, expecting item]
    quoted = escaped = False
    for char in text:
        if quoted:
            if escaped:
                escaped = False
            elif char == '\\':
                escaped = True
            elif char == '"':
                quoted = False
            continue
        if char.isspace():
            continue
        if stack and stack[-1][0] == '[':
            frame = stack[-1]
            if char == ',':
                frame[2] = True
            elif char != ']' and frame[2]:
                frame[1] += 1
                frame[2] = False
                if frame[1] > MAX_ITEMS:
                    raise Refusal('too_many_items')
        if char == '"':
            quoted = True
        elif char in '[{':
            if len(stack) >= MAX_DEPTH:
                raise Refusal('too_deep')
            stack.append([char, 0, True])
        elif char in ']}':
            if not stack or stack[-1][0] != ( '[' if char == ']' else '{'):
                raise Refusal('invalid_json')
            stack.pop()


def _object(pairs: list[tuple[str, object]]) -> dict:
    result = {}
    for key, value in pairs:
        if key in result:
            raise Refusal('duplicate_key')
        result[key] = value
    return result


def _integer(value: str) -> int:
    if len(value) > 10:
        raise Refusal('invalid_json')
    return int(value)


def _constant(value: str) -> None:
    raise Refusal('invalid_json')


def _scalars(value: object) -> None:
    if type(value) is str:
        try:
            value.encode('utf-8')
        except UnicodeEncodeError:
            raise Refusal('invalid_unicode') from None
    elif type(value) is dict:
        for key, child in value.items():
            _scalars(key)
            _scalars(child)
    elif type(value) is list:
        for child in value:
            _scalars(child)


def _fields(value: object, expected: set[str]) -> None:
    if type(value) is not dict or value.keys() != expected:
        raise Refusal('invalid_fields')


def _load(path: str) -> list[dict]:
    try:
        with open(path, 'rb') as source:
            raw = source.read(MAX_FILE_BYTES + 1)
    except OSError:
        raise Refusal('input_io') from None
    if len(raw) > MAX_FILE_BYTES:
        raise Refusal('file_too_large')
    try:
        text = raw.decode('utf-8')
    except UnicodeDecodeError:
        raise Refusal('invalid_unicode') from None
    _preflight(text)
    try:
        data = json.loads(text, object_pairs_hook=_object,
                          parse_int=_integer, parse_float=_constant,
                          parse_constant=_constant)
    except (ValueError, RecursionError) as error:
        if isinstance(error, Refusal):
            raise
        raise Refusal('invalid_json') from None
    _scalars(data)
    _fields(data, {'version', 'records'})
    if type(data['version']) is not int or data['version'] != 1:
        raise Refusal('invalid_version')
    records = data['records']
    if type(records) is not list:
        raise Refusal('invalid_records')
    for record in records:
        _fields(record, {'text', 'reader', 'bindings'})
        if type(record['text']) is not str or type(record['reader']) is not str:
            raise Refusal('invalid_record')
        bindings = record['bindings']
        if type(bindings) is not list:
            raise Refusal('invalid_binding')
        for pair in bindings:
            if (type(pair) is not list or len(pair) != 2
                    or any(type(item) is not str for item in pair)):
                raise Refusal('invalid_binding')
    return records


def _renderer():
    # Load only the shipped pure module: importing the package would import
    # transport dependencies. No installed SDK or third-party package is needed.
    path = Path(__file__).resolve().parents[1] / 'sdk/surface-python/coglet_surface/reader_perspective.py'
    spec = importlib.util.spec_from_file_location('_reader_perspective_replay_sdk', path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    # dataclasses needs its defining module registered during class creation.
    # Restore the import table afterwards; replay keeps no renderer cache.
    previous = sys.modules.get(spec.name)
    try:
        sys.modules[spec.name] = module
        spec.loader.exec_module(module)
    finally:
        if previous is None:
            sys.modules.pop(spec.name, None)
        else:
            sys.modules[spec.name] = previous
    return module


def replay(path: str) -> bytes:
    records = _load(path)
    sdk = _renderer()
    # Construct the report incrementally, never allocating an unbounded joined
    # report or accumulating rendered records before checking the output budget.
    output = bytearray(b'{"rendered":[')
    encoder = json.JSONEncoder(ensure_ascii=False, separators=(',', ':'))
    for index, record in enumerate(records):
        try:
            rendered = sdk.render(record['text'], record['reader'],
                                  [tuple(pair) for pair in record['bindings']])
        except sdk.ReaderPerspectiveError as error:
            raise Refusal(error.reason) from None
        if index:
            output.extend(b',')
        for chunk in encoder.iterencode(rendered):
            encoded = chunk.encode('utf-8')
            if len(encoded) > MAX_REPORT_BYTES - len(output) - 3:
                raise Refusal('report_too_large')
            output.extend(encoded)
    output.extend(b']}\n')
    return bytes(output)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('recording', help='UTF-8 JSON file; already filtered by caller')
    args = parser.parse_args()
    try:
        report = replay(args.recording)
    except Refusal as error:
        sys.stderr.write(json.dumps({'error': str(error)}, separators=(',', ':')) + '\n')
        return 2
    sys.stdout.buffer.write(report)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
