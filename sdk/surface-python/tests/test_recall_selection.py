"""Acceptance for caller-owned lexical recall; no provider/transport fixtures."""
from copy import deepcopy
from dataclasses import FrozenInstanceError, replace
import doctest
import json
import socket

import pytest

from coglet_surface import recall_selection as recall
from coglet_surface.recall_selection import (
    DAY_MS, PPM, RecallRecord, chance_ppm, select_recall,
)

U64 = (1 << 64) - 1


def selected(records, text='blue', **kwargs):
    return select_recall(records, text, now_ms=kwargs.pop('now_ms', 0),
                         seed=kwargs.pop('seed', 0), **kwargs)


# Captured by executing the real sdk/memory/src/recall.rs chance_ppm and Store
# (lexical Query, writer='caller', now=10*DAY_MS, no embeddings), not floats.
@pytest.mark.parametrize('elapsed,stability,expected', [
    (0, 0, 1000000), (1, 0, 900000), (DAY_MS, DAY_MS, 900000),
    (10 * DAY_MS, DAY_MS, 546711), (10 * DAY_MS, 4 * DAY_MS, 793945),
    (U64, 0, 0), (U64, U64, 900000),
])
def test_rust_fixed_chance_vectors(elapsed, stability, expected):
    assert chance_ppm(elapsed, stability) == expected


@pytest.mark.parametrize('seed,expected', [
    (0, [('b', 6000, 678400), ('é', 2000, 546711), ('c', 1000, PPM)]),
    (1, [('b', 6000, 678400), ('é', 2000, 546711), ('c', 1000, PPM)]),
    (7, [('c', 1000, PPM)]),
    (42, [('b', 6000, 678400), ('c', 1000, PPM)]),
    (U64, [('é', 2000, 546711), ('c', 1000, PPM)]),
])
def test_rust_fixed_rank_vectors(seed, expected):
    records = [
        RecallRecord('a', 'BLUE blue notebook', tags=['Work-plan']),
        RecallRecord('b', 'blue tea', tags=['work'], weight_permille=2000,
                     stability_ms=2 * DAY_MS),
        RecallRecord('c', 'notebook', pinned=True),
        RecallRecord('é', 'blue notebook'),
        RecallRecord('z', 'irrelevant', pinned=True),
    ]
    hits = selected(records, 'BLUE notebook', tags=['work'], now_ms=10 * DAY_MS, seed=seed)
    assert [(h.id, h.score, h.chance_ppm) for h in hits] == expected
    assert hits == selected(list(reversed(records)), 'BLUE notebook', tags=['work'],
                            now_ms=10 * DAY_MS, seed=seed)


def test_ten_memory_day_curve_and_pinned_never_fades():
    assert chance_ppm(10 * DAY_MS, DAY_MS) == 546711
    curve = [chance_ppm(day * DAY_MS, DAY_MS) for day in range(11)]
    assert curve == sorted(curve, reverse=True)
    pinned = RecallRecord('promise', 'blue', pinned=True, stability_ms=0)
    for seed in (0, 1, 7, U64):
        assert selected([pinned], now_ms=U64, seed=seed)[0].chance_ppm == PPM
        assert selected([pinned], 'unrelated', now_ms=U64, seed=seed) == ()


def test_tie_top_k_is_id_order_not_input_or_seed_order():
    records = [RecallRecord(id, 'blue', pinned=True) for id in ['é', 'z', 'b', 'a']]
    for seed in (0, 7, U64):
        assert [h.id for h in selected(records, seed=seed, limit=2)] == ['a', 'b']
        records.reverse()


def test_ascii_terms_tags_and_integer_weight():
    records = [RecallRecord('id', 'Blue_BLUE café İ K k',
                            tags=['Work-plan', 'WORK'], weight_permille=1)]
    hit, = selected(records, 'BLUE café İ K', tags=['plan WORK work'])
    # Shared text terms blue,caf; Unicode lowercasing must NOT create i or k.
    assert hit.score == 6
    assert selected([RecallRecord('x', 'İ K')], 'i k') == ()
    assert selected([RecallRecord('x', 'absent', tags=['a-b'])], '', tags=['A b'])[0].score == 4000
    assert selected([RecallRecord('x', 'irrelevant')], '') == ()


def test_empty_zero_and_full_batch_validation(monkeypatch):
    assert selected([]) == ()
    assert selected([RecallRecord('x', 'blue')], limit=0) == ()
    # Prove raw validation finishes before lexical work, hashing or ranking.
    def unexpected(*args):
        raise AssertionError('work before validation')
    monkeypatch.setattr(recall, '_terms', unexpected)
    monkeypatch.setattr(recall, '_draw', unexpected)
    bad = [RecallRecord('good', 'blue'), RecallRecord('bad', 'blue', weight_permille=0)]
    with pytest.raises(ValueError):
        selected(bad, limit=0)


