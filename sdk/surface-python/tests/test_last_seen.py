"""Behavioral port of last-seen cases from the Rust memory SDK."""
from dataclasses import FrozenInstanceError

import pytest

from coglet_surface.last_seen import (
    Diff, LastSeenRow, LastSeenTable, MAX_ID_BYTES, MAX_LAST_SEEN, MAX_STATE_BYTES,
)


def test_last_seen_diff_is_told_once():
    table = LastSeenTable()
    assert table.look('ann', 'Chest', 'full', 0) is None
    assert table.look('ann', 'Chest', 'full', 10) is None
    diff = table.look('ann', 'Chest', 'empty', 20)
    assert diff == Diff('Chest', 'full', 'empty')
    assert diff.render() == 'Chest was full when you last saw it. Now it is empty.'
    assert table.look('ann', 'Chest', 'empty', 30) is None
    assert table.snapshot() == (LastSeenRow('ann', 'Chest', 'empty', 30),)
    gone = table.look('ann', 'Chest', None, 40)
    assert gone == Diff('Chest', 'empty', None)
    assert gone.render() == 'Chest was empty when you last saw it. Now it is gone.'
    assert len(table) == 0
    assert table.look('ann', 'Chest', None, 50) is None
    assert table.look('ann', 'Chest', 'full', 60) is None
    assert table.look('ann', 'Chest', 'empty', 60) == diff


def test_readers_are_isolated():
    table = LastSeenTable()
    assert table.look('ann', 'Chest', 'full', 0) is None
    assert table.look('bob', 'Chest', 'empty', 0) is None
    assert table.look('ann', 'Chest', 'empty', 1) == Diff('Chest', 'full', 'empty')
    assert table.look('ann', 'Chest', None, 2) == Diff('Chest', 'empty', None)
    assert table.look('bob', 'Chest', 'empty', 2) is None
    assert table.look('bob', 'Chest', 'full', 3) == Diff('Chest', 'empty', 'full')
    assert table.look('ann', 'Other', 'new', 3) is None
    assert table.look('bob', 'missing', None, 4) is None
    assert len(table) == 2


@pytest.mark.parametrize('reader,thing,state,time', [
    ('', 'box', 'x', 99), ('ann', '', 'x', 99),
    ('a' * 129, 'box', 'x', 99), ('ann', 'é' * 65, 'x', 99),
    ('a\n', 'box', 'x', 99), ('ann', 'box\x7f', 'x', 99),
    ('ann', 'box\x85', 'x', 99), ('\ud800', 'box', 'x', 99),
    ('ann', 'box', '\ud800', 99), ('ann', 'box', 'é' * 1025, 99),
    (None, 'box', 'x', 99), ('ann', 1, 'x', 99), ('ann', 'box', b'x', 99),
    ('ann', 'box', 'x', True), ('ann', 'box', 'x', False),
    ('ann', 'box', 'x', 1.0), ('ann', 'box', 'x', '1'),
    ('ann', 'box', 'x', None), ('ann', 'box', 'x', -1),
    ('ann', 'box', 'x', 2**64), ('ann', 'box', 'x', 0),
    ('bob', 'missing', None, 0),
])
def test_refused_inputs_do_not_mutate_state(reader, thing, state, time):
    table = LastSeenTable()
    table.look('ann', 'box', 'full', 1)
    before = (table.now_ms, table.snapshot())
    with pytest.raises(ValueError):
        table.look(reader, thing, state, time)
    assert (table.now_ms, table.snapshot()) == before
    assert table.look('ann', 'box', 'empty', 1) == Diff('box', 'full', 'empty')


def test_capacity_refusal_is_atomic_and_removal_frees_capacity():
    table = LastSeenTable()
    for n in range(MAX_LAST_SEEN):
        assert table.look(f'reader{n % 2}', f'box{n}', 'full', 0) is None
    before = (table.now_ms, table.snapshot())
    with pytest.raises(ValueError, match='capacity'):
        table.look('bob', 'extra', 'full', 99)
    assert (table.now_ms, table.snapshot()) == before
    # Existing rows and unknown disappearance do not need a free slot.
    assert table.look('reader0', 'box0', 'empty', 0) == Diff('box0', 'full', 'empty')
    assert table.look('bob', 'unknown', None, 0) is None
    assert len(table) == MAX_LAST_SEEN
    assert table.look('reader0', 'box0', None, 0) == Diff('box0', 'empty', None)
    assert table.look('bob', 'extra', 'full', 0) is None
    assert len(table) == MAX_LAST_SEEN


def test_utf8_limits_empty_state_and_max_clock():
    table = LastSeenTable()
    reader, thing, state = 'é' * 64, 'x' * MAX_ID_BYTES, 'é' * 1024
    assert len(state.encode()) == MAX_STATE_BYTES
    assert table.look(reader, thing, state, 0) is None
    diff = table.look(reader, thing, '', 2**64 - 1)
    assert diff == Diff(thing, state, '')
    assert diff.render().endswith('Now it is .')
    assert table.look(reader, thing, '', 2**64 - 1) is None
    assert table.look(reader, thing, None, 2**64 - 1) == Diff(thing, '', None)


def test_snapshot_is_immutable_detached_and_sorted():
    table = LastSeenTable()
    table.look('z', 'b', 'old', 0)
    table.look('a', 'c', 'first', 0)
    snapshot = table.snapshot()
    assert [row.reader for row in snapshot] == ['a', 'z']
    with pytest.raises(FrozenInstanceError):
        snapshot[0].state = 'overwrite'
    table.look('a', 'c', 'second', 1)
    assert snapshot[0].state == 'first'


def test_replay_is_identical():
    operations = [
        ('ann', 'Chest', None, 0), ('ann', 'Chest', 'full', 0),
        ('bob', 'Chest', 'empty', 1), ('ann', 'Chest', 'empty', 1),
        ('ann', 'Chest', 'empty', 2), ('ann', 'Chest', None, 3),
        ('ann', 'Chest', None, 4), ('ann', 'Chest', 'full', 5),
        ('bob', 'Chest', 'full', 4), ('ann', 'Chest', 'x' * 2049, 99),
        ('ann', 'Chest', '', 5),
    ]

    def replay():
        table = LastSeenTable()
        trace = []
        for op in operations:
            try:
                diff = table.look(*op)
                result = None if diff is None else (diff, diff.render())
            except ValueError as error:
                result = str(error)
            trace.append((result, table.now_ms, table.snapshot()))
        return trace

    assert replay() == replay()
