"""Exact envelope filters on GENERATED public archives, not execution proof."""
import copy
import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import query
from test_query import generate

SOURCE_A = 'surface:' + 'a' * 64
SOURCE_B = 'surface:' + 'b' * 64
CORRELATION_A = '1' * 32
CORRELATION_B = '2' * 32


def rehash(trace):
    previous = None
    for record in trace['records']:
        record['previous'] = previous
        record['record_hash'] = query.sha(query.cbor(
            {k: v for k, v in record.items() if k != 'record_hash'}))
        previous = record['record_hash']


def batches():
    trace = generate(3)
    for step, record in enumerate(trace['records']):
        original = record['events'][0]
        # Source A and correlation A occur separately as well as together.
        record['events'] = []
        for source, correlation, kind, seq in (
                (SOURCE_B, CORRELATION_A, 'runtime.timer', 90 + step),
                (SOURCE_A, CORRELATION_B, 'sim.gridbot_state', step * 2),
                (SOURCE_A, CORRELATION_A, 'sim.gridbot_state', step * 2 + 1)):
            event = copy.deepcopy(original)
            event.update(source=source, correlation_id=correlation, kind=kind, seq=seq)
            # Deliberate envelope-looking decoys inside payload.
            event['payload'].update(source=SOURCE_A, correlation_id=CORRELATION_A,
                                    kind='sim.gridbot_state')
            record['events'].append(event)
    rehash(trace)
    return trace