def test_maximum_bounds_and_over_limit_atomic_refusal():
    records = [RecallRecord(f'{i:0128d}', 'x' * 2048, tags=['t' * 128] * 8,
                            weight_permille=100000, pinned=True) for i in range(2048)]
    before = deepcopy(records)
    hits = selected(records, 'x' * 4096, tags=['t' * 128] * 8, limit=8)
    assert len(hits) == 8
    assert sum(len(h.id.encode()) + len(h.text.encode()) for h in hits) == recall.MAX_OUTPUT_TEXT_BYTES
    assert records == before
    for bad_records, kwargs in [
        (records + [RecallRecord('extra', 'blue')], {}),
        (records, {'limit': 9}), (records, {'text': 'x' * 4097}),
        (records, {'tags': ['x'] * 9}), (records, {'tags': ['é' * 65]}),
        (records, {'tags': ['a b c d e f g h i']}),
    ]:
        original = deepcopy(bad_records)
        text = kwargs.pop('text', 'blue')
        with pytest.raises(ValueError):
            selected(bad_records, text, **kwargs)
        assert bad_records == original
    assert records == before


@pytest.mark.parametrize('field,value', [
    ('id', ''), ('id', 'x' * 129), ('id', 'é' * 65), ('id', 'x\x00'),
    ('id', '\x7f'), ('id', '\x85'), ('id', '\ud800'), ('id', 1),
    ('text', ''), ('text', 'x' * 2049), ('text', 'é' * 1025), ('text', '\udfff'),
    ('text', None), ('tags', ['x'] * 9), ('tags', ['x' * 129]),
    ('tags', ['a b c d e f g h i']), ('tags', ['\ud800']), ('tags', [1]),
    ('tags', 'work'), ('weight_permille', 0), ('weight_permille', 100001),
    ('weight_permille', True), ('weight_permille', 1.0),
    ('last_used_ms', -1), ('last_used_ms', U64 + 1), ('last_used_ms', True),
    ('stability_ms', -1), ('stability_ms', U64 + 1), ('stability_ms', float('inf')),
    ('pinned', 1),
])
def test_invalid_record_is_atomic_even_when_unmatched(field, value):
    records = [RecallRecord('first', 'blue'), replace(RecallRecord('bad', 'absent'), **{field: value})]
    original = deepcopy(records)
    with pytest.raises(ValueError):
        selected(records, limit=0)
    assert records == original


@pytest.mark.parametrize('name,value', [
    ('now_ms', -1), ('now_ms', U64 + 1), ('now_ms', True), ('seed', -1),
    ('seed', U64 + 1), ('seed', 0.0), ('seed', True), ('limit', -1),
    ('limit', True), ('limit', 1.0), ('forgetfulness_permille', -1),
    ('forgetfulness_permille', 1000001), ('forgetfulness_permille', True),
    ('forgetfulness_permille', float('nan')), ('text', None), ('text', '\ud800'),
])
def test_invalid_query(name, value):
    kwargs = dict(now_ms=0, seed=0)
    kwargs[name] = value
    text = kwargs.pop('text', 'blue')
    with pytest.raises(ValueError):
        select_recall([], text, **kwargs)


def test_duplicates_backwards_and_custom_containers_refuse():
    for records in ([RecallRecord('x', 'blue')] * 2,
                    [RecallRecord('x', 'absent', pinned=True, last_used_ms=1)],
                    [object()], iter([]), {'x': RecallRecord('x', 'blue')}):
        with pytest.raises(ValueError):
            selected(records, limit=0)
    class CustomList(list):
        def __iter__(self):
            raise AssertionError('must not run callbacks')
    with pytest.raises(ValueError):
        selected(CustomList())


def test_extreme_arithmetic_saturation_and_freeze():
    record = RecallRecord('x', 'blue', weight_permille=100000, stability_ms=U64)
    hit, = selected([record], now_ms=U64, forgetfulness_permille=1000000)
    assert (hit.score, hit.chance_ppm) == (100000, 900000)
    frozen, = selected([replace(record, stability_ms=0)], now_ms=U64, forgetfulness_permille=0)
    assert frozen.chance_ppm == PPM
    for value in (-1, U64 + 1, True, 1.0, float('nan')):
        with pytest.raises(ValueError):
            chance_ppm(value, 1)
        with pytest.raises(ValueError):
            chance_ppm(1, value)


def test_offline_replay_detached_outputs_and_immutable_inputs(monkeypatch):
    def offline(*args, **kwargs):
        raise AssertionError('no network')
    monkeypatch.setattr(socket, 'socket', offline)
    monkeypatch.setattr(socket, 'create_connection', offline)
    rows = [{'id': 'x', 'text': 'blue notebook', 'tags': ['work'], 'pinned': True}]
    serialized = json.dumps(rows)
    records = [RecallRecord(**row) for row in rows]
    before = deepcopy(records)
    hits = selected(records, tags=['work'], now_ms=10 * DAY_MS)
    replay = [RecallRecord(**row) for row in json.loads(serialized)]
    assert hits == selected(replay, tags=['work'], now_ms=10 * DAY_MS)
    assert records == before
    records[0].tags.append('later')
    assert hits == selected(replay, tags=['work'], now_ms=10 * DAY_MS)
    with pytest.raises(FrozenInstanceError):
        hits[0].score = 1
    with pytest.raises(FrozenInstanceError):
        records[0].text = 'changed'


def test_executable_planning_context_usage():
    assert doctest.testmod(recall).failed == 0
