"""Bounded offline recorded-vector ranking, not provider integration."""
from copy import deepcopy
from dataclasses import FrozenInstanceError, asdict, replace
import hashlib
import json
import socket

import pytest

from coglet_surface import embedding_recall as recall
from coglet_surface.embedding_recall import EmbeddingRecord as Record, select_embedding_recall as select


def test_hand_computed_weighted_ranking_and_baseline():
    # Query [1,0]: [3,4] cosine=.6, [4,3] cosine=.8, [1,0] cosine=1.
    # baseline .2 -> relevance 1500,2250,3000; weights reorder the first two.
    rows = [Record('a', 'original A', [3, 4], 2000),
            Record('b', 'original B', [4, 3]),
            Record('c', 'original C', [1, 0])]
    hits = select(rows, [1, 0], baseline_ppm=200000)
    assert [(h.id, h.score, h.similarity_ppm) for h in hits] == [
        ('a', 3000, 600000), ('c', 3000, 1000000), ('b', 2250, 800000)]
    assert hits[0].text == 'original A'
    assert select(rows, [1, 0], baseline_ppm=200000, limit=1) == hits[:1]


def test_at_below_baseline_negative_zero_and_quantization():
    rows = [Record('equal', 'data', [3, 4]), Record('below', 'data', [1, 2]),
            Record('negative', 'data', [-1, -1]), Record('orthogonal', 'data', [0, 1]),
            Record('zero', 'data', [0, 0])]
    assert select(rows, [1, 0], baseline_ppm=600000) == ()
    assert select(rows, [0, 0], baseline_ppm=0) == ()
    # Positive above-baseline evidence can round to zero. Do not return it.
    assert select([Record('tiny', 'data', [3, 4])], [1, 0], baseline_ppm=599999) == ()
    assert select([Record('tiny', 'data', [1, 0], 1)], [1, 0])[0].score == 3
    assert select([Record('edge', 'data', [1])], [1], baseline_ppm=999999)[0].score == 3000


def test_ties_top_k_and_permutation_invariance():
    rows = [Record(id, 'data', [1]) for id in ['é', 'z', 'b', 'a']]
    assert [h.id for h in select(rows, [1], limit=2)] == ['a', 'b']
    assert select(rows, [1]) == select(tuple(reversed(rows)), (1,))
    assert select([], [1]) == ()
    assert select(rows, [1], limit=0) == ()


def test_entire_batch_validated_before_scoring_even_at_zero_limit(monkeypatch):
    def unexpected(*args):
        raise AssertionError('arithmetic before validation')
    monkeypatch.setattr(recall, '_cosine_ppm', unexpected)
    for bad in (Record('bad', 'data', [1, 2]), Record('bad', 'data', [float('nan')]),
                Record('bad', 'data', [1], 0)):
        with pytest.raises(ValueError):
            select([Record('ok', 'data', [1]), bad], [1], limit=0)


@pytest.mark.parametrize('component', [True, False, 1.0, float('nan'), float('inf'),
                                      -float('inf'), -32769, 32768,
                                      pytest.param(10**10000, id='huge-integer'), None, '1'])
def test_bad_components_refused_in_query_and_record(component):
    with pytest.raises(ValueError):
        select([], [component])
    with pytest.raises(ValueError):
        select([Record('x', 'data', [component])], [1], limit=0)


@pytest.mark.parametrize('field,value', [
    ('id', ''), ('id', 1), ('id', 'x'*129), ('id', 'é'*65), ('id', '\ud800'),
    ('id', '\x00'), ('id', '\x7f'), ('id', '\x85'), ('text', ''), ('text', None),
    ('text', 'x'*2049), ('text', 'é'*1025), ('text', '\udfff'),
    ('vector', []), ('vector', [1, 0]), ('vector', [1]*257), ('vector', iter([1])),
    ('vector', '1'), ('vector', None), ('weight_permille', 0),
    ('weight_permille', 100001), ('weight_permille', True), ('weight_permille', 1.0),
    ('weight_permille', float('nan')),
])
def test_bad_record_refuses_atomically(field, value):
    row = replace(Record('x', 'data', [1]), **{field: value})
    with pytest.raises(ValueError):
        select([Record('good', 'unchanged', [1]), row], [1], limit=0)


