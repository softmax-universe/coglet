"""Whole-snapshot refusal and one-hop advisory presentation contracts."""
from copy import deepcopy
import itertools
import unittest

from coglet_surface.memory_view_projection import (
    MemoryViewGroup as Group, MemoryViewRecord as Record,
    MemoryViewSharing as Sharing, project_memory_view as project,
)


class MemoryViewProjectionTests(unittest.TestCase):
    def setUp(self):
        self.records = [Record('m1', 'ann', ['ann', 'bob']), Record('m2', 'cy')]

    def crew(self, members=('ann', 'bob', 'cy'), sharing=Sharing.SHARED):
        return [Group('crew', sharing, list(members))]

    def test_shared_view_departure_and_unchanged_snapshot(self):
        groups = self.crew()
        before = deepcopy((self.records, groups))
        for reader in ('ann', 'bob', 'cy'):
            self.assertEqual(project(self.records, reader, groups=groups), ('m1', 'm2'))
        departed = self.crew(('ann', 'bob'))
        self.assertEqual(project(self.records, 'cy', groups=departed), ('m2',))
        self.assertEqual(project(self.records, 'ann', groups=departed), ('m1',))
        self.assertEqual(project(self.records, 'bob', groups=departed), ('m1',))
        self.assertEqual((self.records, groups), before)
        # Rejoining recovers presentation, but never changes witness metadata.
        self.assertEqual(project(self.records, 'cy', groups=groups), ('m1', 'm2'))
        self.assertEqual(self.records[1].witness_ids, ())

    def test_per_character_and_writer_as_witness(self):
        groups = self.crew(sharing=Sharing.PER_CHARACTER)
        self.assertEqual(project(self.records, 'ann', groups=groups), ('m1',))
        self.assertEqual(project(self.records, 'bob', groups=groups), ('m1',))
        self.assertEqual(project(self.records, 'cy', groups=groups), ('m2',))
        self.assertEqual(project([Record('r', 'writer')], 'writer'), ('r',))
        self.assertEqual(project([Record('r', 'ann', ['ann'])], 'ann'), ('r',))
        self.assertEqual(project(self.records, 'outsider', groups=groups), ())

    def test_multiple_groups_do_not_transfer_witnesses(self):
        records = [Record('r', 'ann')]
        groups = [Group('ab', Sharing.SHARED, ['ann', 'bob']),
                  Group('bc', Sharing.SHARED, ['bob', 'cy']),
                  Group('ac', Sharing.PER_CHARACTER, ['ann', 'cy'])]
        self.assertEqual(project(records, 'bob', groups=groups), ('r',))
        self.assertEqual(project(records, 'cy', groups=groups), ())
        self.assertEqual(project(records, 'bob', groups=groups[1:]), ())
        # A separate actual witness can supply knowledge through another group.
        records = [Record('r', 'ann', ['cy'])]
        self.assertEqual(project(records, 'bob', groups=groups[1:]), ('r',))
        self.assertEqual(project(records, 'bob', groups=[]), ())

    def test_raw_unicode_identity_and_utf8_order(self):
        composed, decomposed = '\u00e9', 'e\u0301'
        ids = [composed, decomposed, 'a', 'A', '\U0001f600', '\ue000']
        records = [Record(i, composed) for i in ids]
        expected = tuple(sorted(ids, key=lambda s: s.encode('utf-8')))
        for order in (records, list(reversed(records))):
            self.assertEqual(project(order, composed), expected)
            self.assertEqual(project(order, decomposed), ())
        groups = [Group(composed, Sharing.SHARED, [composed, decomposed]),
                  Group(decomposed, Sharing.PER_CHARACTER, [])]
        self.assertEqual(project(records, decomposed, groups=groups), expected)
        self.assertEqual(project([Record('r', 'x', [composed, decomposed])], decomposed), ('r',))
        self.assertEqual(project([Record('r', 'A')], 'a'), ())
        self.assertEqual(project([Record('r', ' ann ')], 'ann'), ())

    def test_invalid_ids_in_every_position_even_excluded(self):
        invalid = ['', '\0', 'a\n', '\x7f', '\x85', '\ud800', 'é' * 65,
                   'a' * 129, None, True, 1, b'a', [], {}]
        for value in invalid:
            cases = [([Record(value, 'ann')], 'outside', []),
                     ([Record('r', value)], 'outside', []),
                     ([Record('r', 'ann', [value])], 'outside', []),
                     ([], value, []),
                     ([], 'outside', [Group(value, Sharing.PER_CHARACTER)]),
                     ([], 'outside', [Group('g', Sharing.PER_CHARACTER, [value])])]
            for records, reader, groups in cases:
                with self.subTest(value=repr(value), records=records, groups=groups):
                    with self.assertRaises(ValueError):
                        project(records, reader, groups=groups)
        maximum = 'é' * 64
        self.assertEqual(project([Record(maximum, maximum, [maximum])], maximum,
                                 groups=[Group(maximum, Sharing.SHARED, [maximum])]), (maximum,))

    def test_duplicates_in_excluded_records_and_unused_groups(self):
        cases = [([Record('r', 'ann'), Record('r', 'bob')], []),
                 ([Record('r', 'ann', ['bob', 'bob'])], []),
                 ([], [Group('g', Sharing.SHARED), Group('g', Sharing.PER_CHARACTER)]),
                 ([], [Group('g', Sharing.PER_CHARACTER, ['ann', 'ann'])])]
        for records, groups in cases:
            with self.subTest(records=records, groups=groups):
                with self.assertRaises(ValueError):
                    project(records, 'outside', groups=groups)
        # IDs may recur across collections, and writer may be explicit once.
        self.assertEqual(project([Record('a', 'a', ['a'])], 'a',
                                 groups=[Group('a', Sharing.SHARED, ['a'])]), ('a',))

    def test_inclusive_bounds_and_limit_plus_one(self):
        records = [Record(f'r{i}', 'ann') for i in range(2048)]
        groups = [Group(f'g{i}', Sharing.PER_CHARACTER) for i in range(64)]
        witnesses = [f'w{i}' for i in range(64)]
        self.assertEqual(len(project(records, 'ann', groups=groups)), 2048)
        self.assertEqual(project([Record('r', 'w0', witnesses)], 'w63'), ('r',))
        self.assertEqual(project([Record('r', 'writer', witnesses[:63])], 'writer'), ('r',))
        self.assertEqual(project([Record('r', 'w0')], 'w63',
                                 groups=[Group('g', Sharing.SHARED, witnesses)]), ('r',))
        cases = [(records + [Record('extra', 'ann')], []),
                 ([], groups + [Group('extra', Sharing.PER_CHARACTER)]),
                 ([Record('r', 'w0', witnesses + ['extra'])], []),
                 ([Record('r', 'extra', witnesses)], []),
                 ([], [Group('g', Sharing.PER_CHARACTER, witnesses + ['extra'])])]
        for rows, gs in cases:
            with self.assertRaises(ValueError):
                project(rows, 'outside', groups=gs)
        self.assertEqual(project([Record('r', 'ann')], 'ann'), ('r',))

    def test_strict_python_types_without_coercion(self):
        class ListSubclass(list):
            pass
        class StrSubclass(str):
            pass
        class RecordSubclass(Record):
            pass
        class GroupSubclass(Group):
            pass
        wrong_collections = [None, True, 1, 64, 2048, 'ann', b'ann', {}, set(),
                             iter([]), ListSubclass()]
        for collection in wrong_collections:
            for records, groups in ((collection, []), ([], collection)):
                with self.assertRaises(ValueError):
                    project(records, 'ann', groups=groups)
            with self.assertRaises(ValueError):
                project([Record('r', 'ann', collection)], 'outside')
            with self.assertRaises(ValueError):
                project([], 'outside', groups=[Group('g', Sharing.SHARED, collection)])
        for item in (None, True, 1, {}, ('r', 'ann'), RecordSubclass('r', 'ann')):
            with self.assertRaises(ValueError):
                project([item], 'ann')
        for item in (None, True, 1, {}, GroupSubclass('g', Sharing.SHARED)):
            with self.assertRaises(ValueError):
                project([], 'ann', groups=[item])
        for sharing in ('shared', 'per_character', None, True, 0, 1):
            with self.assertRaises(ValueError):
                project([], 'ann', groups=[Group('g', sharing)])
        with self.assertRaises(ValueError):
            project([], StrSubclass('ann'))
        # There are no configurable numeric limits accepting bool-as-int.
        for value in (True, False, 0, 128):
            with self.assertRaises(ValueError):
                project([Record('r', 'ann', [value])], 'outside')

    def test_offline_projection_recall_rendering_example(self):
        from examples.memory_view_departure import departure_demo
        from unittest.mock import patch
        # No network or model is needed, including during exact replay.
        with patch('socket.socket', side_effect=AssertionError('offline only')):
            first = departure_demo()
            self.assertEqual(first, departure_demo())
        self.assertEqual(len(first['bob before']), 2)
        self.assertEqual(len(first['bob after']), 1)
        self.assertEqual(first['cy after'], ('lantern oil is stored in the cellar',))

    def test_empty_and_tuple_inputs_and_permutations(self):
        self.assertEqual(project((), 'reader'), ())
        records = (Record('b', 'ann', ('bob',)), Record('a', 'cy'))
        groups = (Group('g', Sharing.SHARED, ('ann', 'bob', 'cy')),)
        for order in itertools.permutations(records):
            self.assertEqual(project(order, 'bob', groups=groups), ('a', 'b'))


if __name__ == '__main__':
    unittest.main()
