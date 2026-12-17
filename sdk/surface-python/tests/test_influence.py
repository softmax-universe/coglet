"""Offline reference vectors and caller-owned planning usage (unittest runnable)."""
from copy import deepcopy
import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from coglet_surface import influence as i
from coglet_surface.planning_prompt import PromptTail, StablePrompt


def canonical(state):
    return json.dumps(state, ensure_ascii=False, separators=(',', ':')).encode()


class InfluenceTests(unittest.TestCase):
    def refuses(self, ledger, code, call):
        before = ledger.encode()
        with self.assertRaises(i.InfluenceError) as caught:
            call()
        self.assertEqual(caught.exception.code, code)
        self.assertEqual(ledger.encode(), before)

    def test_reference_fixed_vectors_and_canonical_bytes(self):
        # Rust v1 field/BTreeMap order and truncating signed integer arithmetic.
        ledger = i.Ledger()
        self.assertEqual(ledger.encode(), b'{"version":1,"last_episode":0,"evicted_through":0,"records":{},"episodes":{}}')
        ledger.serve(2, [i.Candidate('z', 1), i.Candidate('a', 7)])
        self.assertEqual(ledger.record_outcome(2, 'z', 1, -999), i.Feedback.APPLIED)
        ledger.record_outcome(2, 'a', 7, 1000)
        self.assertEqual(ledger.weight_ppm('z', 1), -199800)
        self.assertEqual(ledger.weight_ppm('a', 7), 200000)
        self.assertEqual(ledger.encode(), b'{"version":1,"last_episode":2,"evicted_through":0,"records":{"a":{"revision":7,"count":1,"sum_permille":1000},"z":{"revision":1,"count":1,"sum_permille":-999}},"episodes":{"2":{"served":{"a":7,"z":1},"outcomes":{"a":1000,"z":-999}}}}')
        # Digests captured by executing the existing Rust reference on these pairs.
        self.assertEqual(ledger.digest(), 14888830713217961395)
        ledger.serve(10, [i.Candidate('z', 1)])
        ledger.record_outcome(10, 'z', 1, 998)
        self.assertEqual(ledger.weight_ppm('z', 1), -166)
        self.assertEqual(ledger.digest(), 10798589404454846325)
        self.assertEqual(i.Ledger.decode(ledger.encode()).encode(), ledger.encode())
        self.assertEqual(i.boosted_score(1000, -999), 999)
        for base, weight, result in [(1000, 0, 1000), (1000, i.PPM, 1500),
                                      (1000, -i.PPM, 500),
                                      (i.U64_MAX, i.PPM, i.U64_MAX),
                                      (1000, i.I64_MIN, 500)]:
            self.assertEqual(i.boosted_score(base, weight), result)

    def test_fifty_episodes_consumed_by_planning_without_text_mutation(self):
        records = {'a-unhelpful': {'text': 'Repeat the failed route.', 'source': 'caller/A'},
                   'z-useful': {'text': 'Inspect the obstacle before moving.', 'source': 'caller/Z'}}
        original = deepcopy(records)
        candidates = [i.Candidate(id, 1) for id in records]
        ledger = i.Ledger()
        self.assertEqual(ledger.rank(candidates)[0].id, 'a-unhelpful')
        for episode in range(1, 51):
            ledger.serve(episode, candidates)
            ledger.record_outcome(episode, 'a-unhelpful', 1, -1000)
            ledger.record_outcome(episode, 'z-useful', 1, 1000)
        ranked = ledger.rank(candidates)
        self.assertEqual([r.id for r in ranked], ['z-useful', 'a-unhelpful'])
        self.assertEqual([r.weight_ppm for r in ranked], [925925, -925925])
        # Explicit caller assembly, not automatic injection or ambient lookup.
        observations = [dict(id=r.id, revision=r.revision, **records[r.id]) for r in ranked]
        planner = StablePrompt('planner', 'Plan using supplied observations.', ('move',), {})
        request = planner.build(PromptTail(observations, [], ['reach target'], None))
        self.assertEqual(json.loads(request['user'])['observations'], observations)
        self.assertEqual(records, original)
        self.assertEqual({r.id for r in ranked}, set(records))

    def test_revision_transition_stale_and_duplicate_precedence(self):
        ledger = i.Ledger()
        ledger.serve(1, [i.Candidate('a', 1), i.Candidate('b', 1)])
        ledger.record_outcome(1, 'a', 1, 1000)
        ledger.serve(2, [i.Candidate('a', 2), i.Candidate('b', 2)])
        self.assertEqual(ledger.weight_ppm('a', 2), 0)
        self.assertEqual(ledger.weight_ppm('a', 1), 0)
        self.refuses(ledger, 'stale', lambda: ledger.record_outcome(1, 'b', 1, 500))
        # Reference checks previous outcome before stale: exact repeats still duplicate.
        self.assertEqual(ledger.record_outcome(1, 'a', 1, 1000), i.Feedback.DUPLICATE)
        self.refuses(ledger, 'conflict', lambda: ledger.record_outcome(1, 'a', 1, 999))
        self.refuses(ledger, 'revision_mismatch', lambda: ledger.record_outcome(2, 'a', 1, 1))
        self.refuses(ledger, 'stale', lambda: ledger.serve(3, [i.Candidate('a', 1)]))
        self.assertEqual(i.Ledger.decode(ledger.encode()).encode(), ledger.encode())

    def test_unknown_unserved_eviction_and_replay(self):
        ledger = i.Ledger()
        ledger.serve(1, [i.Candidate('a', 1)])
        ledger.record_outcome(1, 'a', 1, 1000)
        self.refuses(ledger, 'unknown_episode', lambda: ledger.record_outcome(2, 'a', 1, 1))
        self.refuses(ledger, 'not_served', lambda: ledger.record_outcome(1, 'b', 1, 1))
        for n in range(2, i.MAX_EPISODES + 2):
            ledger.serve(n, [i.Candidate('a', 1)])
        self.assertEqual(ledger.retained_episodes, i.MAX_EPISODES)
        self.assertEqual(ledger.evicted_through, 1)
        self.assertEqual(ledger.weight_ppm('a', 1), 200000)
        restored = i.Ledger.decode(ledger.encode())
        self.refuses(restored, 'evicted', lambda: restored.record_outcome(1, 'a', 1, 1000))
        self.refuses(restored, 'episode_order', lambda: restored.serve(1, [i.Candidate('a', 1)]))
        self.assertEqual(ledger.digest(), restored.digest())
        for target in (ledger, restored):
            target.serve(1000, [i.Candidate('a', 1)])
            target.record_outcome(1000, 'a', 1, -999)
        self.assertEqual(ledger.encode(), restored.encode())

    def test_candidate_id_revision_and_score_bounds_are_atomic(self):
        ledger = i.Ledger()
        max_id = '雪' * 42 + 'ab'
        good = [i.Candidate(max_id, i.U64_MAX)] + [i.Candidate(str(n), 1) for n in range(7)]
        self.assertEqual(len(ledger.serve(i.U64_MAX, good)), 8)
        ledger.record_outcome(i.U64_MAX, max_id, i.U64_MAX, -1000)
        ledger.record_outcome(i.U64_MAX, '0', 1, 1000)
        for rows in [good + [i.Candidate('extra', 1)], iter(good),
                     [i.Candidate('x', 1), i.Candidate('x', 2)],
                     [i.Candidate('x' * 129, 1)], [i.Candidate('雪' * 43, 1)],
                     [i.Candidate('\x7f', 1)], [i.Candidate('\ud800', 1)],
                     [i.Candidate('', 1)], [i.Candidate('x', 0)],
                     [i.Candidate('x', i.U64_MAX + 1)], [i.Candidate('x', True)],
                     [i.Candidate('x', float('nan'))]]:
            before = ledger.encode()
            with self.assertRaises(i.InfluenceError):
                ledger.rank(rows)
            self.assertEqual(ledger.encode(), before)
        for score in (-1001, 1001, True, float('inf'), '0'):
            self.refuses(ledger, 'score_range', lambda: ledger.record_outcome(i.U64_MAX, '1', 1, score))
        fresh = i.Ledger()
        for episode in (0, -1, True, i.U64_MAX + 1, float('inf')):
            self.refuses(fresh, 'invalid', lambda: fresh.serve(episode, good))
        self.refuses(fresh, 'invalid', lambda: fresh.serve(1, []))
        self.assertEqual(fresh.rank([]), ())
        for args in [(i.U64_MAX + 1, 0), (-1, 0), (1, i.I64_MAX + 1), (1, True)]:
            with self.assertRaises(i.InfluenceError):
                i.boosted_score(*args)

    def test_record_ceiling_and_pruning(self):
        ledger = i.Ledger()
        for n in range(i.MAX_TRACKED_RECORDS // 8):
            rows = [i.Candidate(str(n * 8 + j), 1) for j in range(8)]
            ledger.serve(n + 1, rows)
            for row in rows:
                ledger.record_outcome(n + 1, row.id, 1, 1)
        self.assertEqual(ledger.tracked_records, i.MAX_TRACKED_RECORDS)
        self.refuses(ledger, 'limit', lambda: ledger.serve(257, [i.Candidate('new', 1)]))
        # Unscored, evicted records can instead be pruned to make room.
        unscored = i.Ledger()
        for n in range(257):
            unscored.serve(n + 1, [i.Candidate(str(n * 8 + j), 1) for j in range(8)])
        self.assertEqual(unscored.tracked_records, i.MAX_TRACKED_RECORDS)
        self.assertEqual(unscored.evicted_through, 1)

    def test_max_outcomes_extreme_arithmetic_and_refusal(self):
        # A bounded valid snapshot can carry folded evicted tallies without a
        # million-iteration test. This is not evidence of real-world outcomes.
        state = json.loads(i.Ledger().encode())
        state.update(last_episode=1_000_000, evicted_through=999_999)
        state['records'] = {'a': dict(revision=1, count=999_999, sum_permille=-999_999_000)}
        state['episodes'] = {'1000000': dict(served={'a': 1}, outcomes={})}
        ledger = i.Ledger.decode(canonical(state))
        ledger.record_outcome(1_000_000, 'a', 1, -1000)
        self.assertEqual(ledger.weight_ppm('a', 1), -999996)
        ledger.serve(1_000_001, [i.Candidate('a', 1)])
        self.refuses(ledger, 'limit', lambda: ledger.record_outcome(1_000_001, 'a', 1, 0))
        self.assertEqual(i.Ledger.decode(ledger.encode()).encode(), ledger.encode())
        state['records']['a']['count'] = 1_000_001
        with self.assertRaises(i.InfluenceError):
            i.Ledger.decode(canonical(state))

    def test_strict_malformed_restoration(self):
        ledger = i.Ledger()
        ledger.serve(1, [i.Candidate('a', 1)])
        ledger.record_outcome(1, 'a', 1, 500)
        good = ledger.encode()
        state = json.loads(good)
        bad_states = []
        def altered(fn):
            s = deepcopy(state)
            fn(s)
            bad_states.append(canonical(s))
        altered(lambda s: s.update(extra=1))
        altered(lambda s: s.update(version=True))
        altered(lambda s: s.update(evicted_through=2))
        altered(lambda s: s['records']['a'].update(count=0, sum_permille=0))
        altered(lambda s: s['records']['a'].update(sum_permille=501))
        altered(lambda s: s['records']['a'].update(revision=0))
        altered(lambda s: s['episodes']['1']['served'].update(a=2))
        altered(lambda s: s['episodes']['1']['outcomes'].update(b=1))
        altered(lambda s: s['episodes']['1'].update(served={}))
        altered(lambda s: s['episodes'].update({'01': s['episodes'].pop('1')}))
        altered(lambda s: s['episodes']['1']['outcomes'].update(a=1001))
        altered(lambda s: s['records']['a'].update(count=i.MAX_OUTCOMES_PER_RECORD + 1))
        altered(lambda s: s.update(records={str(n): dict(revision=1, count=0, sum_permille=0)
                                           for n in range(i.MAX_TRACKED_RECORDS + 1)}))
        altered(lambda s: s.update(episodes={str(n): dict(served={'a': 1}, outcomes={})
                                            for n in range(1, i.MAX_EPISODES + 2)}, last_episode=257))
        bad_states.extend([good + b' ', good.replace(b'"version":1', b'"version":1,"version":1'),
                           good.replace(b'"count":1', b'"count":1.0'),
                           good.replace(b'"count":1', b'"count":NaN'),
                           b'[' * 10000, b'{}', b'null', b'\xff',
                           good.replace(b'"last_episode":1', b'"last_episode":' + b'9' * 5000)])
        for raw in bad_states:
            with self.subTest(raw=raw[:80]), self.assertRaises(i.InfluenceError):
                i.Ledger.decode(raw)
        self.assertEqual(ledger.encode(), good)

    def test_snapshot_byte_ceiling_and_mutation_byte_refusal(self):
        # Exercise exact and max+1 byte bounds using real canonical snapshots;
        # patch only the ceiling to their measured length, never fabricate output.
        from unittest.mock import patch
        ledger = i.Ledger()
        ledger.serve(1, [i.Candidate('a', 1)])
        raw = ledger.encode()
        with patch.object(i, 'MAX_LEDGER_BYTES', len(raw)):
            self.assertEqual(i.Ledger.decode(raw).encode(), raw)
            self.refuses(ledger, 'limit', lambda: ledger.record_outcome(1, 'a', 1, 1000))
            self.refuses(ledger, 'limit', lambda: ledger.serve(2, [i.Candidate('a', 1)]))
            with self.assertRaises(i.InfluenceError):
                i.Ledger.decode(raw + b' ')
        with self.assertRaises(i.InfluenceError):
            i.Ledger.decode(b' ' * (i.MAX_LEDGER_BYTES + 1))


if __name__ == '__main__':
    unittest.main()
