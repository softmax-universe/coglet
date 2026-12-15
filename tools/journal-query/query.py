#!/usr/bin/env python3
"""Bounded, offline queries of explicitly selected public ABI 1.0 archives.

No runtime imports, DB access, replay, authorization or directory discovery.
The fixed normative schemas are read from this checkout, never from the input.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import struct
import sys

ROOT = Path(__file__).resolve().parents[2]
# Deliberately closed: unknown observations are not assumed public. In particular
# speech, people, messaging, browser and guest-read histories are not supported.
PUBLIC_KINDS = frozenset(('sim.gridbot_state', 'runtime.manage_step',
                          'runtime.timer', 'runtime.inbox', 'action.outcome',
                          'runtime.action_rejected'))
LIMITS = dict(input_bytes=64 * 1024 * 1024, line_bytes=64 * 1024 * 1024,
              steps=4096, events=65536, output_bytes=4 * 1024 * 1024,
              rows=65536, work=2000000)


class Refusal(ValueError):
    """Safe diagnostic without input fragments, paths or payloads."""


def require(ok, message='invalid archive'):
    if not ok:
        raise Refusal(message)


class Budget:
    def __init__(self, limit):
        self.left = limit

    def use(self, amount=1):
        self.left -= amount
        require(self.left >= 0, 'work budget exhausted')


def pairs(entries):
    result = {}
    for key, value in entries:
        require(key not in result, 'duplicate JSON key')
        result[key] = value
    return result


def invalid_number(_):
    raise Refusal('noninteger JSON number')


def parse(raw):
    return json.loads(raw.decode('utf-8'), object_pairs_hook=pairs,
                      parse_float=invalid_number, parse_constant=invalid_number)


def dump(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True,
                      separators=(',', ':'), allow_nan=False).encode('utf-8')


def profile(value, work, depth=0):
    work.use()
    require(depth <= 64, 'nesting budget exhausted')
    if type(value) is int:
        require(-(1 << 63) <= value < (1 << 64))
    elif isinstance(value, str):
        value.encode('utf-8')  # rejects lone surrogate escapes
    elif isinstance(value, (dict, list)):
        for item in (value.items() if isinstance(value, dict) else enumerate(value)):
            if isinstance(value, dict):
                item[0].encode('utf-8')
            profile(item[1], work, depth + 1)
    else:
        require(value is None or type(value) is bool)


class Schema:
    """Small fail-closed evaluator for the fixed ABI/common schema vocabulary.

    Not a general JSON Schema service. Unknown assertions fail rather than being
    ignored. Regex patterns come ONLY from checked-in schemas, never the query.
    """
    def __init__(self, work):
        self.work = work
        self.docs = {name: json.loads((ROOT / 'spec/messages' / (name + '.schema.json')).read_bytes())
                     for name in ('abi', 'common')}

    def check(self, value, rule, doc='abi'):
        self.work.use()
        for key, arg in rule.items():
            if key == '$ref':
                file, fragment = arg.split('#')
                target = file.rsplit('/', 1)[-1].split('.')[0] if file else doc
                require(target in self.docs, 'unsupported schema reference')
                schema = self.docs[target]
                for component in fragment.strip('/').split('/'):
                    schema = schema[component]
                self.check(value, schema, target)
            elif key in ('anyOf', 'oneOf'):
                matches = 0
                for branch in arg:
                    try:
                        self.check(value, branch, doc)
                        matches += 1
                    except Refusal as error:
                        if str(error) == 'work budget exhausted':
                            raise
                require(matches >= 1 if key == 'anyOf' else matches == 1)
            elif key == 'allOf':
                for branch in arg:
                    self.check(value, branch, doc)
            elif key == 'type':
                types = dict(object=dict, array=list, string=str, integer=int,
                             boolean=bool, null=type(None))
                require(arg in types, 'unsupported schema type')
                require(type(value) is types[arg])
            elif key == 'const':
                require(type(value) is type(arg) and value == arg)
            elif key == 'enum':
                require(any(type(value) is type(v) and value == v for v in arg))
            elif key == 'required' and isinstance(value, dict):
                require(all(k in value for k in arg))
            elif key == 'properties' and isinstance(value, dict):
                for name in value.keys() & arg.keys():
                    self.check(value[name], arg[name], doc)
            elif key == 'additionalProperties' and isinstance(value, dict):
                for name in value.keys() - rule.get('properties', {}).keys():
                    require(arg is not False)
                    if isinstance(arg, dict):
                        self.check(value[name], arg, doc)
            elif key == 'items' and isinstance(value, list):
                for item in value:
                    self.check(item, arg, doc)
            elif key == 'pattern' and isinstance(value, str):
                require(re.search(arg, value) is not None)
            elif key == 'minimum' and type(value) is int:
                require(value >= arg)
            elif key == 'maximum' and type(value) is int:
                require(value <= arg)
            elif key in ('minLength', 'minItems'):
                require(len(value) >= arg)
            elif key in ('maxLength', 'maxItems'):
                require(len(value) <= arg)
            elif key in ('description', 'title', '$schema', '$id', '$defs'):
                pass
            elif key not in ('required', 'properties', 'additionalProperties',
                             'items', 'pattern', 'minimum', 'maximum'):
                raise Refusal('unsupported schema assertion')


def cbor(value):
    """Core deterministic CBOR profile, for record integrity (not replay)."""
    def head(major, n):
        if n < 24:
            return bytes([major * 32 + n])
        for mark, fmt, bound in ((24, '>B', 256), (25, '>H', 65536),
                                 (26, '>I', 1 << 32), (27, '>Q', 1 << 64)):
            if n < bound:
                return bytes([major * 32 + mark]) + struct.pack(fmt, n)
        raise Refusal('integer out of range')
    if value is None:
        return b'\xf6'
    if type(value) is bool:
        return b'\xf5' if value else b'\xf4'
    if type(value) is int:
        return head(0, value) if value >= 0 else head(1, -1 - value)
    if isinstance(value, str):
        raw = value.encode('utf-8')
        return head(3, len(raw)) + raw
    if isinstance(value, list):
        return head(4, len(value)) + b''.join(map(cbor, value))
    entries = sorted((cbor(k), cbor(v)) for k, v in value.items())
    entries.sort(key=lambda pair: (len(pair[0]), pair[0]))
    return head(5, len(entries)) + b''.join(k + v for k, v in entries)


def decode_cbor(raw):
    """Decode only the frozen profile; canonical round-trip rejects ambiguity."""
    position = 0

    def take(n):
        nonlocal position
        require(position + n <= len(raw))
        value = raw[position:position + n]
        position += n
        return value

    def item(depth=0):
        require(depth <= 64, 'nesting budget exhausted')
        byte = take(1)[0]
        major, info = byte >> 5, byte & 31
        if major == 7:
            require(info in (20, 21, 22))
            return {20: False, 21: True, 22: None}[info]
        require(major in (0, 1, 3, 4, 5) and info <= 27)
        n = info if info < 24 else int.from_bytes(take(1 << (info - 24)), 'big')
        if major == 0:
            return n
        if major == 1:
            return -1 - n
        if major == 3:
            return take(n).decode('utf-8')
        require(n <= len(raw), 'invalid CBOR collection')
        if major == 4:
            return [item(depth + 1) for _ in range(n)]
        entries = []
        for _ in range(n):
            key = item(depth + 1)
            require(isinstance(key, str))
            entries.append((key, item(depth + 1)))
        return pairs(entries)

    result = item()
    require(position == len(raw) and cbor(result) == raw, 'noncanonical CBOR')
    return result


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def tree_hash(files):
    def oid(kind, body):
        return hashlib.sha256(kind + b' ' + str(len(body)).encode() + b'\0' + body).digest()
    dirs = {'': {}}
    for path, text in files.items():
        parts = path.split('/')
        require(len(parts) >= 3 and parts[0] == '' and parts[1] in ('code', 'data', 'logs'))
        require(all(p not in ('', '.', '..') and p.lower() != '.git' for p in parts[1:]))
        require(not any(ord(c) < 32 or ord(c) == 127 or c == '\\' for c in path))
        require(all('/'.join(parts[:i]) not in files for i in range(2, len(parts))))
        require(len(text) % 2 == 0 and all(c in '0123456789abcdef' for c in text))
        parent, name = path.rsplit('/', 1)
        dirs.setdefault(parent, {})[name] = (False, oid(b'blob', bytes.fromhex(text)))
        while parent:
            dirs.setdefault(parent, {})
            parent = parent.rsplit('/', 1)[0]
    for path in sorted(dirs, reverse=True):
        body = b''.join((b'40000 ' if tree else b'100644 ') + name.encode() + b'\0' + digest
                        for name, (tree, digest) in sorted(dirs[path].items(),
                            key=lambda pair: (pair[0] + ('/' if pair[1][0] else '')).encode()))
        digest = oid(b'tree', body)
        if not path:
            return digest.hex()
        parent, name = path.rsplit('/', 1)
        dirs[parent][name] = (True, digest)


def public_event(event):
    require(event['kind'] in PUBLIC_KINDS, 'private or unsupported event kind')


def validate(trace, work, limits):
    schema = Schema(work)
    schema.check(trace, schema.docs['abi']['$defs']['trace'])
    records = trace['records']
    require(len(records) <= limits['steps'], 'step budget exhausted')
    total = sum(len(r['events']) for r in records)
    require(total <= limits['events'], 'event budget exhausted')
    # No partial display projections, private ABI 1.2, DB projections or mixed
    # versions pass the closed trace/record schema above.
    for digest, text in trace['blobs'].items():
        require(sha(bytes.fromhex(text)) == digest, 'blob hash mismatch')
    for pin in ('code_hash', 'manifest_hash'):
        require(trace[pin] in trace['blobs'], 'missing pinned blob')
    require(trace['initial_files'].get('/code/bin/step.wasm') == trace['blobs'][trace['code_hash']])
    manifest = decode_cbor(bytes.fromhex(trace['blobs'][trace['manifest_hash']]))
    schema.check(manifest, schema.docs['abi']['$defs']['manifest'])
    require(manifest['id'] == trace['coglet'], 'manifest identity mismatch')
    require(all(k in PUBLIC_KINDS for k in manifest['subscriptions']), 'private manifest refused')
    previous = None
    state = trace['initial_hash']
    require(tree_hash(trace['initial_files']) == state, 'initial tree hash mismatch')
    time_floor = 0
    sequences = {}
    snapshots = [trace['initial_files']]
    for i, record in enumerate(records + ([trace['trailing_boundary']] if trace['trailing_boundary'] else [])):
        work.use()
        require(all(record[k] == trace[k] for k in ('version', 'trace_id', 'coglet')))
        require(record['previous'] == previous, 'record chain mismatch')
        require(record['logical_time'] >= time_floor, 'record time rollback')
        require(record['before_hash'] == state, 'snapshot chain mismatch')
        for change in record['boundary']:
            require(not change['path'].startswith('/data/runtime/'), 'private boundary refused')
        require(sha(cbor({k: v for k, v in record.items() if k != 'record_hash'})) == record['record_hash'],
                'record hash mismatch')
        if 'step' in record:
            require(record['step'] == i, 'step sequence mismatch')
            require(all(record[k] == trace[k] for k in ('code_hash', 'manifest_hash')))
            require(tree_hash(record['input_files']) == record['input_hash'], 'input tree hash mismatch')
            snapshots.append(record['input_files'])
            for event in record['events']:
                public_event(event)
                require(event['seq'] > sequences.get(event['source'], -1), 'event sequence mismatch')
                sequences[event['source']] = event['seq']
        require(tree_hash(record['output_files']) == record['output_hash'], 'output tree hash mismatch')
        snapshots.append(record['output_files'])
        previous, state, time_floor = record['record_hash'], record['output_hash'], record['logical_time']
    require(state == trace['final_hash'], 'final tree hash mismatch')
    seen = set()
    for files in snapshots:
        for path, text in files.items():
            require(not path.startswith('/data/runtime/'), 'private runtime state refused')
            if path != '/data/inbox.jsonl' or text in seen:
                continue
            seen.add(text)
            raw = bytes.fromhex(text)
            require(not raw or raw.endswith(b'\n'), 'partial inbox line')
            for index, line in enumerate(raw.splitlines(keepends=True)):
                work.use()
                message = parse(line)
                schema.check(message, schema.docs['abi']['$defs']['inbox-message'])
                require(dump(message) + b'\n' == line and message['index'] == index, 'invalid inbox line')
                require(message['sender'] == message['event']['source'])
                public_event(message['event'])


def read_archive(path, limits):
    # Nonblocking open then fstat prevents FIFO/device/directory reads. No glob,
    # walk, sibling/sidecar lookup, SQLite connection, repair or writes.
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | getattr(os, 'O_NOFOLLOW', 0))
    with os.fdopen(fd, 'rb') as stream:
        before = os.fstat(stream.fileno())
        require(stat.S_ISREG(before.st_mode), 'input must be a regular export file')
        require(before.st_size <= limits['input_bytes'], 'input byte budget exhausted')
        raw = stream.read(limits['input_bytes'] + 1)
        after = os.fstat(stream.fileno())
        require((before.st_size, before.st_mtime_ns, before.st_ctime_ns) ==
                (after.st_size, after.st_mtime_ns, after.st_ctime_ns), 'input changed while reading')
    require(len(raw) <= limits['input_bytes'], 'input byte budget exhausted')
    require(all(len(line) <= limits['line_bytes'] for line in raw.split(b'\n')), 'input line budget exhausted')
    return raw


def query_file(path, *, start=0, end=None, kind=None, event_source=None,
               correlation_id=None, contains=None, count=False, **overrides):
    limits = LIMITS | overrides
    require(all(type(v) is int and 0 < v <= LIMITS[k] for k, v in limits.items()), 'invalid budget')
    require(type(start) is int and start >= 0, 'invalid step range')
    require(end is None or (type(end) is int and end >= start), 'invalid step range')
    for value in (kind, event_source, correlation_id, contains):
        require(value is None or (isinstance(value, str) and 0 < len(value.encode('utf-8')) <= 256),
                'filter must be 1..256 UTF-8 bytes')
    raw = read_archive(path, limits)
    work = Budget(limits['work'])
    trace = parse(raw)
    profile(trace, work)
    validate(trace, work, limits)
    stop = len(trace['records']) if end is None else end
    require(start <= stop <= len(trace['records']), 'invalid step range')
    rows = []
    matches = 0
    for record in trace['records'][start:stop]:
        # The recorded batch order is authority; seq is source-local, NOT a
        # cross-source sorting key. Preserve event_index and exact JSON values.
        for index, event in enumerate(record['events']):
            work.use()
            # Envelope predicates must all match this event, never its payload
            # or another event in the same recorded batch.
            if kind is not None and event['kind'] != kind:
                continue
            if event_source is not None and event['source'] != event_source:
                continue
            if correlation_id is not None and event['correlation_id'] != correlation_id:
                continue
            encoded = dump(event)
            work.use(len(encoded))  # finite literal substring scan budget
            if contains is not None and contains not in encoded.decode('utf-8'):
                continue
            matches += 1
            if not count:
                require(matches <= limits['rows'], 'row budget exhausted')
                rows.append(dict(step=record['step'], event_index=index, event=event))
    result = dict(input_sha256=sha(raw), matching_count=matches)
    if not count:
        result['rows'] = rows
    output = dump(result) + b'\n'
    require(len(output) <= limits['output_bytes'], 'output byte budget exhausted')
    return output


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archive', help='one explicitly selected exported JSON file')
    parser.add_argument('--start-step', type=int, default=0, help='inclusive (default 0)')
    parser.add_argument('--end-step', type=int, help='exclusive (default archive length)')
    parser.add_argument('--event-kind', help='exact event kind')
    parser.add_argument('--event-source', help='exact event envelope source')
    parser.add_argument('--correlation-id', help='exact event envelope correlation_id')
    parser.add_argument('--contains', help='literal substring of canonical event JSON; no regex')
    parser.add_argument('--count', action='store_true')
    for name, ceiling in LIMITS.items():
        parser.add_argument('--max-' + name.replace('_', '-'), type=int, default=ceiling)
    args = parser.parse_args(argv)
    try:
        output = query_file(args.archive, start=args.start_step, end=args.end_step,
                            kind=args.event_kind, event_source=args.event_source,
                            correlation_id=args.correlation_id, contains=args.contains, count=args.count,
                            **{k: getattr(args, 'max_' + k) for k in LIMITS})
    except (Refusal, OSError, ValueError, TypeError, KeyError, RecursionError, OverflowError):
        # Never echo a parser exception: it may contain private input fragments.
        print('journal-query: refused invalid, unsupported or over-budget export/query', file=sys.stderr)
        return 2
    sys.stdout.buffer.write(output)  # no success bytes until every check passes
    return 0


if __name__ == '__main__':
    sys.exit(main())
