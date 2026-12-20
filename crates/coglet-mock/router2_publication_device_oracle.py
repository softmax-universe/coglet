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


def wake_and_call(record, step, target):
    """Semantic observer shared with controls on actual exported records."""
    expected_id = f'{0xd0 + step:02x}' * 16
    require(len(record['events']) == 1, 'wrong wake count')
    event = record['events'][0]
    require(event['seq'] == step + 1 and event['logical_time'] <= record['logical_time'],
            'device inbox sequence/clock differs')
    require(event['source'] == target and event['kind'] == 'runtime.inbox' and
            event['payload'] == dict(index=step, id=expected_id) and
            event['correlation_id'] == expected_id, 'real inbox wake binding differs')
    seed = int(sha(model.wire.encode([1, step]))[:16], 16)
    require(record['calls'] == [dict(op='log', argument=dict(level='info', fields={},
            message=message(seed)), result=0)], 'original device raw host-call differs')


def operation(saved, request, wire, audit, step, before_hash, input_hash, output_hash):
    """Bind exact terminal custody and wire responses to independently checked trees."""
    is_step = request['method'] == 'manage.step'
    failed = is_step and step == 2
    actor = request['context']['actor'] if is_step else request['params']['actor']
    require(saved['request'] == request, 'original retained request differs')
    require(saved['scope'] == dict(actor=actor, method=request['method']),
            'retained scope differs')
    require(saved['intent'] == sha(model.wire.encode(dict(method=request['method'],
            target=request['target'], params=request['params'], context=request.get('context')))),
            'original intent differs')
    last_step = max(step - 1, 0)
    receipt = dict(operation_id=request['correlation_id'], state='failed' if failed else 'applied',
                   step=None if failed else step if is_step else last_step,
                   error=dict(code='unavailable', message='unavailable', retryable=False) if failed else None)
    require(saved['receipt'] == receipt, 'original receipt differs')
    response = dict(step=step, receipt=receipt) if is_step else None
    require(saved['response'] == response, 'original step response differs')
    if is_step:
        require(saved.get('completed_trace') == (None if failed else '11' * 16),
                'completed trace differs')
    exchanges = [e for e in wire if e['request'] == request]
    require(len(exchanges) == 2, 'missing original mutation or exact retry')
    queued = dict(operation_id=request['correlation_id'], state='queued', step=None, error=None)
    for i, exchange in enumerate(exchanges):
        expected = response if is_step else receipt
        require(exchange['reply']['type'] == 'reply' and
                exchange['reply']['correlation_id'] == request['correlation_id'], 'wire response binding differs')
        require(exchange['reply']['result'] == expected or
                (i == 0 and exchange['reply']['result'] == queued), 'wire mutation result differs')
    polls = [e for e in wire if e['request']['method'] == 'hub.receipt' and
             e['request']['params']['operation_id'] == request['correlation_id']]
    require(bool(polls) and polls[-1]['reply']['result'] == receipt, 'actual receipt query differs')
    common = dict(operation_id=request['correlation_id'], actor=actor, ticket=None,
                  method=request['method'], target=request['target'])
    expected_audit = [dict(common, step=last_step, before_hash=input_hash if is_step else before_hash,
                           after_hash=input_hash if is_step else before_hash, outcome='queued'),
                      dict(common, step=step if is_step else last_step, before_hash=before_hash,
                           after_hash=output_hash if is_step else input_hash, outcome=receipt['state'])]
    require([a for a in audit if a['operation_id'] == request['correlation_id']] == expected_audit,
            'original receiver audit differs')


def rejects(call, reason):
    try:
        call()
    except ValueError as error:
        require(str(error) == reason, f'wrong corruption rejection: {error}; expected {reason}')
        return
    raise ValueError('actual device evidence corruption accepted: ' + reason)


def history(frames):
    """Reject healed intermediate receipt/audit corruption in the original WAL."""
    final = frames[-1]['state']['receiver']
    operations, audits, messages = {}, [], {}
    for frame in frames:
        receiver = frame['state']['receiver']
        require(set(operations) <= set(receiver['operations']), 'device operation disappeared')
        require(receiver['audit'][:len(audits)] == audits and
                final['audit'][:len(receiver['audit'])] == receiver['audit'],
                'device audit history differs')
        require(messages.items() <= receiver['messages'].items() and
                receiver['messages'].items() <= final['messages'].items(), 'device message history differs')
        for key, saved in receiver['operations'].items():
            terminal = final['operations'][key]
            require(all(saved[field] == terminal[field] for field in ('request', 'scope', 'intent')),
                    'device immutable operation history differs')
            if saved['receipt']['state'] == 'queued':
                require(saved['receipt'] == dict(operation_id=key, state='queued', step=None, error=None) and
                        saved['response'] is None, 'device queued operation history differs')
            else:
                require(saved == terminal, 'device terminal operation history differs')
            if key in operations and operations[key]['receipt']['state'] != 'queued':
                require(saved == operations[key], 'device terminal operation changed')
        pending = receiver['pending']
        require(len(pending) == len(set(pending)) and set(pending) ==
                {key for key, saved in receiver['operations'].items() if saved['receipt']['state'] == 'queued'},
                'device pending history differs')
        operations, audits, messages = receiver['operations'], receiver['audit'], receiver['messages']


