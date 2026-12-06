#!/usr/bin/env python3
"""Independent original device WAL/wire observer, not producer authentication.

The real Rust child executes/replays before this observer runs. These checks
never open a runtime recovery writer, invent a journal or normalize its hashes.
The corruption controls alter in-memory copies of actual retained evidence.
"""
import copy
import json
import math
import struct
from pathlib import Path
from router2_publication_replay_oracle import model, require, sha


def read_frames(raw):
    frames, previous = [], None
    while raw:
        require(len(raw) >= 4, 'partial device WAL header')
        n = int.from_bytes(raw[:4], 'big')
        require(0 < n <= len(raw) - 4, 'partial/empty device WAL frame')
        frame = model.wire.decode(raw[4:4 + n])
        raw = raw[4 + n:]
        require('db_record' not in frame, 'not original device state WAL')
        require(frame['hash'] == sha(model.wire.encode({k: v for k, v in frame.items() if k != 'hash'})),
                'device WAL checksum differs')
        require(frame['previous'] == previous, 'device WAL chain differs')
        previous = frame['hash']
        frames.append(frame)
    require(bool(frames), 'empty device WAL')
    return frames


def message(seed):
    # The source copies raw f64 bits, forces the sign negative through
    # neg/abs/copysign, adds one, and performs the literal f32 NaN operations.
    number = struct.unpack('<d', seed.to_bytes(8, 'little'))[0] + 1.0
    arithmetic = 0x7ff8000000000000 if math.isnan(number) else int.from_bytes(struct.pack('<d', number), 'little')
    return ''.join(f'{v:016x}' for v in
                   (seed, seed | (1 << 63), arithmetic, 0xffc12345, 0xffc12345, 0x7fc00000))


