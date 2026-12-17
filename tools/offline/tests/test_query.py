"""Offline integration/adversarial tests; generated data is NOT execution proof."""
import copy
import hashlib
import json
import lzma
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time
import unittest

from tools.offline import query
from tools.offline.tests import command

CLI = command('journal-query')

ROOT = Path(__file__).resolve().parents[3]


def base_trace():
    # Existing normative valid archive with pinned Wasm/manifest/provenance.
    cases = json.loads((ROOT / 'conformance/abi/executable-archive.json').read_bytes())
    case = next(c for c in cases if c['name'] == 'executable-provenance-control')
    return copy.deepcopy(case['steps'][0]['send']['trace'])


def generate(steps):
    trace = base_trace()
    record = trace['records'][0]
    manifest = query.decode_cbor(bytes.fromhex(trace['blobs'][trace['manifest_hash']]))
    manifest['subscriptions'] = ['sim.gridbot_state']
    raw_manifest = query.cbor(manifest)
    trace['manifest_hash'] = query.sha(raw_manifest)
    trace['blobs'][trace['manifest_hash']] = raw_manifest.hex()
    record['manifest_hash'] = trace['manifest_hash']
    files = copy.deepcopy(trace['initial_files'])
    state = query.tree_hash(files)
    trace['initial_hash'] = trace['final_hash'] = state
    trace['trailing_boundary'] = None
    trace['records'] = []
    previous = None
    for step in range(steps):
        row = copy.deepcopy(record)
        row.update(step=step, logical_time=step, seed=step, previous=previous,
                   boundary=[], calls=[], actions=[], timers=[], llm_requests=[], logs=[],
                   input_files=files, output_files=files, before_hash=state,
                   input_hash=state, output_hash=state, status='committed')
        row.pop('failure', None)
        row['events'] = [dict(kind='sim.gridbot_state', source='surface:' + 'a' * 64,
                              correlation_id='1' * 32, seq=step, logical_time=step,
                              payload=dict(steps=step, label='café 雪 🦊', done=False))]
        row['record_hash'] = query.sha(query.cbor({k: v for k, v in row.items() if k != 'record_hash'}))
        previous = row['record_hash']
        trace['records'].append(row)
    return trace


class ArchiveFixture:
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.path = Path(self.temp.name) / 'export.json'

    def write(self, trace):
        raw = query.dump(trace)
        self.path.write_bytes(raw)
        return raw

    def result(self, **kwargs):
        return json.loads(query.query_file(self.path, **kwargs))

    def cli(self, *args):
        return subprocess.run([*CLI, str(self.path), *args],
                              capture_output=True, timeout=10)