@pytest.mark.parametrize('name,value', [
    ('limit', -1), ('limit', 9), ('limit', True), ('limit', 1.0), ('limit', None),
    ('baseline_ppm', -1), ('baseline_ppm', 1000000), ('baseline_ppm', True),
    ('baseline_ppm', 0.0), ('baseline_ppm', float('nan')), ('baseline_ppm', float('inf')),
])
def test_bad_bounds(name, value):
    with pytest.raises(ValueError):
        select([], [1], **{name: value})


def test_duplicates_containers_and_types_refuse_without_callbacks():
    class CustomList(list):
        def __iter__(self):
            raise AssertionError('must not call custom iterator')
    class CustomInt(int):
        def __mul__(self, other):
            raise AssertionError('must not call custom arithmetic')
    class CustomRecord(Record):
        pass
    for rows in ([Record('x', 'data', [1])]*2, [object()], iter([]), {}, CustomList(),
                 [CustomRecord('x', 'data', [1])]):
        with pytest.raises(ValueError):
            select(rows, [1])
    for vector in ([], [1]*257, iter([1]), CustomList([1]), [CustomInt(1)]):
        with pytest.raises(ValueError):
            select([], vector)
        with pytest.raises(ValueError):
            select([Record('x', 'data', vector)], [1])


def test_exact_maximum_bounds_and_one_over():
    rows = [Record(f'{i:0128d}', 'x'*2048, [-32768, 32767]*128, 100000)
            for i in range(recall.MAX_RECORDS)]
    before = deepcopy(rows)
    hits = select(rows, [-32768, 32767]*128)
    assert len(hits) == 8
    assert all(h.score == 300000 and h.similarity_ppm == 1000000 for h in hits)
    assert sum(len(h.id.encode()) + len(h.text.encode()) for h in hits) == recall.MAX_OUTPUT_TEXT_BYTES
    assert rows == before
    with pytest.raises(ValueError):
        select(rows + [Record('extra', 'data', [1]*256)], [1]*256, limit=0)
    assert rows == before


def test_integer_cosine_profile_signed_rounding_and_scale():
    # isqrt(2*10**12)=1414213; 10**12//1414213=707107.
    assert recall._cosine_ppm([1, 1], [1, 0]) == 707107
    assert recall._cosine_ppm([-1, -1], [1, 0]) == -707107
    assert recall._cosine_ppm([0, 0], [1, 0]) == 0
    for scale in (1, 2, 100, 3276):
        assert select([Record('x', 'data', [3*scale, 4*scale])], [scale, 0],
                      baseline_ppm=0)[0].similarity_ppm == 600000


def test_serialized_recording_replays_to_same_digest_provider_offline(monkeypatch):
    def offline(*args, **kwargs):
        raise AssertionError('provider/network must stay offline')
    monkeypatch.setattr(socket, 'socket', offline)
    monkeypatch.setattr(socket, 'create_connection', offline)
    recorded = json.dumps({'query': [1, 0], 'baseline_ppm': 200000, 'limit': 2,
                           'records': [asdict(Record('b', 'quoted "text"', [4, 3])),
                                       asdict(Record('a', 'unrendered data', [3, 4], 2000))]})
    def replay():
        event = json.loads(recorded)
        rows = [Record(**row) for row in event.pop('records')]
        query = event.pop('query')
        before = deepcopy(rows)
        hits = select(rows, query, **event)
        assert rows == before
        rows[0].vector[0] = 0  # outputs retain no mutable vector reference
        with pytest.raises(FrozenInstanceError):
            hits[0].score = 0
        return json.dumps([asdict(h) for h in hits], sort_keys=True,
                          separators=(',', ':'), ensure_ascii=False).encode()
    first, second = replay(), replay()
    assert first == second
    assert hashlib.sha256(first).hexdigest() == hashlib.sha256(second).hexdigest()
    assert json.loads(first)[0] == {'id': 'a', 'text': 'unrendered data',
                                    'score': 3000, 'similarity_ppm': 600000}