def check(frames, before, setup, records, mutations, wire, summary, artifact):
    target = artifact['reproduction']['target']['coglet']
    signature = artifact['signed']['signature']  # Verified by the actual Rust receiver.
    require(isinstance(signature, str) and len(signature) == 128, 'missing signed publication')
    code = {'/code/' + f['path']: f['bytes'] for f in artifact['signed']['files']}
    require({p: v for p, v in setup['initial_files'].items() if p.startswith('/code/')} == code,
            'original device initial code differs')
    require(json.loads(bytes.fromhex(code['/code/manifest.json'])) == setup['manifest'], 'device manifest differs')
    require(summary['scope'] == 'original-device-wal-native-replay', 'wrong scope')
    require(summary['wasm_sha256'] == sha(bytes.fromhex(code['/code/bin/step.wasm'])) == artifact['provenance']['rewritten_sha256'], 'device executable pin differs')
    require(frames[:len(before)] == before, 'device prefix changed')
    journals = [f['journal'] for f in frames if f.get('journal') is not None]
    require(journals == records and len(records) == 3, 'original device journals differ')
    require(not any(f.get('journal') is not None for f in before), 'unexpected preexisting guest step')
    require(len(mutations) == 6, 'mutation schedule differs')
    require([r['method'] for r in mutations] == ['hub.inbox', 'manage.step'] * 3, 'mutation methods differ')
    actor = mutations[0]['params']['actor']
    require(actor.startswith('hub:'), 'not router actor')
    receiver = frames[-1]['state']['receiver']
    engine = json.loads((Path(__file__).resolve().parents[1] / 'coglet-hub/tests/build/qualified-ci.json').read_text())['runtime_engine']
    require(len(receiver['operations']) == 7, 'extra/missing device receiver operation')
    require(len(receiver['audit']) == 14, 'extra/missing device receiver audit')
    previous_time = 0
    journal_frames = [f for f in frames if f.get('journal') is not None]
    previous, previous_files = None, setup['initial_files']
    hashes = []
    for step, record in enumerate(records):
        seed = int(sha(model.wire.encode([1, step]))[:16], 16)
        require(record['seed'] == seed and record['step'] == step, 'device seed/step differs')
        require(record['engine'] == engine and record['code_hash'] == summary['wasm_sha256'] and
                record['manifest_hash'] == sha(model.wire.encode(setup['manifest'])), 'device engine/code/manifest differs')
        require(record['trace_id'] == '11' * 16 and record['grants'] == [], 'device schedule/grants differs')
        require(record['logical_time'] >= previous_time, 'device clock moved backwards')
        previous_time = record['logical_time']
        for field in ('compute', 'memory_pages', 'wall_time_us', 'host_bytes'):
            require(0 <= record['usage'][field] <= record['budgets'][field], 'device over budget')
        require(record['usage']['compute'] > 0, 'device did not run native guest')
        frame_state = journal_frames[step]['state']
        require(frame_state['runtime']['files'] == record['output_files'] and
                frame_state['runtime']['step'] == step + 1, 'journal not atomically committed with device state')
        require(record['previous'] == previous, 'device journal chain differs')
        require(record['record_hash'] == sha(model.wire.encode({k: v for k, v in record.items() if k != 'record_hash'})), 'device journal checksum differs')
        previous = record['record_hash']
        inbox, wake = mutations[2 * step:2 * step + 2]
        expected_id = f'{0xd0 + step:02x}' * 16
        require(inbox['correlation_id'] == f'{0xb1 + 2 * step:02x}' * 16 and
                wake['correlation_id'] == f'{0xb2 + 2 * step:02x}' * 16, 'original operation IDs differ')
        expected_message = dict(id=expected_id, sender=target, event=dict(source=target, kind='test.publication',
            seq=step, logical_time=step, payload=dict(step=step), correlation_id=expected_id))
        require(inbox['params'] == dict(message=expected_message, actor=actor), 'incoming inbox bytes differ')
        for request in (inbox, wake):
            scope = dict(actor=request['params']['actor']) if request['method'] == 'hub.inbox' else request['context']
            require(request['target'] == target and scope == dict(actor=actor), 'request scope differs')
            saved = receiver['operations'][request['correlation_id']]
            require(saved['request'] == request, 'original retained request differs')
            require(saved['scope']['actor'] == actor and saved['scope'].get('ticket') is None and
                    saved['scope']['method'] == request['method'], 'retained scope differs')
            receipt = saved['receipt']
            terminal = 'failed' if step == 2 and request['method'] == 'manage.step' else 'applied'
            require(receipt['operation_id'] == request['correlation_id'] and receipt['state'] == terminal, 'original receipt differs')
            if terminal == 'failed':
                require(receipt == dict(operation_id=request['correlation_id'], state='failed', step=None,
                        error=dict(code='unavailable', message='unavailable', retryable=False)), 'trap receipt differs')
            exchanges = [e for e in wire if e['request'] == request]
            require(len(exchanges) == 2, 'missing original mutation or exact retry')
            retries = exchanges[-1]['reply']['result']
            require(retries.get('receipt', retries) == receipt, 'retry did not reconcile original receipt')
            polls = [e for e in wire if e['request']['method'] == 'hub.receipt' and
                     e['request']['params']['operation_id'] == request['correlation_id']]
            require(bool(polls) and polls[-1]['reply']['result'] == receipt, 'actual receipt query differs')
            audit = [a for a in receiver['audit'] if a['operation_id'] == request['correlation_id']]
            require([a['outcome'] for a in audit] == ['queued', terminal], 'duplicate/missing receiver audit')
        require(len(record['events']) == 1, 'wrong wake count')
        event = record['events'][0]
        require(event['seq'] == step + 1 and event['logical_time'] <= record['logical_time'], 'device inbox sequence/clock differs')
        require(event['source'] == target and event['kind'] == 'runtime.inbox' and
                event['payload'] == dict(index=step, id=expected_id) and event['correlation_id'] == expected_id,
                'real inbox wake binding differs')
        require(record['calls'] == [dict(op='log', argument=dict(level='info', fields={}, message=message(seed)), result=0)],
                'original device raw host-call differs')
        require(record['coglet'] == target and record['budgets'] == setup['manifest']['budgets'], 'record target/budgets differ')
        # Inbox is staged before entry and materialized at the journal boundary.
        # Reconstruct the exact append independently from the incoming message.
        old_inbox = previous_files.get('/data/inbox.jsonl')
        line = dict(expected_message, index=step)
        appended = (bytes.fromhex(old_inbox or '') +
                    json.dumps(line, sort_keys=True, separators=(',', ':')).encode() + b'\n').hex()
        change = dict(actor=actor, ticket=None, target=target, audit_id=inbox['correlation_id'],
                      method='hub.inbox', path='/data/inbox.jsonl', before=old_inbox, after=appended)
        require(record['boundary'] == [change], 'original inbox boundary differs')
        expected_input = dict(previous_files, **{'/data/inbox.jsonl': appended})
        require(record['input_files'] == expected_input, 'device materialized snapshot chain differs')
        require(record['before_hash'] == model.snapshot_tree({p: bytes.fromhex(v) for p, v in previous_files.items()}), 'before-boundary hash differs')
        # Boundary materialization appears in input_files; the actual replay
        # validates it. Check every original signed path and independent tree.
        for field in ('input', 'output'):
            files = record[field + '_files']
            require({p: v for p, v in files.items() if p.startswith('/code/')} == code, 'journal executable substituted')
            require(model.snapshot_tree({p: bytes.fromhex(v) for p, v in files.items()}) == record[field + '_hash'], 'device Git snapshot differs')
        previous_files = record['output_files']
        if step < 2:
            require(record['status'] == 'committed', 'device commit differs')
            logs = bytes.fromhex(record['output_files']['/logs/events.jsonl']).decode().splitlines()
            require(len(logs) == step + 1 and json.loads(logs[-1])['message'] == message(seed), 'device committed logs differ')
        else:
            require(record['status'] == 'aborted' and record['failure']['kind'] == 'trap', 'device trap differs')
            require(record['input_files'] == record['output_files'] and record['logs'] == [], 'device trap rollback differs')
        hashes.append(record['output_hash'])
    last = frames[-1]['state']
    require(last['runtime']['files'] == records[-1]['output_files'], 'final device files differ')
    require(last['runtime']['step'] == 3 and last['runtime']['previous'] == records[-1]['record_hash'], 'device cursor differs')
    require(last['router']['queue'] == [] and receiver['pending'] == [] and receiver['active_step'] is None and
            last['runtime']['unresolved_attempt'] is None, 'device work not drained')
    require(last['staged_boundary'] is None, 'device boundary not drained')
    require(last['managed']['running'] and last['managed']['paused'] and not last['managed']['cancellation_pending'] and
            last['managed']['recovery_fault'] is None, 'device lifecycle differs')
    require(last['runtime']['next_source_seq'] == 4, 'device source cursor differs')
    require(len(receiver['messages']) == 3, 'duplicate/missing inbox delivery')
    require(summary['state_hashes'] == hashes and summary['wal_frames'] == len(frames), 'device summary differs')
    require(summary['trap_call_mutant_rejection'] == 'Err("replay mismatch at step 2")', 'not a native mismatch')
    return dict(records=3, committed=2, trapped=1, original_wal_frames=len(frames),
                original_mutations=6, exact_retries=6, wasm_sha256=summary['wasm_sha256'])


