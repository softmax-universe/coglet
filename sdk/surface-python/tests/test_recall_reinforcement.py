"""Caller-owned recall reinforcement acceptance, runnable by unittest or pytest."""
from copy import deepcopy
from dataclasses import asdict, replace
import json
import socket
import unittest
from unittest.mock import patch

from coglet_surface.recall_selection import DAY_MS, PPM, RecallRecord, chance_ppm, select_recall
from coglet_surface.recall_reinforcement import (
    MAX_STABILITY_MS, MAX_USES, RecallMemory, initialize_recall, touch_recall,
)

U64 = (1 << 64) - 1


def episode(id='ep', **kwargs):
    return initialize_recall(id, 'blue notebook', kind='episode', now_ms=0, **kwargs)


def touch(records, ids=('ep',), now=0, clock=0, **kwargs):
    return touch_recall(records, ids, now_ms=now, clock_ms=clock, **kwargs)


class RecallReinforcementTests(unittest.TestCase):
    def test_EpisodeFactInitialization(self):
        for kind, days in [('episode', 1), ('fact', 4)]:
            for weight in (1, 500, 1000, 2000, 100_000):
                with self.subTest(kind=kind, weight=weight):
                    tags = ['work']
                    memory = initialize_recall('x', 'blue', kind=kind, now_ms=17,
                                               clock_ms=16, weight_permille=weight, tags=tags)
                    self.assertEqual(memory.record.stability_ms, days * DAY_MS * weight // 1000)
                    self.assertEqual((memory.created_ms, memory.record.last_used_ms, memory.uses), (17, 17, 0))
                    tags.append('later')
                    self.assertEqual(memory.record.tags, ('work',))
        for kwargs in [dict(kind='other'), dict(kind=True), dict(weight_permille=0),
                       dict(weight_permille=100001), dict(weight_permille=True),
                       dict(now_ms=1, clock_ms=2), dict(pinned=1), dict(tags=['a b c d e f g h i']),
                       dict(id=''), dict(text=''), dict(now_ms=U64 + 1)]:
            args = dict(id='x', text='blue', kind='episode', now_ms=0)
            args.update(kwargs)
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                initialize_recall(**args)

    def test_RustGrowthVectors(self):
        # Exact sdk/memory/src/recall.rs integer formula, not the approximate
        # 0.5 stated in the idea. Literal vectors lock truncation order.
        vectors = [(0, 1000000, 86400000), (1, 900000, 216000000),
                   (7, 615227, 585065808), (10, 546711, 673862544)]
        for days, chance, stability in vectors:
            with self.subTest(days=days):
                self.assertEqual(chance_ppm(days * DAY_MS, DAY_MS), chance)
                result = touch([episode()], now=days * DAY_MS)
                self.assertEqual(result.records[0].record.stability_ms, stability)
                self.assertEqual(result.records[0].uses, 1)
                self.assertEqual(result.records[0].record.last_used_ms, days * DAY_MS)
        self.assertNotEqual(chance_ppm(10 * DAY_MS, DAY_MS), 500000)
        slow = touch([episode()], now=20 * DAY_MS, forgetfulness_permille=500)
        self.assertEqual(slow.records[0].record.stability_ms, 673862544)
        frozen = touch([episode()], now=U64, forgetfulness_permille=0)
        self.assertEqual(frozen.records[0].record.stability_ms, DAY_MS)
        saturated = touch([episode()], now=U64, forgetfulness_permille=1000000)
        self.assertEqual(saturated.records[0].record.stability_ms, 1382394816)
        self.assertEqual(chance_ppm(U64, DAY_MS), 4)

    def test_WeeklyReuse(self):
        records, clock = [episode()], 0
        for week in range(1, 13):
            now = week * 7 * DAY_MS
            if week > 2:
                self.assertGreater(chance_ppm(now - records[0].record.last_used_ms,
                                             records[0].record.stability_ms), 750000)
            result = touch(records, now=now, clock=clock)
            records, clock = result.records, result.clock_ms
        self.assertEqual(records[0].uses, 12)
        self.assertGreater(chance_ppm(14 * DAY_MS, records[0].record.stability_ms), 750000)
        self.assertLess(chance_ppm(98 * DAY_MS, DAY_MS), 250000)

    def test_PinnedAndSaturation(self):
        pin = episode(pinned=True)
        result = touch([pin], now=U64)
        self.assertEqual(result.records[0].record.stability_ms, DAY_MS)
        self.assertEqual(result.records[0].uses, 1)
        self.assertEqual(result.clock_ms, U64)
        high = replace(episode(), record=replace(episode().record, stability_ms=MAX_STABILITY_MS),
                       uses=MAX_USES)
        result = touch([high], now=U64)
        self.assertEqual(result.records[0].record.stability_ms, MAX_STABILITY_MS)
        self.assertEqual(result.records[0].uses, MAX_USES)
        again = touch(result.records, now=U64, clock=U64)
        self.assertEqual(again, result)
        # Equal time counts as use but does not grow stability.
        twice = touch([episode()], now=0)
        twice = touch(twice.records, now=0)
        self.assertEqual(twice.records[0].uses, 2)
        self.assertEqual(twice.records[0].record.stability_ms, DAY_MS)

    def test_BatchRefusalIsAtomic(self):
        good, unused = episode(), episode('unused', pinned=True)
        malformed = [
            replace(unused, kind='bad'), replace(unused, created_ms=1),
            replace(unused, uses=-1), replace(unused, uses=MAX_USES + 1),
            replace(unused, uses=True), replace(unused, record=object()),
        ]
        for field, value in [('id', ''), ('text', ''), ('tags', ['a b c d e f g h i']),
                             ('weight_permille', 0), ('pinned', 1), ('stability_ms', 0),
                             ('stability_ms', MAX_STABILITY_MS + 1), ('last_used_ms', 1),
                             ('last_used_ms', True), ('tags', ['\ud800'])]:
            malformed.append(replace(unused, record=replace(unused.record, **{field: value})))
        cases = [([good, bad], ['ep'], {}) for bad in malformed]
        cases += [([good, unused], ids, {}) for ids in [['ep', 'missing'], ['ep', 'ep'],
                   ['ep', ''], ['ep', True], ['ep'] * 2049, iter(['ep'])]]
        cases += [([good, good], [], {}), ([good] * 2049, [], {}),
                  ([good], [], dict(now_ms=1, clock_ms=2)),
                  ([good], [], dict(now_ms=True)), ([good], [], dict(clock_ms=-1)),
                  ([good], [], dict(forgetfulness_permille=1000001)),
                  ([good], [], dict(forgetfulness_permille=True)), ([object()], [], {})]
        for records, ids, overrides in cases:
            before = deepcopy(records)
            kwargs = dict(now_ms=0, clock_ms=0)
            kwargs.update(overrides)
            with self.subTest(records=repr(records)[:100], kwargs=kwargs), self.assertRaises(ValueError):
                touch_recall(records, ids, **kwargs)
            # object() copies have identity equality only.
            if not any(type(row) is object or (type(row) is RecallMemory and type(row.record) is object)
                       for row in records):
                self.assertEqual(records, before)
        # Invalid unused state must refuse even without any requested use.
        with self.assertRaises(ValueError):
            touch([good, malformed[0]], ids=[])
        records = [episode(str(i)) for i in range(2048)]
        result = touch(records, [row.record.id for row in records], now=1)
        self.assertEqual(len(result.records), 2048)
        self.assertTrue(all(row.uses == 1 for row in result.records))
        self.assertTrue(all(row.uses == 0 for row in records))
        empty = touch([], ids=[], now=9)
        with self.assertRaises(ValueError):
            touch(empty.records, ids=[], now=8, clock=empty.clock_ms)

    def test_OfflineSelectionReplay(self):
        records = [episode(tags=['work']), episode('pin', pinned=True)]
        serialized = json.dumps([asdict(row) for row in records], sort_keys=True)
        replay = []
        for row in json.loads(serialized):
            row['record'] = RecallRecord(**row['record'])
            replay.append(RecallMemory(**row))
        before = deepcopy(records)
        def run(rows):
            hits = select_recall([row.record for row in rows], 'blue', now_ms=10 * DAY_MS, seed=0)
            result = touch(rows, [hit.id for hit in hits], now=10 * DAY_MS)
            return json.dumps({'hits': [asdict(hit) for hit in hits],
                               'next': asdict(result)}, sort_keys=True)
        with patch.object(socket, 'socket', side_effect=AssertionError('offline')), \
             patch.object(socket, 'create_connection', side_effect=AssertionError('offline')):
            self.assertEqual(run(records), run(replay))
        self.assertEqual(records, before)
        select_recall([row.record for row in records], 'blue', now_ms=10 * DAY_MS, seed=0)
        self.assertEqual(records, before, 'selection must never count as use')
        detached = touch(replay, [], now=0)
        replay[0].record.tags.append('later')
        self.assertEqual(detached.records[0].record.tags, ('work',))


if __name__ == '__main__':
    unittest.main()
