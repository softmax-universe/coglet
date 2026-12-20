#!/usr/bin/env python3
"""Offline caller-operated replay of the shipped timed BeliefLedger."""
from __future__ import annotations

import argparse
from dataclasses import asdict
import json
import os
from pathlib import Path
import sys

from coglet_surface.belief_ledger import (
    Batch, BeliefError, BeliefLedger, CashOut, Edge, Observation, Relation,
    Verification, MAX_RECORDS, MAX_EDGES, MAX_RESULTS, MAX_ID_BYTES,
    MAX_PAYLOAD_BYTES, MAX_RESULT_BYTES,
)

MAX_INPUT_BYTES = 2 << 20
MAX_OUTPUT_BYTES = 16 << 20
MAX_OPERATIONS = 32
MAX_TIME = (1 << 64) - 1


class Refusal(ValueError):
    pass


def shape(value, fields):
    if type(value) is not dict or set(value) != set(fields):
        raise Refusal()
    return value


def unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise Refusal()
        result[key] = value
    return result


def bad_number(_):
    raise Refusal()


def text(value, limit=MAX_ID_BYTES, empty=False):
    if type(value) is not str:
        raise Refusal()
    size = len(value.encode('utf-8'))
    if size > limit or (not empty and size == 0):
        raise Refusal()
    return value


def time(value):
    if type(value) is not int or not 0 <= value <= MAX_TIME:
        raise Refusal()
    return value


def array(value, limit):
    if type(value) is not list or len(value) > limit:
        raise Refusal()
    return value


def batch(raw):
    shape(raw, ('observations', 'edges', 'cash_out'))
    observations, edges, results = [], [], []
    for c in array(raw['observations'], MAX_RECORDS):
        shape(c, ('id', 'entity', 'predicate', 'value', 'source', 'observed_at', 'verified'))
        v = c['verified']
        if v is not None:
            shape(v, ('check', 'expected'))
            v = Verification(text(v['check']), text(v['expected'], MAX_RESULT_BYTES))
        observations.append(Observation(
            text(c['id']), text(c['entity']), text(c['predicate']),
            text(c['value'], MAX_PAYLOAD_BYTES), text(c['source']), time(c['observed_at']), v))
    for e in array(raw['edges'], MAX_EDGES):
        shape(e, ('from', 'to', 'relation', 'effective_at'))
        edges.append(Edge(text(e['from']), text(e['to']), Relation(e['relation']),
                          time(e['effective_at'])))
    for r in array(raw['cash_out'], MAX_RESULTS):
        shape(r, ('claim', 'check', 'result'))
        results.append(CashOut(text(r['claim']), text(r['check']),
                               text(r['result'], MAX_RESULT_BYTES)))
    return Batch(observations, edges, results)


def encode(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False,
                      separators=(',', ':')).encode('utf-8')


def prepare(data):
    # The byte ceiling is applied by the reader before UTF-8 or JSON decoding.
    doc = json.loads(data.decode('utf-8'), object_pairs_hook=unique,
                     parse_constant=bad_number)
    shape(doc, ('version', 'initial', 'operations'))
    if type(doc['version']) is not int or doc['version'] != 1:
        raise Refusal()
    ledger = BeliefLedger.reload(encode(doc['initial']))
    operations = []
    for op in array(doc['operations'], MAX_OPERATIONS):
        if type(op) is not dict:
            raise Refusal()
        kind = op.get('op')
        if kind == 'append':
            shape(op, ('op', 'batch'))
            operations.append((kind, batch(op['batch'])))
        elif kind == 'resolve':
            shape(op, ('op', 'entity', 'predicate', 'at'))
            entity = op['entity']
            if entity is not None:
                text(entity, empty=True)
            operations.append((kind, (entity, text(op['predicate']), time(op['at']))))
        elif kind == 'diagnostic':
            shape(op, ('op', 'at'))
            operations.append((kind, time(op['at'])))
        else:
            raise Refusal()
    return ledger, operations


def state(ledger):
    return json.loads(ledger.snapshot())


def replay(ledger, operations):
    initial = state(ledger)
    reports = []
    for index, (kind, arg) in enumerate(operations):
        before_bytes = ledger.snapshot()
        before = state(ledger)
        result = {'index': index, 'op': kind, 'before': before}
        if kind == 'append':
            try:
                ledger.append(arg)
                result.update(accepted=True, error=None)
            except BeliefError as exc:
                # Only fixed SDK error kinds escape, never payload-bearing details.
                if ledger.snapshot() != before_bytes:
                    raise Refusal()
                result.update(accepted=False, error=exc.kind.value)
        elif kind == 'resolve':
            resolution = ledger.resolve(*arg)
            result['resolution'] = {
                'abstain': resolution.abstain.value if resolution.abstain else None,
                'candidates': list(resolution.candidates),
                'observations': [asdict(c) for c in resolution.observations],
            }
        else:
            density = ledger.contradiction_density(arg)
            result['density'] = asdict(density)
        result['after'] = state(ledger)
        reports.append(result)
    output = encode({'version': 1, 'initial': initial, 'operations': reports,
                     'final': state(ledger)}) + b'\n'
    if len(output) > MAX_OUTPUT_BYTES:
        raise Refusal()
    return output


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('input', help='caller-owned JSON request, or - for stdin')
    parser.add_argument('--output', help='new report file (default: stdout)')
    args = parser.parse_args(argv)
    try:
        if args.input == '-':
            data = sys.stdin.buffer.read(MAX_INPUT_BYTES + 1)
        else:
            with open(args.input, 'rb') as stream:
                data = stream.read(MAX_INPUT_BYTES + 1)
        if len(data) > MAX_INPUT_BYTES:
            raise Refusal()
        ledger, operations = prepare(data)
        output = replay(ledger, operations)
    except (Refusal, BeliefError, ValueError, TypeError, KeyError, RecursionError,
            UnicodeError, OSError):
        sys.stderr.write('belief-replay: request refused\n')
        return 2
    try:
        if args.output is not None:
            # Exclusive creation: never replace caller data or follow an existing symlink.
            fd = os.open(args.output, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            try:
                with os.fdopen(fd, 'wb') as stream:
                    stream.write(output)
            except OSError:
                Path(args.output).unlink()
                raise
        else:
            sys.stdout.buffer.write(output)
    except OSError:
        sys.stderr.write('belief-replay: output refused\n')
        return 2
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
