import pytest
from coglet_surface.codec import encode
from coglet_surface.surface import Surface, ProtocolError, Operation
from test_surface import SURFACE, COGLET, make_surface, act


def cid(n):
    return f'{n:032x}'


def rows(surface):
    return surface.db.execute('SELECT COUNT(*) FROM actions').fetchone()[0]


def capped(tmp_path, limit, *, create=True, deferred=False):
    from test_surface import CID
    calls = []
    surface = Surface(SURFACE, {COGLET}, tmp_path / 'state.db', create=create, clock=lambda: 0,
                      stop=lambda: calls.append('stop'), max_receipts=limit)
    surface.register(Operation('expression.set_expression', 'expression.control',
        'action', 'expression::set-expression', 'surface::empty-map',
        ('display.face',), lambda args, context: None,
        lambda args, context: calls.append(args) or (None if deferred else {})))
    surface.open(CID)
    surface.receive(encode('surface::surface-message', {'type': 'hello_reply', 'body': {
        'selection': {'version': '0.1'}, 'correlation_id': CID}}))
    surface.grant([{'coglet': COGLET, 'operations': ['expression.set_expression'],
                    'resources': ['display.face'], 'expires': 2000000}])
    surface.drain()
    return surface, calls


def fill(surface):
    """One accepted and one rejected (bad capability argument window) row."""
    ok = act(surface, id=cid(1), correlation_id=cid(1))
    bad = act(surface, id=cid(2), correlation_id=cid(2), deadline=10_000_000_000)
    assert ok[0]['body']['accepted'] is True
    assert bad[0]['body']['accepted'] is False
    return ok, bad


def test_overflow_fails_closed_without_insert_effect_or_accept(tmp_path):
    surface, calls = capped(tmp_path, 2)
    fill(surface)
    assert rows(surface) == 2 and len(calls) == 2  # 'stop' + one effect
    effects = list(calls)
    with pytest.raises(ProtocolError, match='receipt retention'):
        act(surface, id=cid(3), correlation_id=cid(3))
    assert rows(surface) == 2
    assert surface.drain() == []
    assert surface.state == 'closed'
    assert [c for c in calls if c != 'stop'] == [c for c in effects if c != 'stop']
    assert surface.db.execute('SELECT 1 FROM actions WHERE id=?', (cid(3),)).fetchone() is None


def test_overflow_rejectable_action_is_also_refused(tmp_path):
    surface, _ = capped(tmp_path, 2)
    fill(surface)
    with pytest.raises(ProtocolError, match='receipt retention'):
        act(surface, id=cid(4), correlation_id=cid(4), deadline=10_000_000_000)
    assert rows(surface) == 2


def test_retry_at_capacity_returns_original_without_reexecution(tmp_path):
    surface, calls = capped(tmp_path, 2)
    ok, bad = fill(surface)
    before = list(calls)
    retry_ok = act(surface, id=cid(1), correlation_id=cid(1))
    assert retry_ok[0]['body'] == ok[0]['body']
    assert retry_ok[1]['body']['payload']['status'] == 'succeeded'
    retry_bad = act(surface, id=cid(2), correlation_id=cid(2), deadline=10_000_000_000)
    assert retry_bad[0]['body'] == bad[0]['body']
    assert calls == before and rows(surface) == 2
    assert surface.state == 'ready'


def test_conflicting_reuse_at_capacity_adds_no_row(tmp_path):
    surface, calls = capped(tmp_path, 2)
    fill(surface)
    before = list(calls)
    out = act(surface, id=cid(1), correlation_id=cid(1),
              args=dict(expression='listening', intensity=1, duration_ms=1000))
    assert out[0]['body']['accepted'] is False
    assert out[0]['body']['error']['code'] == 'conflict'
    assert rows(surface) == 2 and calls == before


def test_reopen_full_ledger_enforces_cap_and_serves_retries(tmp_path):
    surface, _ = capped(tmp_path, 2)
    fill(surface)
    surface.close()
    reopened, calls = capped(tmp_path, 2, create=False)
    assert rows(reopened) == 2
    retry = act(reopened, id=cid(1), correlation_id=cid(1))
    assert retry[0]['body']['accepted'] is True
    assert calls == ['stop']
    with pytest.raises(ProtocolError, match='receipt retention'):
        act(reopened, id=cid(5), correlation_id=cid(5))
    assert rows(reopened) == 2
    # A reopen with a smaller bound retains every row; only new IDs are refused.
    reopened.close()
    smaller, _ = capped(tmp_path, 1, create=False)
    assert rows(smaller) == 2
    assert act(smaller, id=cid(2), correlation_id=cid(2), deadline=10_000_000_000)[0]['body']['accepted'] is False


def test_pending_recovery_unchanged_at_capacity(tmp_path):
    surface, calls = capped(tmp_path, 1, deferred=True)
    out = act(surface, id=cid(1), correlation_id=cid(1))
    assert out[0]['body']['accepted'] is True and len(out) == 1  # deferred completion
    with pytest.raises(ProtocolError, match='receipt retention'):
        act(surface, id=cid(2), correlation_id=cid(2))
    # fatal abort recorded the pending action terminal, preserving the row
    row = surface.db.execute('SELECT outcome FROM actions WHERE id=?', (cid(1),)).fetchone()
    assert row[0] is not None and rows(surface) == 1
    surface.close()
    reopened, _ = capped(tmp_path, 1, create=False)
    assert rows(reopened) == 1 and reopened._pending() == []


def test_default_bound_and_validation(tmp_path):
    surface, _ = make_surface(tmp_path)
    assert surface.max_receipts == 4096
    surface.close()
    for bad in (0, -1, True, 1.5, None):
        with pytest.raises(ValueError, match='max_receipts'):
            Surface(SURFACE, {COGLET}, tmp_path / 'x.db', create=True, stop=lambda: None, max_receipts=bad)


def test_retained_receipts_are_not_read_again_on_every_tick(tmp_path):
    surface, _ = capped(tmp_path, 10, deferred=True)
    fill(surface)
    read = []
    surface.db.set_trace_callback(lambda sql: 'FROM actions' in sql and read.append(sql))
    assert [aid for _, aid, _ in surface._pending()] == [cid(1)]
    surface.tick()
    assert read == []
    surface.db.set_trace_callback(None)
    surface.close()