class QueryTests(ArchiveFixture, unittest.TestCase):
    def refuse(self, trace):
        self.write(trace)
        result = self.cli('--count')
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(result.stdout, b'')
        self.assertNotIn(b'SECRET', result.stderr)

    def test_empty_and_range_boundaries(self):
        self.write(generate(0))
        self.assertEqual(self.result()['rows'], [])
        self.assertEqual(self.result(count=True)['matching_count'], 0)
        self.write(generate(3))
        self.assertEqual([r['step'] for r in self.result(start=1, end=3)['rows']], [1, 2])
        self.assertEqual(self.result(start=3, end=3)['rows'], [])
        for opts in (dict(start=-1), dict(start=2, end=1), dict(end=4), dict(start=True)):
            with self.subTest(opts=opts), self.assertRaises(query.Refusal):
                self.result(**opts)

    def test_exact_unicode_literal_counts_and_hash(self):
        trace = generate(3)
        raw = self.write(trace)
        result = self.result(contains='café 雪 🦊', kind='sim.gridbot_state')
        self.assertEqual(result['matching_count'], 3)
        self.assertEqual(result['input_sha256'], hashlib.sha256(raw).hexdigest())
        self.assertEqual([r['event'] for r in result['rows']], [r['events'][0] for r in trace['records']])
        self.assertEqual(self.result(kind='sim.gridbot')['matching_count'], 0)
        self.assertEqual(self.result(contains='.*')['matching_count'], 0)
        self.assertEqual(self.result(count=True, start=1, end=2)['matching_count'], 1)
        self.assertEqual(self.path.read_bytes(), raw)
        self.assertEqual(self.cli().stdout, query.query_file(self.path))
        self.path.write_bytes(raw + b'\n')
        self.assertNotEqual(self.result()['input_sha256'], result['input_sha256'])

    def test_stable_recorded_order_not_cross_source_seq(self):
        trace = generate(1)
        event = copy.deepcopy(trace['records'][0]['events'][0])
        event.update(source='surface:' + 'b' * 64, seq=99)
        trace['records'][0]['events'].insert(0, event)
        row = trace['records'][0]
        row['record_hash'] = query.sha(query.cbor({k: v for k, v in row.items() if k != 'record_hash'}))
        self.write(trace)
        rows = self.result()['rows']
        self.assertEqual([r['event']['seq'] for r in rows], [99, 0])
        self.assertEqual([r['event_index'] for r in rows], [0, 1])

    def test_malformed_partial_duplicate_numbers_and_unicode(self):
        for raw in (b'', b'{', b'{"records":[]}garbage', b'{"records":[],"records":[]}',
                    b'\xff', b'{"a":NaN}', b'{"a":1.2}', b'{"a":"\\ud800"}',
                    b'[' * 1100, b'{"SECRET":'):
            with self.subTest(raw=raw[:40]):
                self.path.write_bytes(raw)
                result = self.cli()
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b'')
                self.assertNotIn(b'SECRET', result.stderr)
        self.write(generate(1))
        self.path.write_bytes(self.path.read_bytes()[:-1])
        self.assertEqual(self.cli().returncode, 2)

    def test_projection_mixed_version_identity_and_chain_refusal(self):
        self.refuse(dict(records=[]))
        for mutate in (
            lambda t: t.pop('initial_effect_ids'),
            lambda t: t.update(version='1.2'),
            lambda t: t.update(initial_reads={}),
            lambda t: t['records'][0].update(version='0.2'),
            lambda t: t['records'][0].update(step=1),
            lambda t: t['records'][0].update(coglet='coglet:' + 'f' * 64),
            lambda t: t['records'][1].update(previous=None),
            lambda t: t['records'][1].update(logical_time=-1),
            lambda t: t['records'][0]['events'][0]['payload'].update(label='changed'),
            lambda t: t.update(final_hash='0' * 64),
            lambda t: t['blobs'].update({'0' * 64: '00'}),
        ):
            trace = generate(2)
            mutate(trace)
            self.refuse(trace)

    def test_private_or_unknown_records_refused_even_outside_range(self):
        for kind in ('speech.heard', 'people.person_upsert', 'messaging.chat_message',
                     'browser.snapshot', 'unknown.public_looking'):
            trace = generate(2)
            trace['records'][1]['events'][0].update(kind=kind, payload={'text': 'SECRET'})
            row = trace['records'][1]
            row['record_hash'] = query.sha(query.cbor({k: v for k, v in row.items() if k != 'record_hash'}))
            self.write(trace)
            result = self.cli('--end-step', '0', '--count')
            self.assertEqual((result.returncode, result.stdout), (2, b''))
        trace = generate(0)
        trace['initial_files']['/data/runtime/heard.cbor'] = '00'
        trace['initial_hash'] = trace['final_hash'] = query.tree_hash(trace['initial_files'])
        self.refuse(trace)

    def test_partial_and_private_inbox_refused(self):
        for text in ('SECRET', '{"event":{"kind":"speech.heard","payload":{"text":"SECRET"}}}\n'):
            trace = generate(0)
            trace['initial_files']['/data/inbox.jsonl'] = text.encode().hex()
            trace['initial_hash'] = trace['final_hash'] = query.tree_hash(trace['initial_files'])
            self.refuse(trace)

    def test_resource_limits_no_partial_success(self):
        self.write(generate(2))
        for flag in ('--max-input-bytes', '--max-line-bytes', '--max-steps',
                     '--max-events', '--max-output-bytes', '--max-rows', '--max-work'):
            with self.subTest(flag=flag):
                result = self.cli(flag, '1')
                self.assertEqual((result.returncode, result.stdout), (2, b''))
        for args in (('--max-work', '0'), ('--max-steps', '4097'),
                     ('--contains', '雪' * 86), ('--contains', '')):
            self.assertEqual(self.cli(*args).returncode, 2)
        self.path.unlink()
        self.path.mkdir()
        self.assertEqual(self.cli().returncode, 2)
        self.path.rmdir()
        os.mkfifo(self.path)
        self.assertEqual(self.cli().returncode, 2)
        self.path.unlink()
        self.path.symlink_to(ROOT / 'Cargo.toml')
        self.assertEqual(self.cli().returncode, 2)

    def test_real_runtime_archive_exact_observations(self):
        fixture = ROOT / 'tools/visualizer/native/fixtures/m2-gridbot-trace.json.xz'
        # Explicit fixture selection/decompression belongs to the operator/test,
        # NOT the query CLI (which accepts plain exported JSON only).
        raw = lzma.decompress(fixture.read_bytes())
        provenance = json.loads((fixture.parent / 'provenance.json').read_bytes())
        self.assertEqual(query.sha(raw), provenance['canonical_trace_sha256'])
        self.path.write_bytes(raw)
        trace = json.loads(raw)
        expected = [dict(step=r['step'], event_index=i, event=e)
                    for r in trace['records'][1:8] for i, e in enumerate(r['events'])
                    if e['kind'] == 'sim.gridbot_state']
        result = self.result(start=1, end=8, kind='sim.gridbot_state')
        self.assertEqual(result['rows'], expected)
        self.assertEqual(result['matching_count'], 4)
        self.assertEqual(self.result(contains='"done":true')['rows'][0]['step'], 7)
        self.assertEqual(query.sha(self.path.read_bytes()), provenance['canonical_trace_sha256'])

    def test_1000_step_generated_valid_archive(self):
        trace = generate(1000)
        raw = self.write(trace)
        timings = []
        for _ in range(3):
            start = time.perf_counter()
            result = self.result(start=100, end=900, contains='雪', count=True)
            timings.append((time.perf_counter() - start) * 1000)
            self.assertEqual(result['matching_count'], 800)
        exact = self.result(start=999, end=1000)['rows'][0]['event']
        self.assertEqual(exact, trace['records'][999]['events'][0])
        self.assertEqual(query.sha(self.path.read_bytes()), query.sha(raw))
        print(f'\n1000-step generated schema/integrity fixture: {len(raw)} bytes '
              f'sha256={query.sha(raw)} median={statistics.median(timings):.3f}ms '
              f'(full validation + count, 3 runs; target <50ms, not enforced)')


if __name__ == '__main__':
    if sys.argv[1:2] == ['--generate']:
        Path(sys.argv[2]).write_bytes(query.dump(generate(1000)))
    else:
        unittest.main()
