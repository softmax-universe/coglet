"""Idle checkpoints bound disk syncs without throttling protocol timestamps."""
import pytest

from coglet_surface.surface import ProtocolError, RETENTION, Surface
from test_surface import COGLET, SURFACE, act, make_surface


@pytest.mark.parametrize('ticks_per_second', [100, 1000])
def test_idle_commits_follow_elapsed_time_not_tick_count(tmp_path, ticks_per_second):
    clock = [0]
    s, _ = make_surface(tmp_path, clock=lambda: clock[0])
    s.grant([])
    s.drain()
    commits = []
    s.db.set_trace_callback(lambda sql: commits.append(sql) if sql == 'COMMIT' else None)
    try:
        for i in range(1, 5 * ticks_per_second + 1):
            clock[0] = i * (1_000_000 // ticks_per_second)
            # Model a live peer without introducing receive()'s durable work.
            s.last_received = clock[0]
            s.tick()
            s.drain()
        assert len(commits) == 5
        assert s._get('clock') == 5_000_000
        for _ in range(100):
            s.tick()
        assert len(commits) == 5
    finally:
        s.close()


def test_idle_rollback_is_checked_between_checkpoints(tmp_path):
    clock = [100]
    s, calls = make_surface(tmp_path, clock=lambda: clock[0])
    try:
        clock[0] = 900_000
        s.tick()
        assert s._get('clock') == 100
        clock[0] -= 1
        with pytest.raises(ProtocolError, match='clock rollback'):
            s.tick()
        assert calls[-1] == 'stop' and s.state == 'closed'
    finally:
        s.close()


@pytest.mark.parametrize('default_clock', [False, True])
def test_restart_uses_durable_floor_not_unsaved_idle_sample(tmp_path, monkeypatch, default_clock):
    clock = [0]
    s, _ = make_surface(tmp_path, clock=lambda: clock[0])
    s.grant([])
    s.drain()
    clock[0] = 10_000_000
    s.last_received = s.last_health = s.now()
    clock[0] += 999_999
    s.tick()
    assert s.last_clock == clock[0] and s._get('clock') == 10_000_000
    s.ledger.close()  # Crash: no disconnect/checkpoint.
    if default_clock:
        monkeypatch.setattr('coglet_surface.surface.time.monotonic_ns', lambda: 1000)
    reopened = Surface(SURFACE, {COGLET}, tmp_path/'state.db', stop=lambda: None,
                       clock=None if default_clock else lambda: 10_000_000)
    try:
        assert reopened.now() == 10_000_000 + int(default_clock)
        reopened.clock = lambda: 9_999_999
        with pytest.raises(ProtocolError, match='clock rollback'):
            reopened.now()
    finally:
        reopened.close()


def test_protocol_and_retention_stamps_remain_durable_between_idle_checkpoints(tmp_path):
    clock = [0]
    s, _ = make_surface(tmp_path, clock=lambda: clock[0])
    clock[0] = 123_456
    act(s)
    assert s._get('clock') == clock[0]
    ended = s.db.execute('SELECT ended FROM retention').fetchone()[0]
    assert ended == 1_000_000  # Later of outcome time and action deadline.
    clock[0] += 500_000
    s.tick()
    assert s._get('clock') == 123_456
    s.ledger.close()
    # Restart at the persisted clock: losing idle time cannot age receipts early.
    reopened = Surface(SURFACE, {COGLET}, tmp_path/'state.db', stop=lambda: None,
                       clock=lambda: 123_456)
    try:
        reopened.now()
        reopened._prune()
        assert reopened.db.execute('SELECT COUNT(*) FROM actions').fetchone()[0] == 1
        reopened.clock = lambda: ended + RETENTION - 1
        reopened.now()
        reopened._prune()
        assert reopened.db.execute('SELECT COUNT(*) FROM actions').fetchone()[0] == 1
        reopened.clock = lambda: ended + RETENTION
        reopened.now()
        reopened._prune()
        assert reopened.db.execute('SELECT COUNT(*) FROM actions').fetchone()[0] == 0
    finally:
        reopened.close()