def acquisition(wire, records, raw_records, target, actor, snapshot):
    """Validate public record acquisition, not standalone trace signatures."""
    cursor, chunks = 0, 0
    for step, record in enumerate(records):
        raw = raw_records[step]
        require(json.loads(raw) == record and raw == json.dumps(record, sort_keys=True,
                separators=(',', ':'), ensure_ascii=False).encode(), 'acquired record bytes differ')
        denied = wire[cursor]
        cursor += 1
        req = denied['request']
        foreign = req['context']['actor']
        require(foreign != actor and foreign.startswith('hub:') and len(foreign) == 68,
                'not a foreign actor acquisition')
        def expected_request(offset, identity, correlation):
            return dict(method='manage.read', target=target, correlation_id=correlation,
                        timeout_ms=10000, params=dict(path=f'@step/{step}', offset=offset, limit=16384),
                        context=dict(actor=identity))
        require(req == expected_request(0, foreign, f'{0xe0 + step:02x}' * 16), 'foreign acquisition request differs')
        require(denied['reply'] == dict(type='error', correlation_id=req['correlation_id'],
                error=dict(code='permission_denied', message='permission_denied', retryable=False)),
                'foreign acquisition disclosed or differs')
        accumulated = b''
        while len(accumulated) < len(raw):
            row = wire[cursor]
            cursor += 1
            offset = len(accumulated)
            end = min(offset + 16384, len(raw))
            req = expected_request(offset, actor, f'{0xe4 + step:02x}' * 16)
            require(row['request'] == req, 'record acquisition request differs')
            require(row['reply'] == dict(type='reply', correlation_id=req['correlation_id'],
                    result=dict(step=2, snapshot_hash=snapshot, text=raw[offset:end].decode(),
                                next_offset=end, eof=end == len(raw))), 'record acquisition reply differs')
            accumulated += row['reply']['result']['text'].encode()
            chunks += 1
        require(accumulated == raw, 'record acquisition offset chain differs')
    require(cursor == len(wire), 'extra record acquisition exchange')
    return dict(records=len(records), chunks=chunks, foreign_actor_refusals=len(records),
                acquired_sha256=[sha(raw) for raw in raw_records])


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
        wake_and_call(record, step, target)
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
        for request in (inbox, wake):
            operation(receiver['operations'][request['correlation_id']], request, wire,
                      receiver['audit'], step,
                      model.snapshot_tree({p: bytes.fromhex(v) for p, v in previous_files.items()}),
                      model.snapshot_tree({p: bytes.fromhex(v) for p, v in expected_input.items()}),
                      model.snapshot_tree({p: bytes.fromhex(v) for p, v in record['output_files'].items()}))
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
    history(frames)
    acquisition_wire = read('acquisition-wire.json')
    raw_records = [(device / f'acquired-{step}.json').read_bytes() for step in range(3)]
    acquisition_args = [acquisition_wire, args[3], raw_records,
                        args[7]['reproduction']['target']['coglet'], args[4][0]['params']['actor'],
                        args[3][-1]['output_hash']]
    result['acquisition'] = acquisition(*acquisition_args)
    acquired_summary = read('acquisition-summary.json')
    require(acquired_summary['scope'] == 'enrolled-session-manage-read-public-records' and
            acquired_summary['records'] == 3 and acquired_summary['foreign_actor_refusals'] == 3 and
            acquired_summary['exchanges'] == len(acquisition_wire) and acquired_summary['wal_sha256'] == sha(raw),
            'acquisition summary differs')
    acquisition_controls = (
        (lambda w: w[0]['reply'].update(result={'text': 'disclosed'}), 'foreign acquisition disclosed or differs'),
        (lambda w: w[1]['request']['context'].update(actor='hub:' + '00' * 32), 'record acquisition request differs'),
        (lambda w: w[1]['request']['params'].update(offset=1), 'record acquisition request differs'),
        (lambda w: w[1]['reply']['result'].update(text='wrong'), 'record acquisition reply differs'),
        (lambda w: w[1]['reply']['result'].update(snapshot_hash='00' * 32), 'record acquisition reply differs'),
        (lambda w: w[1]['reply']['result'].update(eof=True), 'record acquisition reply differs'),
    )
    for alter_wire, reason in acquisition_controls:
        damaged_acquisition = copy.deepcopy(acquisition_args)
        alter_wire(damaged_acquisition[0])
        rejects(lambda: acquisition(*damaged_acquisition), reason)
    result['acquisition']['actual_wire_corruption_controls'] = len(acquisition_controls)
    mutant = read('trap-call-mutant.json')
    expected = copy.deepcopy(args[3])
    expected[2]['calls'][0]['argument']['message'] = '0' * 96
    expected[2].pop('record_hash')
    expected[2]['record_hash'] = sha(model.wire.encode(expected[2]))
    require(mutant == expected, 'device trap mutant framing differs')
    # Invoke the SAME semantic validator directly on altered actual records.
    # A duplicate WAL/records mismatch or stale checksum must not mask a missing
    # wake or raw host-call assertion. These are observer controls, not native
    # executions; the checksum-valid trap mutant above is executed by Rust.
    target = args[7]['reproduction']['target']['coglet']
    damaged = copy.deepcopy(args[3][0])
    damaged['events'][0]['payload']['id'] = '00' * 16
    rejects(lambda: wake_and_call(damaged, 0, target), 'real inbox wake binding differs')
    damaged = copy.deepcopy(args[3][2])
    damaged['calls'][0]['argument']['message'] = '0' * 96
    rejects(lambda: wake_and_call(damaged, 2, target), 'original device raw host-call differs')
    controls = [
        ('scope', lambda a: a[0][-1]['state']['receiver']['operations'][a[4][0]['correlation_id']]['scope'].update(actor='hub:foreign'), 'retained scope differs'),
        ('journal-count', lambda a: a[3].pop(), 'original device journals differ'),
        ('queue', lambda a: a[0][-1]['state']['router']['queue'].append([99, {}]), 'device work not drained'),
    ]
    # Successful step receipts, outer results, intent and trace must bind to the
    # actual original journal, not only agree with a possibly wrong wire reply.
    for field, value, reason in (
        ('receipt', dict(operation_id=args[4][1]['correlation_id'], state='applied', step=99, error=None), 'original receipt differs'),
        ('receipt', dict(operation_id=args[4][1]['correlation_id'], state='applied', step=0, error={}), 'original receipt differs'),
        ('response', dict(step=99, receipt=args[0][-1]['state']['receiver']['operations'][args[4][1]['correlation_id']]['receipt']), 'original step response differs'),
        ('intent', '00' * 32, 'original intent differs'),
        ('completed_trace', '00' * 16, 'completed trace differs'),
    ):
        def change_operation(a, field=field, value=value):
            a[0][-1]['state']['receiver']['operations'][a[4][1]['correlation_id']][field] = value
        controls.append((field, change_operation, reason))
    for phase in ('queued', 'applied'):
        for field, value in (('actor', 'hub:foreign'), ('ticket', '00' * 16),
                             ('target', 'coglet:foreign'), ('method', 'manage.pause'),
                             ('step', 99), ('before_hash', '00' * 32), ('after_hash', '00' * 32)):
            def change_audit(a, field=field, value=value, phase=phase):
                audit = a[0][-1]['state']['receiver']['audit']
                next(row for row in audit if row['operation_id'] == a[4][1]['correlation_id'] and
                     row['outcome'] == phase)[field] = value
            controls.append((f'audit-{phase}-{field}', change_audit, 'original receiver audit differs'))
    for name, mutate, reason in controls:
        damaged = copy.deepcopy(args)
        mutate(damaged)
        rejects(lambda: check(*damaged), reason)
    # Damage only an intermediate original frame, retaining the correct final
    # state: a final-snapshot-only observer must not qualify this history.
    key = args[4][1]['correlation_id']
    at = next(i for i, frame in enumerate(frames[:-1])
              if frame['state']['receiver']['operations'].get(key, {}).get('receipt', {}).get('state') == 'applied')
    history_controls = (
        ('device terminal operation history differs', lambda r: r['operations'][key]['receipt'].update(step=99)),
        ('device audit history differs', lambda r: r['audit'][0].update(before_hash='00' * 32)),
        ('device message history differs', lambda r: r['messages'].update(foreign='00' * 32)),
        ('device immutable operation history differs', lambda r: r['operations'][key]['scope'].update(actor='hub:foreign')),
    )
    for reason, alter in history_controls:
        damaged_frames = copy.deepcopy(frames)
        alter(damaged_frames[at]['state']['receiver'])
        rejects(lambda: history(damaged_frames), reason)
    result['actual_evidence_corruption_controls'] = 2 + len(controls) + len(history_controls)
    require((device / 'original-device.wal').read_bytes() == raw, 'observer altered original WAL')
    return result
