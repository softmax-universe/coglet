"""Subprocess acceptance tests for the offline command (no SDK mocks)."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from tools import last_seen_replay as command

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = Path(__file__).parent / 'fixtures' / 'last_seen_replay.jsonl'


def observation(reader='r', thing='t', state='full', now_ms=0):
    return dict(reader=reader, thing=thing, state=state, now_ms=now_ms)


def recording(records):
    return b''.join((json.dumps(row, ensure_ascii=False, separators=(',', ':')) + '\n')
                    .encode('utf-8') for row in records)


class LastSeenReplayTests(unittest.TestCase):
    def invoke(self, path):
        return subprocess.run([sys.executable, '-m', 'tools.last_seen_replay', str(path)],
                              cwd=ROOT, capture_output=True, timeout=15)

    def run_bytes(self, data):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'recording.jsonl'
            path.write_bytes(data)
            return self.invoke(path)

    def success(self, records):
        result = self.run_bytes(recording(records))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b'')
        return json.loads(result.stdout)

    def refused(self, data):
        result = self.run_bytes(data)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b'')
        self.assertIn(b'refused', result.stderr)
        self.assertNotIn(b'Traceback', result.stderr)

    def test_fixture_once_only_disappearance_reappearance_and_reader_isolation(self):
        first = self.invoke(FIXTURE)
        second = self.invoke(FIXTURE)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(first.stdout, second.stdout)
        self.assertEqual(first.stderr, b'')
        self.assertEqual(json.loads(first.stdout), {
            'diffs': [
                {'reader': 'Ada', 'thing': 'chest', 'was': 'full', 'now': 'empty',
                 'now_ms': 1, 'text': 'chest was full when you last saw it. Now it is empty.'},
                {'reader': 'Ada', 'thing': 'chest', 'was': 'empty', 'now': None,
                 'now_ms': 3, 'text': 'chest was empty when you last saw it. Now it is gone.'}],
            'now_ms': 4,
            'rows': [{'reader': 'Ada', 'thing': 'chest', 'state': 'new', 'seen_ms': 4},
                     {'reader': 'Bea', 'thing': 'chest', 'state': 'full', 'seen_ms': 0}]})

    def test_initial_unchanged_and_never_seen_absence_are_silent(self):
        result = self.success([observation(), observation(now_ms=1),
                               observation(thing='missing', state=None, now_ms=2)])
        self.assertEqual(result['diffs'], [])
        self.assertEqual(result['now_ms'], 2)
        self.assertEqual(result['rows'], [dict(reader='r', thing='t', state='full', seen_ms=1)])

    def test_equal_times_empty_state_unicode_and_max_time(self):
        maximum = (1 << 64) - 1
        result = self.success([observation(reader='é', state='', now_ms=maximum),
                               observation(reader='é', state='雪', now_ms=maximum)])
        self.assertEqual(result['diffs'][0]['was'], '')
        self.assertEqual(result['rows'][0]['state'], '雪')
        self.assertEqual(result['now_ms'], maximum)

    def test_clock_is_table_wide_and_absence_advances_it(self):
        for prefix in ([observation(now_ms=2)],
                       [observation(state=None, now_ms=2)]):
            with self.subTest(prefix=prefix):
                self.refused(recording(prefix + [observation(reader='other', now_ms=1)]))

    def test_exact_fields_and_types_and_ranges(self):
        bad = [[], None, True, 1, 'text', {},
               {**observation(), 'extra': 1}]
        for field in observation():
            row = observation()
            del row[field]
            bad.append(row)
        for field in ('reader', 'thing'):
            for value in (None, False, 1, [], {}, '', 'a\n', '\x7f', '\x80', 'é' * 65):
                bad.append({**observation(), field: value})
        for value in (False, 1, [], {}, 'é' * 1025):
            bad.append(observation(state=value))
        for value in (None, False, True, 0.0, '0', [], {}, -1, 1 << 64):
            bad.append(observation(now_ms=value))
        for row in bad:
            with self.subTest(row=row):
                self.refused(recording([row]))

    def test_malformed_utf8_json_duplicates_and_truncation(self):
        valid = recording([observation(), observation(state='empty')])
        bad = [b'', b'\n', b' \n', b'{}', b'{}\n\n', b'{\n', b'{} trailing\n',
               b'\xef\xbb\xbf' + recording([observation()]), b'\xff\n',
               b'{"reader":"r","reader":"x","thing":"t","state":null,"now_ms":0}\n',
               b'{"reader":"r","thing":"t","state":NaN,"now_ms":0}\n',
               b'{"reader":"r","thing":"t","state":Infinity,"now_ms":0}\n',
               b'{"reader":"\\ud800","thing":"t","state":null,"now_ms":0}\n',
               b'{"reader":"r","thing":"t","state":"\\udfff","now_ms":0}\n',
               b'[' * 1500 + b'0' + b']' * 1500 + b'\n',
               recording([observation()])[:-1]]
        for data in bad:
            with self.subTest(data=data[:80]):
                # Prefix already generated a real diff: even late errors print nothing.
                self.refused(valid + data if data else data)

    def test_sdk_utf8_boundaries_snapshot_order_and_no_implicit_removal(self):
        result = self.success([observation(reader='z', thing='é' * 64, state='雪' * 682 + 'aa'),
                               observation(reader='a', thing='x', state=''),
                               observation(reader='z', thing='other', state=None)])
        self.assertEqual([row['reader'] for row in result['rows']], ['a', 'z'])
        self.assertEqual(len(result['rows'][1]['state'].encode()), 2048)

    def test_capacity_rejection_and_removal_frees_row(self):
        full = [observation(thing=str(i)) for i in range(4096)]
        self.assertEqual(len(self.success(full)['rows']), 4096)
        self.refused(recording(full + [observation(thing='overflow')]))
        result = self.success(full + [observation(thing='0', state=None),
                                     observation(thing='new')])
        self.assertEqual(len(result['rows']), 4096)
        self.assertEqual(len(result['diffs']), 1)

    def test_record_count_boundary(self):
        rows = [observation(state=None)] * command.MAX_RECORDS
        self.assertEqual(self.success(rows)['rows'], [])
        self.refused(recording(rows + [observation(state=None)]))

    def test_line_byte_boundary_including_lf(self):
        line = recording([observation()])
        exact = line[:-1] + b' ' * (command.MAX_LINE_BYTES - len(line)) + b'\n'
        self.assertEqual(self.run_bytes(exact).returncode, 0)
        self.refused(exact[:-1] + b' \n')

    def test_input_byte_boundary_and_oversized_file(self):
        line = recording([observation()])
        # Pad each line with legal JSON whitespace, within line and row limits.
        size = command.MAX_INPUT_BYTES // 128
        block = line[:-1] + b' ' * (size - len(line)) + b'\n'
        exact = block * 128
        self.assertEqual(len(exact), command.MAX_INPUT_BYTES)
        self.assertEqual(self.run_bytes(exact).returncode, 0)
        self.refused(exact + b'\n')

    def test_output_byte_limit_is_atomic(self):
        # Input fits 1 MiB but actual SDK diffs + text render expand past 2 MiB.
        rows = [observation(state=('a' if i % 2 else 'b') * 2048) for i in range(400)]
        data = recording(rows)
        self.assertLess(len(data), command.MAX_INPUT_BYTES)
        self.refused(data)
        self.assertEqual(len(self.success(rows[:100])['diffs']), 99)

    def test_missing_directory_fifo_and_argument_count(self):
        with tempfile.TemporaryDirectory() as directory:
            self.assertNotEqual(self.invoke(Path(directory) / 'missing').returncode, 0)
            result = self.invoke(directory)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b'')
            if hasattr(os, 'mkfifo'):
                fifo = Path(directory) / 'fifo'
                os.mkfifo(fifo)
                result = self.invoke(fifo)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, b'')
        for args in ([], [str(FIXTURE), str(FIXTURE)]):
            result = subprocess.run([sys.executable, '-m', 'tools.last_seen_replay', *args],
                                    cwd=ROOT, capture_output=True, timeout=15)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b'')


if __name__ == '__main__':
    unittest.main()
