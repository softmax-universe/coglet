"""Deterministic caller-owned retention, explicit use and reporting-only sweep."""
import dataclasses
import doctest
import math
import sys
import unittest

from coglet_surface import retention_decay as decay
from coglet_surface.retention_decay import (
    MAX_RETENTION_RECORDS, RetentionRecord, RetentionSweep, RetentionTable,
)


class RetentionDecayTests(unittest.TestCase):
    def episode(self, id='e', **kwargs):
        return RetentionRecord.create(id, 'A "quoted" memory.\nYou: café\u0301',
                                      'episode', **kwargs)

    def test_formula_and_initial_stability(self):
        episode = self.episode()
        fact = RetentionRecord.create('f', '', 'fact', weight=2)
        self.assertEqual(episode.stability, 1)
        self.assertEqual(fact.stability, 8)
        self.assertEqual(episode.retention(0), 1)
        self.assertAlmostEqual(episode.retention(81 / 19), 1 / math.sqrt(2))
        self.assertAlmostEqual(episode.retention(10), math.sqrt(81 / 271))
        self.assertAlmostEqual(episode.retention(10), .5467110653)
        self.assertGreater(fact.retention(10), episode.retention(10))
        self.assertEqual(self.episode(weight=3).stability, 3)

    def test_explicit_use_strengthens_and_preserves_record(self):
        original = self.episode(weight=2, now=3)
        used = original.use(10)
        self.assertAlmostEqual(used.stability,
                               2 * (1 + 15 * (1 - original.retention(10))))
        self.assertEqual(used.last_used, 10)
        self.assertEqual(used.retention(10), 1)
        for field in ('id', 'text', 'weight', 'kind', 'pinned'):
            self.assertEqual(getattr(used, field), getattr(original, field))
        self.assertEqual(original.last_used, 3)
        self.assertEqual(original.stability, 2)
        self.assertEqual(original.use(3), original)
        weekly = self.episode()
        for now in range(7, 71, 7):
            weekly = weekly.use(now)
        self.assertGreater(weekly.retention(100), .75)
        self.assertGreater(weekly.retention(100), self.episode().retention(100))
        with self.assertRaises(dataclasses.FrozenInstanceError):
            used.text = 'rewritten'

    def test_pinned_protection(self):
        pinned = self.episode(pinned=True)
        self.assertEqual(pinned.retention(sys.float_info.max), 1)
        used = pinned.use(100)
        self.assertEqual(used.stability, pinned.stability)
        self.assertEqual(used.last_used, 100)
        table = RetentionTable()
        table.add(pinned)
        self.assertEqual(table.sweep(100000).ids, ())
        for bad in (-1, float('inf'), float('nan')):
            with self.assertRaises(ValueError):
                pinned.retention(bad)
        with self.assertRaises(ValueError):
            used.retention(99)

    def test_strict_threshold_and_page_bounds(self):
        threshold_time = 1215
        # Exact binary64 boundary: (19/81 * 1215) / 19 == 15.
        self.assertEqual(self.episode(weight=19).retention(threshold_time), .25)
        table = RetentionTable(capacity=4)
        table.add(self.episode('z', weight=19))
        table.add(self.episode('a', weight=38))
        table.add(self.episode('p', pinned=True))
        table.add(self.episode('b', weight=19))
        before = table.snapshot()
        self.assertEqual(table.sweep(threshold_time), RetentionSweep((), None))
        now = threshold_time + .001
        self.assertEqual(table.sweep(now, limit=1), RetentionSweep(('z',), 1))
        self.assertEqual(table.sweep(now, start=1, limit=2), RetentionSweep((), 3))
        self.assertEqual(table.sweep(now, start=3, limit=1), RetentionSweep(('b',), None))
        self.assertEqual(table.sweep(now, start=4), RetentionSweep((), None))
        self.assertEqual(table.sweep(now).ids, ('z', 'b'))
        self.assertEqual(table.snapshot(), before)
        self.assertEqual(RetentionTable().sweep(0), RetentionSweep((), None))

    def test_capacity_duplicate_and_unknown_atomicity(self):
        table = RetentionTable(capacity=1)
        table.add(self.episode())
        before = table.snapshot()
        for record in (self.episode(), self.episode('other')):
            with self.assertRaises(ValueError):
                table.add(record)
            self.assertEqual(table.snapshot(), before)
        for id in ('absent', None, [], True):
            with self.assertRaises(ValueError):
                table.use(id, 100)
            self.assertEqual(table.snapshot(), before)
        for record in (None, {}, 'e'):
            with self.assertRaises(ValueError):
                table.add(record)
        full = RetentionTable()
        for i in range(MAX_RETENTION_RECORDS):
            full.add(self.episode(str(i)))
        self.assertEqual(len(full.snapshot()), MAX_RETENTION_RECORDS)
        self.assertEqual(full.sweep(0, limit=MAX_RETENTION_RECORDS).next_offset, None)
        with self.assertRaises(ValueError):
            full.add(self.episode('overflow'))
        for capacity in (0, -1, MAX_RETENTION_RECORDS + 1, True, 1.0, math.nan, math.inf):
            with self.assertRaises(ValueError):
                RetentionTable(capacity)

    def test_nonfinite_negative_and_wrong_types(self):
        bad_numbers = [math.nan, math.inf, -math.inf, -1, True, '1', None, 10**400]
        for name in ('weight', 'stability', 'last_used'):
            for bad in bad_numbers + ([0] if name != 'last_used' else []):
                fields = dict(id='e', text='', kind='episode', weight=1,
                              stability=1, last_used=0)
                fields[name] = bad
                with self.subTest(name=name, bad=bad), self.assertRaises(ValueError):
                    RetentionRecord(**fields)
        for kwargs in ({'id': ''}, {'id': 1}, {'text': None}, {'kind': 'other'},
                       {'kind': []}, {'pinned': 1}):
            fields = dict(id='e', text='', kind='episode', weight=1,
                          stability=1, last_used=0)
            fields.update(kwargs)
            with self.assertRaises(ValueError):
                RetentionRecord(**fields)
        table = RetentionTable()
        table.add(self.episode(now=5))
        for now in bad_numbers + [4]:
            before = table.snapshot()
            for operation in (lambda: table.use('e', now), lambda: table.sweep(now)):
                with self.assertRaises(ValueError):
                    operation()
                self.assertEqual(table.snapshot(), before)
        for name, values in [('limit', [0, -1, 4097, True, 1.5, math.nan, math.inf]),
                             ('start', [-1, 2, True, 0.0, math.nan, math.inf])]:
            for value in values:
                with self.assertRaises(ValueError):
                    table.sweep(5, **{name: value})
        self.assertEqual(table.snapshot(), (self.episode(now=5),))

    def test_arithmetic_overflow_atomicity(self):
        with self.assertRaises(ValueError):
            RetentionRecord.create('f', '', 'fact', weight=sys.float_info.max)
        tiny = self.episode(weight=math.ulp(0.0))
        table = RetentionTable()
        table.add(self.episode('normal'))
        table.add(tiny)
        before = table.snapshot()
        # A later invalid record must not publish earlier sweep candidates.
        with self.assertRaises(ValueError):
            table.sweep(sys.float_info.max)
        with self.assertRaises(ValueError):
            table.use('e', 1)
        self.assertEqual(table.snapshot(), before)
        huge = self.episode(weight=sys.float_info.max)
        table2 = RetentionTable()
        table2.add(huge)
        with self.assertRaises(ValueError):
            table2.use('e', sys.float_info.max)
        self.assertEqual(table2.snapshot(), (huge,))

    def test_page_validates_only_visited_records_and_use_is_per_record(self):
        table = RetentionTable()
        table.add(self.episode('a'))
        table.add(self.episode('b', now=100))
        self.assertEqual(table.sweep(10, limit=1).next_offset, 1)
        with self.assertRaises(ValueError):
            table.sweep(10, start=1, limit=1)
        table.use('a', 10)
        table.use('a', 10)  # Equal logical times are allowed.
        before = table.snapshot()
        with self.assertRaises(ValueError):
            table.use('a', 9)
        self.assertEqual(table.snapshot(), before)
        self.assertEqual(tuple(r.id for r in before), ('a', 'b'))

    def test_replay_and_runnable_usage(self):
        def replay():
            table = RetentionTable(capacity=2)
            table.add(self.episode('b'))
            table.add(self.episode('a', weight=4))
            table.get('b').retention(5)  # Inspection never strengthens.
            table.use('b', 7)
            return table.snapshot(), table.sweep(500).ids
        self.assertEqual(replay(), replay())
        result = doctest.testmod(decay)
        self.assertEqual(result.failed, 0)
        self.assertGreater(result.attempted, 0)


if __name__ == '__main__':
    unittest.main()