class IdentityFilterTests(unittest.TestCase):
    # Copy helpers instead of importing QueryTests so discovery does not rerun
    # the original suite from this module.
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
        return subprocess.run(
            [sys.executable, str(Path(query.__file__)), str(self.path), *args],
            capture_output=True, timeout=10)

    def test_exact_envelope_not_payload_prefix_regex_or_case_fold(self):
        trace = batches()
        self.write(trace)
        for options, indexes in (
                ({'event_source': SOURCE_A}, [1, 2]),
                ({'correlation_id': CORRELATION_A}, [0, 2]),
                ({'event_source': SOURCE_A, 'correlation_id': CORRELATION_A}, [2])):
            with self.subTest(options=options):
                result = self.result(**options)
                self.assertEqual([(r['step'], r['event_index']) for r in result['rows']],
                                 [(s, i) for s in range(3) for i in indexes])
        for options in ({'event_source': SOURCE_A[:-1]},
                        {'event_source': SOURCE_A.upper()},
                        {'event_source': 'surface:.*'},
                        {'correlation_id': CORRELATION_A[:-1]},
                        {'correlation_id': '.*'},
                        {'correlation_id': 'A' * 32}):
            with self.subTest(options=options):
                self.assertEqual(self.result(**options)['matching_count'], 0)

    def test_same_event_kind_source_and_correlation_composition(self):
        self.write(batches())
        for options in (
                dict(kind='runtime.timer', event_source=SOURCE_A),
                dict(kind='runtime.timer', event_source=SOURCE_A, correlation_id=CORRELATION_A),
                dict(event_source=SOURCE_B, correlation_id=CORRELATION_B)):
            with self.subTest(options=options):
                self.assertEqual(self.result(**options)['rows'], [])
        options = dict(start=1, end=3, kind='sim.gridbot_state', event_source=SOURCE_A,
                       correlation_id=CORRELATION_A, contains='"steps":1')
        self.assertEqual([(r['step'], r['event_index']) for r in self.result(**options)['rows']],
                         [(1, 2)])
        options['contains'] = 'no such payload'
        self.assertEqual(self.result(**options)['matching_count'], 0)

    def test_order_exact_rows_input_hash_count_and_cli_parity(self):
        trace = batches()
        raw = self.write(trace)
        options = dict(event_source=SOURCE_A, start=1, end=3)
        result = self.result(**options)
        expected = [dict(step=r['step'], event_index=i, event=e)
                    for r in trace['records'][1:3] for i, e in enumerate(r['events'])
                    if e['source'] == SOURCE_A]
        self.assertEqual(result['rows'], expected)
        self.assertEqual(result['input_sha256'], hashlib.sha256(raw).hexdigest())
        count = self.result(**options, count=True)
        self.assertEqual(count, {k: v for k, v in result.items() if k != 'rows'})
        args = ('--event-source', SOURCE_A, '--start-step', '1', '--end-step', '3')
        cli = self.cli(*args)
        self.assertEqual(cli.returncode, 0, cli.stderr)
        self.assertEqual(cli.stdout, query.query_file(self.path, **options))
        self.assertEqual(json.loads(self.cli(*args, '--count').stdout), count)
        cli = self.cli('--correlation-id', CORRELATION_B, '--event-source', SOURCE_A,
                       '--event-kind', 'sim.gridbot_state', '--contains', '雪')
        self.assertEqual(cli.returncode, 0, cli.stderr)
        self.assertEqual(json.loads(cli.stdout), self.result(
            correlation_id=CORRELATION_B, event_source=SOURCE_A,
            kind='sim.gridbot_state', contains='雪'))
        self.assertEqual(self.path.read_bytes(), raw)
        self.assertEqual(query.query_file(self.path), query.query_file(
            self.path, event_source=None, correlation_id=None))

    def test_filter_bounds_before_archive_read(self):
        for name in ('event_source', 'correlation_id'):
            for value in ('', 'a' * 257, '雪' * 86, 1, True, [], {}, b'bytes'):
                with self.subTest(name=name, value=value):
                    with patch.object(query, 'read_archive') as read:
                        with self.assertRaises(query.Refusal):
                            self.result(**{name: value})
                        read.assert_not_called()
            with patch.object(query, 'read_archive') as read:
                with self.assertRaises(UnicodeError):
                    self.result(**{name: '\ud800'})
                read.assert_not_called()
        self.write(batches())
        for flag in ('--event-source', '--correlation-id'):
            for value in ('', 'SECRET' * 43, '雪' * 86):
                result = self.cli(flag, value)
                self.assertEqual((result.returncode, result.stdout), (2, b''))
                self.assertNotIn(b'SECRET', result.stderr)
        # Like existing filters, bounded nonidentities simply match nothing.
        for name in ('event_source', 'correlation_id'):
            for value in ('a' * 256, '雪' * 85 + 'a'):
                self.assertEqual(self.result(**{name: value})['matching_count'], 0)

    def test_hidden_private_malformed_and_hash_failure_refuse_whole_query(self):
        for mutation in ('private', 'source', 'correlation', 'hash'):
            trace = batches()
            event = trace['records'][2]['events'][0]
            if mutation == 'private':
                event.update(kind='speech.heard', payload={'text': 'SECRET'})
            elif mutation == 'source':
                event['source'] = 'SECRET'
            elif mutation == 'correlation':
                event['correlation_id'] = 'SECRET'
            else:
                event['payload']['text'] = 'SECRET'
            if mutation != 'hash':
                rehash(trace)
            self.write(trace)
            for count in ((), ('--count',)):
                # Hidden by range AND both identities; still full validation.
                result = self.cli('--end-step', '1', '--event-source', SOURCE_A,
                                  '--correlation-id', CORRELATION_B, *count)
                self.assertEqual((result.returncode, result.stdout), (2, b''), mutation)
                self.assertNotIn(b'SECRET', result.stderr)

    def test_limits_still_all_or_nothing_with_identity_filters(self):
        self.write(batches())
        for flag in ('--max-rows', '--max-output-bytes', '--max-events', '--max-work'):
            result = self.cli('--event-source', SOURCE_A, '--correlation-id', CORRELATION_A,
                              flag, '1')
            self.assertEqual((result.returncode, result.stdout), (2, b''), flag)
        # Archive-wide event ceiling cannot be evaded by a zero-match identity.
        result = self.cli('--event-source', 'not-present', '--max-events', '1', '--count')
        self.assertEqual((result.returncode, result.stdout), (2, b''))


if __name__ == '__main__':
    unittest.main()
