"""Finished receipts are removed 24 hours after the later of end time and deadline."""
import sqlite3

import pytest
from coglet_surface.codec import decode, encode
from coglet_surface.surface import RETENTION, Operation, ProtocolError, Surface
from test_surface import CID, COGLET, SURFACE, act

MINUTE = 60_000_000


def cid(n):
    return f'{n:032x}'


def start(tmp_path, now, *, create=False, limit=2, result={}):
    surface = Surface(SURFACE, {COGLET}, tmp_path / 'state.db', create=create,
                      clock=None if now is None else lambda: now[0], stop=lambda: None, max_receipts=limit)
    surface.register(Operation('expression.set_expression', 'expression.control',
        'action', 'expression::set-expression', 'surface::empty-map',
        ('display.face',), lambda args, context: None, lambda args, context: result))
    surface.open(CID)
    surface.receive(encode('surface::surface-message', {'type': 'hello_reply', 'body': {
        'selection': {'version': '0.1'}, 'correlation_id': CID}}))
    grant(surface)
    return surface


def grant(surface):
    surface.grant([{'coglet': COGLET, 'operations': ['expression.set_expression'],
                    'resources': ['display.face'], 'expires': 1 << 62}])
    surface.drain()


def send(surface, n, deadline=None):
    # `act` always names grant epoch 1; these tests reopen, so name the current one.
    action = dict(id=cid(n), coglet=COGLET, capability='expression.set_expression',
                  args=dict(expression='listening', intensity=500, duration_ms=1000),
                  deadline=deadline or surface.last_clock + 1_000_000, correlation_id=cid(n))
    surface.receive(encode('surface::surface-message', {'type': 'act', 'body': {
        'grant_epoch': surface._get('epoch'), 'action': action}}))
    return surface.drain()


def ids(surface):
    return sorted(int(row[0], 16) for row in surface.db.execute('SELECT id FROM actions'))


def advance(surface, now, by):
    now[0] += by
    surface.now()
    surface.last_health = surface.last_received = now[0]


def test_full_ledger_accepts_a_new_action_after_the_window(tmp_path):
    now = [0]
    surface = start(tmp_path, now, create=True)
    send(surface, 1)
    send(surface, 2, deadline=10 * MINUTE)  # Rejected: too far ahead, so it ages from there.
    advance(surface, now, RETENTION + MINUTE)
    send(surface, 3)
    assert ids(surface) == [2, 3]
    advance(surface, now, 10 * MINUTE)
    send(surface, 4)
    assert ids(surface) == [3, 4]
    assert surface.db.execute('SELECT COUNT(*) FROM retention').fetchone() == (2,)
    surface.close()


def test_retry_inside_the_window_gets_the_stored_receipt(tmp_path):
    surface = start(tmp_path, now := [0], create=True)
    first = act(surface)
    advance(surface, now, RETENTION - 1)
    retry = act(surface)
    assert retry[0]['body'] == first[0]['body']
    assert retry[1]['body']['payload'] == first[1]['body']['payload']
    send(surface, 2)
    with pytest.raises(ProtocolError, match='receipt retention'):
        send(surface, 3)
    surface.close()


def test_unfinished_actions_are_kept(tmp_path):
    surface = start(tmp_path, now := [0], create=True, result=None)
    send(surface, 1)
    advance(surface, now, 2 * RETENTION)
    send(surface, 2)
    assert ids(surface) == [1, 2]
    surface.close()


def test_reopening_keeps_end_times(tmp_path):
    now = [0]
    surface = start(tmp_path, now, create=True)
    send(surface, 1)
    advance(surface, now, RETENTION // 2)
    send(surface, 2)
    surface.close()

    surface = start(tmp_path, now)
    with pytest.raises(ProtocolError, match='receipt retention'):
        send(surface, 3)
    surface.close()

    now[0] = RETENTION + MINUTE  # Time while closed counts when the clock shows it.
    surface = start(tmp_path, now)
    send(surface, 3)
    assert ids(surface) == [2, 3]
    surface.close()


def test_identical_retry_after_the_window_is_not_executed(tmp_path):
    surface = start(tmp_path, now := [0], create=True)
    send(surface, 1, deadline=1_000_000)
    advance(surface, now, RETENTION + MINUTE)
    reply = send(surface, 1, deadline=1_000_000)
    body = decode('surface::surface-message', reply[0])['body']
    assert len(reply) == 1 and body['error']['code'] == 'deadline_exceeded'
    surface.close()


def test_default_clock_restarting_at_zero_drops_nothing_early(tmp_path, monkeypatch):
    monotonic = [3 * RETENTION]
    monkeypatch.setattr('time.monotonic_ns', lambda: monotonic[0] * 1000)
    surface = start(tmp_path, None, create=True)
    send(surface, 1)
    surface.close()

    monotonic[0] = 0  # A reboot: the default clock carries on from the saved value.
    surface = start(tmp_path, None)
    send(surface, 2)
    assert ids(surface) == [1, 2]
    monotonic[0] = RETENTION + MINUTE
    surface.last_health = surface.last_received = surface.now()
    send(surface, 3)
    assert ids(surface) == [3]
    surface.close()


def test_records_of_an_old_ledger_age_from_first_load(tmp_path):
    now = [0]
    surface = start(tmp_path, now, create=True)
    send(surface, 1)
    send(surface, 2)
    surface.close()
    db = sqlite3.connect(tmp_path / 'state.db')
    with db:
        db.execute('DROP TABLE retention')
    db.close()

    now[0] = 5 * RETENTION
    surface = start(tmp_path, now)
    advance(surface, now, RETENTION - 1)
    with pytest.raises(ProtocolError, match='receipt retention'):
        send(surface, 3)
    surface.close()

    surface = start(tmp_path, now)
    advance(surface, now, 1)
    send(surface, 3)
    assert ids(surface) == [3]
    # The previous version's insert is positional, so `actions` keeps its five columns.
    with surface.db:
        surface.db.execute('INSERT INTO actions VALUES (?,?,?,?,NULL)', (COGLET, cid(9), b'', b''))
    surface.close()
