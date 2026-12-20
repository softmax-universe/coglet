"""Offline adversarial acceptance for the opt-in caller-owned diary."""

from copy import deepcopy
from dataclasses import FrozenInstanceError
from pathlib import Path
import runpy
import sys
import unittest

# Support the documented plain unittest command without an editable install.
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from coglet_surface.narrator_diary import (
    Context, Diary, Entry, FrozenRange, MAX_BYTES, MAX_ENTRIES, MAX_ENTRY_BYTES,
    TRANSCRIPT_PRECEDENCE, U64_MAX, select_context,
)
from coglet_surface.run_compaction import Batch, select_cut


class NarratorDiaryTests(unittest.TestCase):
    def diary(self, count=3, **kwargs):
        diary = Diary(**({'max_entries': 3, 'max_bytes': 1024} | kwargs))
        for index in range(count):
            diary = diary.append(Entry(f'r{index}', index, f'note{index}'))
        return diary

    def test_frozen_range_replay_after_appends_and_eviction(self):
        old = self.diary()
        frozen = old.freeze(0, 2, max_bytes=14)
        context = select_context(frozen, ('transcript says otherwise',), max_bytes=100)
        new = old.append(Entry('r3', 3, 'later')).append(Entry('r4', 4, 'later'))
        self.assertEqual(new.first_sequence, 2)
        self.assertEqual(frozen.entries, old.entries[:2])
        self.assertEqual(select_context(frozen, context.transcript, max_bytes=100), context)
        with self.assertRaises(ValueError):
            new.freeze(0, 2, max_bytes=100)
        self.assertEqual(old.next_sequence, 3)

    def test_whole_run_cuts_and_compaction_composition(self):
        diary = self.diary(max_entries=2)
        self.assertEqual([e.run_id for e in diary.entries], ['r1', 'r2'])
        batches = [Batch('r0', 0, 2), Batch('r0', 1, 3),
                   Batch('r1', 2, 4), Batch('r2', 3, 8), Batch('r2', 4, 8)]
        cut = select_cut(batches, runs_kept=2, budget=16)
        self.assertEqual(cut, 3)
        context = diary.freeze(1, 2, max_bytes=100)
        self.assertEqual(context.entries[0].run_id, 'r1')
        self.assertEqual(len(context.entries), 1)
        self.assertEqual([b.run_id for b in batches[cut:]], ['r2', 'r2'])

    def test_ordering_ties_gaps_and_descending_refuse(self):
        diary = self.diary(2)
        for sequence in [0, 1, 3, 100, U64_MAX]:
            with self.subTest(sequence=sequence), self.assertRaises(ValueError):
                diary.append(Entry('new', sequence, 'x'))
        self.assertEqual(diary.append(Entry('new', 2, 'x')).next_sequence, 3)

    def test_duplicate_ids_remain_reserved_after_eviction(self):
        diary = self.diary(2, max_entries=1)
        for run_id in ['r0', 'r1']:
            with self.subTest(run_id=run_id), self.assertRaises(ValueError):
                diary.append(Entry(run_id, 2, 'changed provenance'))
        # Exact identity, no normalization or silent overwrite.
        diary = Diary(2, 100).append(Entry('é', 0, 'a'))
        self.assertEqual(diary.append(Entry('e\u0301', 1, 'b')).next_sequence, 2)

    def test_empty_range_and_invalid_cursors(self):
        diary = self.diary(0)
        self.assertEqual(diary.freeze(0, 0, max_bytes=0), FrozenRange(0, 0, ()))
        diary = self.diary(3, max_entries=2)
        for cursor in [1, 2, 3]:
            self.assertEqual(diary.freeze(cursor, cursor, max_bytes=0).entries, ())
        for start, stop in [(0, 0), (0, 1), (2, 1), (3, 4), (4, 4), (-1, 0), (0, U64_MAX + 1)]:
            with self.subTest(start=start, stop=stop), self.assertRaises(ValueError):
                diary.freeze(start, stop, max_bytes=100)

    def test_utf8_exact_boundary_and_never_split(self):
        entry = Entry('é', 0, '🙂')
        self.assertEqual(entry.byte_size, 6)
        diary = Diary(2, 6).append(entry)
        self.assertEqual(diary.freeze(0, 1, max_bytes=6).entries, (entry,))
        with self.assertRaises(ValueError):
            diary.freeze(0, 1, max_bytes=5)
        with self.assertRaises(ValueError):
            Diary(2, 5).append(entry)
        self.assertEqual(Entry('é' * 64, 0, '').byte_size, 128)
        with self.assertRaises(ValueError):
            Entry('é' * 65, 0, '')
        self.assertEqual(len(Entry('id', 0, '🙂' * (MAX_ENTRY_BYTES // 4)).text.encode()), MAX_ENTRY_BYTES)
        with self.assertRaises(ValueError):
            Entry('id', 0, '🙂' * (MAX_ENTRY_BYTES // 4) + 'a')

    def test_byte_eviction_is_oldest_first_whole_run(self):
        diary = Diary(5, 10).append(Entry('a', 0, '1234'))
        diary = diary.append(Entry('b', 1, '1234'))
        self.assertEqual(len(diary.entries), 2)
        diary = diary.append(Entry('c', 2, '12345678'))
        self.assertEqual(diary.entries, (Entry('c', 2, '12345678'),))
        self.assertEqual(diary.first_sequence, 2)

    def test_exact_over_limit_atomic_refusal_and_caller_immutability(self):
        diary = self.diary(2, max_entries=2, max_recorded_runs=3)
        entry = Entry('r2', 2, 'note2')
        original = deepcopy((diary, entry))
        new = diary.append(entry)
        self.assertEqual((diary, entry), original)
        for operation in [lambda: new.append(Entry('r3', 3, 'x')),
                          lambda: diary.append(Entry('large', 2, 'x' * 1024)),
                          lambda: diary.freeze(0, 2, max_bytes=13),
                          lambda: diary.append(Entry('r0', 2, 'x'))]:
            with self.assertRaises(ValueError):
                operation()
            self.assertEqual((diary, entry), original)
        with self.assertRaises(FrozenInstanceError):
            entry.text = 'mutated'
        with self.assertRaises(FrozenInstanceError):
            diary.max_bytes = 100000
        # Capacity refused run does not consume provenance in the old diary.
        self.assertEqual(diary.append(entry), new)

    def test_context_keeps_conflicting_diary_separate_and_caps_output(self):
        diary = Diary(1, 100).append(Entry('x', 0, 'I failed'))
        frozen = diary.freeze(0, 1, max_bytes=9)
        transcript = ('I succeeded',)
        context = select_context(frozen, transcript, max_bytes=20)
        self.assertIsInstance(context, Context)
        self.assertEqual(context.diary.entries[0].text, 'I failed')
        self.assertEqual(context.transcript, transcript)
        self.assertEqual(context.precedence, TRANSCRIPT_PRECEDENCE)
        with self.assertRaises(ValueError):
            select_context(frozen, transcript, max_bytes=19)
        self.assertEqual(transcript, ('I succeeded',))
        empty = FrozenRange(0, 0, ())
        self.assertEqual(select_context(empty, (), max_bytes=0).transcript, ())
        with self.assertRaises(ValueError):
            select_context(empty, ('',) * (MAX_ENTRIES + 1), max_bytes=0)

    def test_malformed_identifiers_text_and_numeric_domains(self):
        for identifier in ['', 'x\n', '\x00', '\ud800', 'a' * 129]:
            with self.subTest(identifier=repr(identifier)), self.assertRaises(ValueError):
                Entry(identifier, 0, 'text')
        for value in [True, 1.5, '0', None]:
            with self.subTest(value=value), self.assertRaises(TypeError):
                Entry('x', value, '')
            with self.assertRaises(TypeError):
                Diary(value, 10)
        for sequence in [-1, U64_MAX + 1]:
            with self.assertRaises(ValueError):
                Entry('x', sequence, '')
        with self.assertRaises(ValueError):
            Entry('x', 0, '\ud800')
        for entries, size, runs in [(0, 1, 1), (1, 0, 1), (MAX_ENTRIES + 1, 1, 1),
                                    (1, MAX_BYTES + 1, 1), (1, 1, 0), (1, 1, MAX_ENTRIES + 1)]:
            with self.assertRaises(ValueError):
                Diary(entries, size, runs)

    def test_forged_ranges_duplicate_gapped_and_bounded(self):
        for start, stop, entries in [(0, 2, (Entry('a', 0, ''), Entry('b', 2, ''))),
                                      (0, 2, (Entry('a', 0, ''), Entry('a', 1, ''))),
                                      (1, 0, ()), (0, 1, ())]:
            with self.assertRaises(ValueError):
                FrozenRange(start, stop, entries)
        with self.assertRaises(TypeError):
            FrozenRange(0, 1, [Entry('a', 0, '')])
        with self.assertRaises(ValueError):
            FrozenRange(0, MAX_ENTRIES + 1, (None,) * (MAX_ENTRIES + 1))
        entries = tuple(Entry(str(i), i, 'x' * MAX_ENTRY_BYTES) for i in range(16))
        with self.assertRaises(ValueError):
            FrozenRange(0, 16, entries)

    def test_max_entry_count_and_provenance_exhaustion_nonzero(self):
        diary = Diary(MAX_ENTRIES, MAX_BYTES)
        for index in range(MAX_ENTRIES):
            diary = diary.append(Entry(str(index), index, ''))
        self.assertEqual(len(diary.entries), MAX_ENTRIES)
        self.assertEqual(diary.freeze(0, MAX_ENTRIES, max_bytes=MAX_BYTES).stop, MAX_ENTRIES)
        with self.assertRaises(ValueError):
            diary.append(Entry('overflow', MAX_ENTRIES, ''))

    def test_executable_usage(self):
        runpy.run_path(str(Path(__file__).resolve().parents[1] / 'examples' / 'narrator_diary.py'), run_name='__main__')


if __name__ == '__main__':
    unittest.main()
