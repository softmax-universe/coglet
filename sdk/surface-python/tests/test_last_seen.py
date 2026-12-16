"""Behavioral port of last-seen cases from the Rust memory SDK."""
from dataclasses import FrozenInstanceError

import pytest

from coglet_surface.last_seen import (
    Diff, LastSeenRow, LastSeenTable, MAX_ID_BYTES, MAX_LAST_SEEN, MAX_STATE_BYTES,
    Observation, OutputLimits, ReaderDiff, MAX_BATCH, MAX_OUTPUT_BYTES,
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


def test_last_seen_batch_matches_sequential_look():
    batch, sequential = LastSeenTable(), LastSeenTable()
    for table in (batch, sequential):
        table.look('ann', 'box', 'full', 0)
        table.look('bob', 'box', 'empty', 0)
        table.look('ann', 'omitted', 'keep', 0)
    observations = [
        Observation('bob', 'box', 'full', 1),
        Observation('ann', 'new', '', 1),
        Observation('ann', 'box', None, 2),
        Observation('bob', 'missing', None, 3),
    ]
    expected = []
    for o in observations:
        diff = sequential.look(o.reader, o.thing, o.now, o.now_ms)
        if diff is not None:
            expected.append(ReaderDiff(o.reader, diff))
    assert batch.observe_batch(observations) == tuple(expected)
    assert batch.snapshot() == sequential.snapshot()
    assert batch.now_ms == sequential.now_ms == 3
    assert batch.observe_batch((), OutputLimits(0, 0)) == ()
    assert batch.now_ms == 3


@pytest.mark.parametrize('late', [
    Observation('', 'box', 'x', 9), Observation('ann', '', 'x', 9),
    Observation('ann', 'box', b'x', 9), Observation('ann', 'box', '\ud800', 9),
    Observation('\ud800', 'box', 'x', 9), Observation('ann', '\ud800', 'x', 9),
    Observation('ann', 'box', 'é' * 1025, 9),
    Observation('ann', 'box', 'x', True), Observation('ann', 'box', 'x', 9.0),
    Observation('ann', 'box', 'x', -1), Observation('ann', 'box', 'x', 2**64),
    Observation('ann', 'box', 'x', 4), object(), ('ann', 'box', 'x', 9),
])
def test_last_seen_batch_late_failure_preserves_rows_and_clock(late):
    table = LastSeenTable()
    table.look('ann', 'original', 'old', 1)
    before = table.snapshot(), table.now_ms
    with pytest.raises(ValueError):
        table.observe_batch([Observation('ann', 'original', 'changed', 5), late])
    assert (table.snapshot(), table.now_ms) == before
    assert table.look('ann', 'original', 'new', 1) == Diff('original', 'old', 'new')


@pytest.mark.parametrize('limits', [OutputLimits(1, MAX_OUTPUT_BYTES), OutputLimits(2, 13)])
def test_last_seen_batch_output_limit_refusal_is_atomic(limits):
    table = LastSeenTable()
    table.look('é', '箱', '古', 0)
    table.look('b', 'x', 'y', 0)
    before = table.snapshot(), table.now_ms
    observations = [Observation('é', '箱', '新', 1), Observation('b', 'x', None, 2)]
    # First diff = 2+3+3+3 = 11 bytes; second = 1+1+1 = 3.
    assert table.observe_batch(observations[:1], OutputLimits(1, 11))
    # Restore independently, so refusal must preserve both diffs, not consume one.
    table = LastSeenTable()
    table.look('é', '箱', '古', 0)
    table.look('b', 'x', 'y', 0)
    with pytest.raises(ValueError, match='output limit'):
        table.observe_batch(observations, limits)
    assert (table.snapshot(), table.now_ms) == before
    assert len(table.observe_batch(observations, OutputLimits(2, 14))) == 2


def test_last_seen_batch_duplicate_pairs_and_reader_isolation():
    table = LastSeenTable()
    table.observe_batch([Observation('a', 'box', 'old', 0), Observation('b', 'box', 'old', 0)])
    before = table.snapshot(), table.now_ms
    for now in ('old', 'new', None):
        with pytest.raises(ValueError, match='duplicate'):
            table.observe_batch([Observation('a', 'box', now, 1), Observation('a', 'box', None, 2)])
        assert (table.snapshot(), table.now_ms) == before
    assert table.observe_batch([
        Observation('b', 'box', 'new', 1), Observation('a', 'box', None, 1),
    ]) == (ReaderDiff('b', Diff('box', 'old', 'new')), ReaderDiff('a', Diff('box', 'old', None)))
    assert table.observe_batch([Observation('a', 'box', 'new', 1)], OutputLimits(0, 0)) == ()


def test_last_seen_batch_disappearance_capacity_and_equal_time():
    table = LastSeenTable()
    for n in range(MAX_LAST_SEEN):
        table.look('r', str(n), 'full', 0)
    before = table.snapshot(), table.now_ms
    # A later capacity failure must roll back an earlier changed row and clock.
    with pytest.raises(ValueError, match='capacity'):
        table.observe_batch([Observation('r', '1', 'changed', 1), Observation('r', 'extra', 'x', 2)])
    assert (table.snapshot(), table.now_ms) == before
    # Removing later cannot rescue an earlier intermediate capacity overflow.
    with pytest.raises(ValueError, match='capacity'):
        table.observe_batch([Observation('r', 'extra', 'x', 1), Observation('r', '0', None, 1)])
    assert (table.snapshot(), table.now_ms) == before
    assert table.observe_batch([
        Observation('r', '0', None, 2**64 - 1),
        Observation('r', 'extra', '', 2**64 - 1),
        Observation('r', 'missing', None, 2**64 - 1),
    ]) == (ReaderDiff('r', Diff('0', 'full', None)),)
    assert len(table) == MAX_LAST_SEEN
    assert table.now_ms == 2**64 - 1
    assert table.observe_batch([]) == ()
    assert table.now_ms == 2**64 - 1


@pytest.mark.parametrize('observations', [None, {}, 'x', iter(()), [None], [dict(reader='a')]])
def test_last_seen_batch_unknown_inputs(observations):
    table = LastSeenTable()
    with pytest.raises(ValueError):
        table.observe_batch(observations)
    assert table.snapshot() == () and table.now_ms == 0


@pytest.mark.parametrize('limits', [
    None, {}, (1, 1), OutputLimits(True, 1), OutputLimits(1, False),
    OutputLimits(-1, 0), OutputLimits(MAX_BATCH + 1, 0),
    OutputLimits(0, -1), OutputLimits(0, MAX_OUTPUT_BYTES + 1), OutputLimits(1.0, 0),
])
def test_last_seen_batch_invalid_limits(limits):
    table = LastSeenTable()
    with pytest.raises(ValueError):
        table.observe_batch([], limits)
    assert table.snapshot() == () and table.now_ms == 0


def test_last_seen_batch_inclusive_hard_bounds():
    table = LastSeenTable()
    reader, was, now = 'é' * 64, 'é' * 1024, 'x' * 2048
    things = [str(n).zfill(128) for n in range(MAX_BATCH)]
    table.observe_batch([Observation(reader, thing, was, 0) for thing in things], OutputLimits(0, 0))
    before = table.snapshot(), table.now_ms
    with pytest.raises(ValueError, match='batch limit'):
        table.observe_batch([Observation('r', str(n), '', 1) for n in range(MAX_BATCH + 1)])
    assert (table.snapshot(), table.now_ms) == before
    changes = [Observation(reader, thing, now, 1) for thing in things]
    with pytest.raises(ValueError, match='output limit'):
        table.observe_batch(changes, OutputLimits(MAX_BATCH, MAX_OUTPUT_BYTES - 1))
    assert (table.snapshot(), table.now_ms) == before
    assert len(table.observe_batch(tuple(changes))) == MAX_BATCH