def verify(directory):
    directory = Path(directory)
    device = directory / 'device'
    read = lambda name: json.loads((device / name).read_text())
    raw = (device / 'original-device.wal').read_bytes()
    before_raw = (device / 'before.wal').read_bytes()
    require(raw.startswith(before_raw), 'original WAL prefix changed')
    frames, before = read_frames(raw), read_frames(before_raw)
    args = [frames, before, read('setup.json'), read('records.json'), read('mutations.json'),
            read('wire.json'), read('summary.json'), json.loads((directory / 'publication.json').read_text())]
    require(args[6]['no_duplicate_wal_sha256'] == sha(raw), 'retry WAL digest differs')
    result = check(*args)
    mutant = read('trap-call-mutant.json')
    expected = copy.deepcopy(args[3])
    expected[2]['calls'][0]['argument']['message'] = '0' * 96
    expected[2].pop('record_hash')
    expected[2]['record_hash'] = sha(model.wire.encode(expected[2]))
    require(mutant == expected, 'device trap mutant framing differs')
    # Controls on actual exported device evidence, never fabricated executions.
    for name, change in (
        ('wake', lambda a: a[3][0]['events'][0]['payload'].update(id='00' * 16)),
        ('call', lambda a: a[3][2]['calls'][0]['argument'].update(message='0' * 96)),
        ('scope', lambda a: a[0][-1]['state']['receiver']['operations'][a[4][0]['correlation_id']]['scope'].update(actor='hub:foreign')),
        ('journal-count', lambda a: a[3].pop()),
        ('queue', lambda a: a[0][-1]['state']['router']['queue'].append([99, {}])),
    ):
        damaged = copy.deepcopy(args)
        change(damaged)
        try:
            check(*damaged)
        except (ValueError, KeyError, IndexError):
            continue
        raise ValueError('actual device evidence corruption accepted: ' + name)
    result['actual_evidence_corruption_controls'] = 5
    require((device / 'original-device.wal').read_bytes() == raw, 'observer altered original WAL')
    return result
