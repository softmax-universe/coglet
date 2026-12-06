"""Explicit synthetic data controls for the independent replay artifact parser.
These records are NOT native execution or publication evidence.
"""
import copy
import importlib.util
import json
from pathlib import Path
from typing import Any
import unittest

HERE = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('replay_oracle', HERE / 'router2_publication_replay_oracle.py')
assert spec is not None and spec.loader is not None
oracle = importlib.util.module_from_spec(spec)
spec.loader.exec_module(oracle)


def controls():
    manifest = dict(id='synthetic-control', budgets=dict(compute=1))
    files = {'bin/step.wasm': b'parser-only-not-wasm'.hex(),
             'manifest.json': json.dumps(manifest).encode().hex()}
    setup: dict[str, Any] = dict(manifest=manifest, inputs=dict(coglet=manifest['id'], budgets=manifest['budgets']),
                 initial_files={'/code/' + k: v for k, v in files.items()})
    setup['initial_files']['/data/payload.bin'] = '420000000000f8ff'
    artifact = dict(signed=dict(files=[dict(path=k, bytes=v) for k, v in files.items()]), provenance=dict(rewritten_sha256=oracle.sha(b'parser-only-not-wasm')),
                    reproduction=dict(target=dict(coglet=manifest['id']), evidence=dict(blobs=dict(control=oracle.sha(b'control')))))
    current, records, hashes = copy.deepcopy(setup['initial_files']), [], []
    for step, seed in enumerate((0xfff8000000000042, 0xfff8000000000042, 0x7ff8000000000000)):
        message = ''.join(f'{v:016x}' for v in (seed, seed | (1 << 63), 0x7ff8000000000000,
                                              0xffc12345, 0xffc12345, 0x7fc00000))
        output = copy.deepcopy(current)
        if step < 2:
            old = bytes.fromhex(output.get('/logs/events.jsonl', ''))
            output['/logs/events.jsonl'] = (old + (json.dumps(dict(message=message)) + '\n').encode()).hex()
        tree = lambda f: oracle.model.snapshot_tree({k: bytes.fromhex(v) for k, v in f.items()})
        record = dict(step=step, seed=seed, budgets=manifest['budgets'],
                      previous=records[-1]['record_hash'] if records else None,
                      calls=[dict(op='log', argument=dict(level='info', message=message, fields={}), result=0)],
                      input_files=current, output_files=output, input_hash=tree(current), output_hash=tree(output),
                      status='committed' if step < 2 else 'aborted', failure=dict(kind='trap'), logs=[])
        record['record_hash'] = oracle.sha(oracle.model.wire.encode(record))
        records.append(record)
        hashes.append(record['output_hash'])
        current = output
    mutant = copy.deepcopy(records)
    mutant[2]['calls'][0]['argument']['message'] = '0' * 96
    mutant[2].pop('record_hash')
    mutant[2]['record_hash'] = oracle.sha(oracle.model.wire.encode(mutant[2]))
    summary = dict(wasm_sha256=artifact['provenance']['rewritten_sha256'], state_hashes=hashes,
                   trap_call_mutant_rejection='Err("replay mismatch at step 2")')
    return [setup, records, mutant, summary, artifact, {oracle.sha(b'control'): b'control'}]


class ReplayOracleControls(unittest.TestCase):
    def test_synthetic_parser_positive(self):
        self.assertEqual(oracle.check(*controls())['records'], 3)

    def test_mutations_fail_closed(self):
        for kind in ('wasm', 'record-hash', 'record-chain', 'seed', 'raw-nan', 'snapshot-hash',
                     'trap-rollback', 'host-call', 'mutant-checksum', 'mutant-earlier-step',
                     'checksum-only-rejection', 'evidence'):
            args = controls()
            setup, records, mutant, summary, artifact, blobs = args
            if kind == 'wasm':
                setup['initial_files']['/code/bin/step.wasm'] = '00'
            elif kind == 'record-hash':
                records[0]['record_hash'] = '0' * 64
            elif kind == 'record-chain':
                records[1]['previous'] = '0' * 64
            elif kind == 'seed':
                records[0]['seed'] = 0
            elif kind == 'raw-nan':
                records[0]['output_files']['/data/payload.bin'] = '000000000000f87f'
            elif kind == 'snapshot-hash':
                records[0]['output_hash'] = '0' * 64
            elif kind == 'trap-rollback':
                records[2]['logs'] = ['must roll back']
            elif kind == 'host-call':
                records[2]['calls'][0]['argument']['message'] = '0' * 96
            elif kind == 'mutant-checksum':
                mutant[2]['record_hash'] = '0' * 64
            elif kind == 'mutant-earlier-step':
                mutant[0]['seed'] = 0
            elif kind == 'checksum-only-rejection':
                summary['trap_call_mutant_rejection'] = 'Err("replay record checksum mismatch")'
            elif kind == 'evidence':
                blobs[oracle.sha(b'control')] = b'damaged'
            # Rehash original records so unrelated checksum refusal cannot hide
            # semantic observer failures (except the explicit checksum control).
            if kind != 'record-hash':
                for record in records:
                    record.pop('record_hash')
                    record['record_hash'] = oracle.sha(oracle.model.wire.encode(record))
            with self.subTest(kind=kind), self.assertRaises(ValueError):
                oracle.check(*args)


    def test_wal_parser_controls_never_repair_bytes(self):
        setup, records, *_ = controls()
        initial = {k: setup.get(k, []) for k in ('initial_timers', 'initial_actions',
                   'initial_effect_ids', 'initial_inbox_wakes', 'initial_llm_requests')}
        initial.update(manifest=setup['manifest'], initial_files=setup['initial_files'])
        frames: list[dict[str, Any]] = [dict(journal=r, state=dict(runtime=dict(initial_setup=initial,
                       files=r['output_files'], step=i + 1, previous=r['record_hash']),
                       router=dict(queue=[]))) for i, r in enumerate(records)]
        def encode(items):
            raw, previous = b'', None
            for item in items:
                item = dict(item, previous=previous)
                item['hash'] = oracle.sha(oracle.model.wire.encode(item))
                previous = item['hash']
                data = oracle.model.wire.encode(item)
                raw += len(data).to_bytes(4, 'big') + data
            return raw
        raw = encode(frames)
        self.assertEqual(oracle.check_wal(raw, setup, records), 3)
        for bad in (b'', raw[:2], raw[:-1], raw + b'\0', raw[:-1] + bytes([raw[-1] ^ 1])):
            with self.subTest(raw_length=len(bad)), self.assertRaises((ValueError, KeyError)):
                oracle.check_wal(bad, setup, records)
        for field in ('files', 'step', 'previous', 'queue', 'journal', 'initial_setup'):
            changed = copy.deepcopy(frames)
            if field in ('files', 'step', 'previous', 'initial_setup'):
                changed[-1]['state']['runtime'][field] = {} if field in ('files', 'initial_setup') else 0
            elif field == 'queue':
                changed[-1]['state']['router']['queue'] = ['unconsumed']
            else:
                changed[-1]['journal'] = None
            with self.subTest(field=field), self.assertRaises(ValueError):
                oracle.check_wal(encode(changed), setup, records)


if __name__ == '__main__':
    unittest.main()
