#!/usr/bin/env python3
"""Independent public-artifact oracle; not native execution or producer auth.

Native execution/replay must already have succeeded in the actual bridge child.
This observer rehashes original public artifacts, record chains and Git snapshots
without importing the Rust runtime or trusting its reported state-hash summary.
"""
import hashlib
import importlib.util
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('publication_snapshot_model', ROOT / 'crates/coglet-runtime/tools/generate_router2_manage_cases.py')
assert spec is not None and spec.loader is not None
model = importlib.util.module_from_spec(spec)
spec.loader.exec_module(model)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check(setup, records, mutant, summary, artifact, blobs):
    """Pure observer. Inputs to controls are labelled data, never native proof."""
    entries = artifact['signed']['files']
    require(isinstance(entries, list) and all(set(e) == {'path', 'bytes'} for e in entries),
            'initial publication must contain complete file entries')
    files = {e['path']: e['bytes'] for e in entries}
    require(len(files) == len(entries), 'duplicate signed path')
    code = {'/code/' + name: raw for name, raw in files.items()}
    require({p: v for p, v in setup['initial_files'].items() if p.startswith('/code/')} == code,
            'replay code differs from signed installed publication')
    require(json.loads(bytes.fromhex(code['/code/manifest.json'])) == setup['manifest'], 'manifest differs')
    wasm_hash = sha(bytes.fromhex(code['/code/bin/step.wasm']))
    require(wasm_hash == artifact['provenance']['rewritten_sha256'] == summary['wasm_sha256'], 'wasm pin differs')
    require(setup['inputs']['coglet'] == setup['manifest']['id'] == artifact['reproduction']['target']['coglet'], 'target differs')
    require(setup['inputs']['budgets'] == setup['manifest']['budgets'], 'budgets differ')
    require(len(records) == len(mutant) == 3, 'record count differs')
    seeds = [0xfff8000000000042, 0xfff8000000000042, 0x7ff8000000000000]
    previous = None
    previous_files = setup['initial_files']
    hashes = []
    for step, (record, seed) in enumerate(zip(records, seeds)):
        unhashed = {k: v for k, v in record.items() if k != 'record_hash'}
        require(record['record_hash'] == sha(model.wire.encode(unhashed)), 'record checksum differs')
        require(record['previous'] == previous, 'record chain differs')
        previous = record['record_hash']
        require(record['input_files'] == previous_files, 'snapshot chain differs')
        previous_files = record['output_files']
        require(record['step'] == step and record['seed'] == seed, 'step/seed differs')
        require(record['budgets'] == setup['inputs']['budgets'], 'record budgets differ')
        bits = [seed, seed | (1 << 63), 0x7ff8000000000000, 0xffc12345, 0xffc12345, 0x7fc00000]
        message = ''.join(f'{n:016x}' for n in bits)
        require(record['calls'] == [dict(op='log', argument=dict(level='info', message=message, fields={}), result=0)], 'native raw host-call differs')
        for field in ('input', 'output'):
            snapshot = record[field + '_files']
            require({p: v for p, v in snapshot.items() if p.startswith('/code/')} == code, 'record code differs')
            require(snapshot['/data/payload.bin'] == '420000000000f8ff', 'raw NaN payload normalized')
            calculated = model.snapshot_tree({p: bytes.fromhex(v) for p, v in snapshot.items()})
            require(calculated == record[field + '_hash'], 'independent Git snapshot differs')
        if step < 2:
            require(record['status'] == 'committed' and record['input_hash'] != record['output_hash'], 'commit differs')
            lines = bytes.fromhex(record['output_files']['/logs/events.jsonl']).decode().splitlines()
            require(len(lines) == step + 1 and json.loads(lines[-1])['message'] == message, 'committed log differs')
        else:
            require(record['status'] == 'aborted' and record['failure']['kind'] == 'trap', 'trap differs')
            require(record['input_files'] == record['output_files'] and record['logs'] == [], 'trap did not roll back')
        hashes.append(record['output_hash'])
    require(summary['state_hashes'] == hashes and hashes[0] != hashes[1] == hashes[2], 'summary hashes differ')
    # This is a checksum-valid changed trap observation, not malformed framing.
    require(mutant[:2] == records[:2], 'mutant changed earlier records')
    changed = json.loads(json.dumps(records[2]))
    changed['calls'][0]['argument']['message'] = '0' * 96
    changed.pop('record_hash')
    changed['record_hash'] = sha(model.wire.encode(changed))
    require(mutant[2] == changed, 'trap mutant changes something else')
    require(summary['trap_call_mutant_rejection'] == 'Err("replay mismatch at step 2")', 'not native-reexecution rejection')
    for name, digest in artifact['reproduction']['evidence']['blobs'].items():
        require(sha(blobs[digest]) == digest, f'evidence digest differs: {name}')
    return dict(records=3, committed=2, trapped=1, wasm_sha256=wasm_hash,
                logical_evidence_entries=len(artifact['reproduction']['evidence']['blobs']))


def check_wal(raw, setup, records):
    """Read original frames only; never open production recovery or repair."""
    previous, journals, state, frames = None, [], None, 0
    while raw:
        require(len(raw) >= 4, 'partial WAL header')
        length = int.from_bytes(raw[:4], 'big')
        require(0 < length <= len(raw) - 4, 'partial/empty WAL frame')
        frame = model.wire.decode(raw[4:4 + length])
        raw = raw[4 + length:]
        unhashed = {k: v for k, v in frame.items() if k != 'hash'}
        require(frame['hash'] == sha(model.wire.encode(unhashed)), 'WAL checksum differs')
        require(frame['previous'] == previous, 'WAL chain differs')
        previous, state = frame['hash'], frame['state']
        canonical_initial = {k: setup.get(k, []) for k in
                             ('initial_timers', 'initial_actions', 'initial_effect_ids',
                              'initial_inbox_wakes', 'initial_llm_requests')}
        canonical_initial.update(manifest=setup['manifest'], initial_files=setup['initial_files'])
        require(state['runtime']['initial_setup'] == canonical_initial, 'WAL initial setup differs')
        if frame['journal'] is not None:
            journals.append(frame['journal'])
        frames += 1
    require(journals == records, 'WAL journals differ from actual exported records')
    if state is None:
        raise ValueError('empty WAL')
    require(state['runtime']['files'] == records[-1]['output_files'], 'final WAL files differ')
    require(state['runtime']['step'] == 3 and state['runtime']['previous'] == records[-1]['record_hash'], 'final WAL cursor differs')
    require(state['router']['queue'] == [], 'final WAL queue not drained')
    return frames


def verify(directory):
    directory = Path(directory)
    read = lambda name: json.loads((directory / name).read_text())
    setup, records = read('replay/setup.json'), read('replay/records.json')
    result = check(setup, records,
                   read('replay/trap-call-mutant.json'), read('replay/summary.json'),
                   read('publication.json'), {p.name: p.read_bytes() for p in (directory / 'evidence').iterdir()})
    result['wal_frames'] = check_wal((directory / 'replay/local-runtime.wal').read_bytes(), setup, records)
    return result
