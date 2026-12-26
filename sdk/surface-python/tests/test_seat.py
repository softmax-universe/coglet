"""``coglet_surface.seat``: the host loop, and the binding against the real library.

The binding tests need ``cargo build -p coglet-seat --lib``. They look for the
library in ``target/`` or at ``COGLET_SEAT_LIBRARY``, and skip without one.
"""
import json
import os
from pathlib import Path
import sys

import pytest

from coglet_surface import Rejection
from coglet_surface.codec import encode_profile, validate
from coglet_surface.seat import (
    PENDING, Seat, SeatError, SeatHost, Step, Stopped, Until, step_all,
)

ID = 'coglet:' + 'a' * 64
C = 'c' * 32


def action(n):
    return {'id': f'{n:032x}', 'coglet': ID, 'capability': 'game.move',
            'args': {'to': n}, 'deadline': 9, 'correlation_id': C}


def request(n, capability='llm.chat'):
    return {'id': f'{n:032x}', 'correlation_id': C, 'capability': capability,
            'model': 'default', 'input': {'messages': []}}


class Scripted:
    """Stands in for a seat: returns the next step and keeps the events."""
    def __init__(self, *steps):
        self.steps, self.events = list(steps), []

    def step(self, events, logical_time):
        for event in events:
            validate('common::event', event)
        self.events.extend(events)
        actions, requests = self.steps.pop(0) if self.steps else ([], [])
        return Step(actions, requests, b'log')


def host(seat, model=lambda r: {'text': 'hi'}, act=lambda a: {'ok': True}, **options):
    return SeatHost(seat, model=model, act=act, clock=lambda: 5, **options)


def test_requests_and_actions_are_answered():
    seat = Scripted(([action(1)], [request(2)]))
    logs = []
    assert host(seat, log=logs.append).send('game.view', {'x': 1}) == []
    assert [e['kind'] for e in seat.events] == ['game.view', 'action.outcome', 'llm.reply']
    assert [e['seq'] for e in seat.events] == [1, 2, 3]
    assert seat.events[1]['payload'] == {
        'id': action(1)['id'], 'correlation_id': C,
        'status': 'succeeded', 'result': {'ok': True}}
    assert seat.events[2]['payload'] == {
        'request_id': request(2)['id'], 'status': 'succeeded', 'output': {'text': 'hi'}}
    assert seat.events[2]['correlation_id'] == C
    assert logs == [b'log'] * 3


def test_a_pending_action_is_finished_later():
    seat = Scripted(([action(1), action(2)], []))
    loop = host(seat, act=lambda a: PENDING)
    assert loop.send('game.view', {}) == [action(1), action(2)]
    with pytest.raises(ValueError):
        loop.finish(action(1)['id'], {'at': 1.5})
    assert loop.finish(action(2)['id'], {}) == [action(1)]
    assert loop.finish(action(1)['id'], error=Rejection('cancelled', 'no')) == []
    assert [e['payload']['status'] for e in seat.events[1:]] == ['succeeded', 'cancelled']
    with pytest.raises(KeyError):
        loop.finish(action(1)['id'], {})


def test_no_result_is_an_empty_one():
    seat = Scripted(([action(1), action(2)], []))
    loop = host(seat, act=lambda a: PENDING if a == action(2) else None)
    loop.send('game.view', {})
    loop.finish(action(2)['id'])
    assert [(e['payload']['status'], e['payload']['result']) for e in seat.events[1:]] == [
        ('succeeded', {})] * 2


def test_refusals_reach_the_guest():
    def refuse(_):
        raise Rejection('resource_exhausted', 'budget spent')

    seat = Scripted(([action(1)], [request(2), request(3, 'llm.complete')]))
    host(seat, model=refuse, act=refuse).send('game.view', {})
    assert [e['payload']['error']['code'] for e in seat.events[1:]] == [
        'resource_exhausted', 'resource_exhausted', 'permission_denied']


@pytest.mark.parametrize('failing', ['model', 'act'])
def test_a_failing_callback_is_raised_and_nothing_is_lost(failing):
    def fail(_):
        raise OSError('key=secret')

    seat = Scripted(([action(1)], [request(2)]))
    loop = host(seat, **{failing: fail})
    with pytest.raises(OSError):
        loop.send('game.view', {})
    loop.resume()
    answers = [e['payload'] for e in seat.events[1:]]
    assert sorted(a['status'] for a in answers) == ['failed', 'succeeded']
    assert 'secret' not in json.dumps(answers)


def test_an_unusable_result_is_a_failure():
    seat = Scripted(([], [request(2)]))
    loop = host(seat, model=lambda r: {'cost': 0.5})
    with pytest.raises(ValueError):
        loop.send('game.view', {})
    loop.resume()
    assert seat.events[1]['payload']['status'] == 'failed'


def test_a_guest_that_never_rests_is_bounded():
    seat = Scripted(*[([], [request(n)]) for n in range(10)])
    loop = host(seat, max_steps=3)
    with pytest.raises(SeatError):
        loop.send('game.view', {})
    assert len(seat.events) == 3
    with pytest.raises(SeatError):
        loop.resume()
    assert len(seat.events) == 6


def waiting(until, *, waits=1, deadline=1_000):
    """A host whose guest has staged a wait, and stages another after each outcome."""
    seat = Scripted(*[([action(n) | {'deadline': deadline}], []) for n in range(1, waits + 1)])
    now = [0]
    loop = SeatHost(seat, model=lambda r: {}, act=lambda a: until, clock=lambda: now[0])
    loop.send('game.view', {})
    return seat, loop, now


@pytest.mark.parametrize('seen, news, at, ended', [
    (['walking'], False, 99, None),
    (['there'], False, 1, 'changed'),
    (['walking'], True, 1, 'input'),
    (['walking'], False, 100, 'timeout'),
])
def test_a_wait_is_held_until_there_is_something_new(seen, news, at, ended):
    observed = ['walking']
    seat, loop, now = waiting(Until(observed, limit_us=100))
    observed[0] = 'changed in place'  # the host's own value, which was copied
    assert loop.wake_at == 100 and loop.pending == []
    now[0] = at
    loop.observe(seen, {'at': at}, news=news)
    if ended is None:
        assert len(seat.events) == 1 and loop.wake_at == 100
    else:
        assert seat.events[1]['payload']['status'] == 'succeeded'
        assert seat.events[1]['payload']['result'] == {'at': at, 'ended': ended}
        assert loop.pending == [] and loop.wake_at is None


@pytest.mark.parametrize('limit', [None, 5_000])
def test_the_action_deadline_bounds_a_wait(limit):
    seat, loop, now = waiting(Until(0, limit_us=limit), deadline=70)
    assert loop.wake_at == 70
    now[0] = 70
    loop.observe(0)
    assert seat.events[1]['payload']['result'] == {'ended': 'timeout'}


def test_waits_that_run_out_are_held_longer():
    _, loop, now = waiting(Until(0, limit_us=10, longest_us=35), waits=6)
    held = []
    for seen in (0, 0, 0, 0, 1):
        held.append(loop.wake_at - now[0])
        now[0] = loop.wake_at
        loop.observe(seen)
    assert held == [10, 20, 35, 35, 35]
    assert loop.wake_at - now[0] == 10  # the last one ended with a change


@pytest.mark.parametrize('refused', [False, True])
def test_another_action_starts_the_waits_short_again(refused):
    def act(a):
        if a['args']['to'] != 2:
            return Until(0, limit_us=10, longest_us=100)
        if refused:
            raise Rejection('conflict', 'no')

    seat = Scripted(*[([action(n) | {'deadline': 1_000}], []) for n in (1, 2, 3)])
    now = [0]
    loop = SeatHost(seat, clock=lambda: now[0], model=lambda r: {}, act=act)
    loop.send('game.view', {})
    now[0] = 10
    loop.observe(0)  # times out, then the guest acts and waits again
    assert loop.wake_at == 20


def test_a_held_wait_can_be_finished():
    seat, loop, _ = waiting(Until(0, limit_us=10))
    assert loop.finish(action(1)['id'], error=Rejection('cancelled', 'no')) == []
    assert loop.wake_at is None
    loop.observe(1)
    assert len(seat.events) == 2


def test_an_unusable_wait_result_keeps_the_wait():
    seat, loop, _ = waiting(Until(0))
    with pytest.raises(ValueError):
        loop.observe(1, {'at': 1.5})
    assert loop.wake_at == 1_000
    loop.observe(1)
    assert seat.events[1]['payload']['result'] == {'ended': 'changed'}


def test_longest_needs_a_limit():
    with pytest.raises(ValueError):
        Until(0, longest_us=10)


def find_library():
    if path := os.environ.get('COGLET_SEAT_LIBRARY'):
        return path
    suffix = 'dylib' if sys.platform == 'darwin' else 'so'
    target = Path(__file__).resolve().parents[3] / 'target'
    found = [p for profile in ('debug', 'release')
             if (p := target / profile / f'libcoglet_seat.{suffix}').exists()]
    return max(found, key=lambda p: p.stat().st_mtime) if found else None


@pytest.fixture(scope='module')
def library():
    path = find_library()
    if path is None:
        pytest.skip('coglet-seat is not built')
    return path


def leb(n):
    """Signed LEB128, which also reads as unsigned for the small values here."""
    out = bytearray()
    while True:
        byte, n = n & 0x7f, n >> 7
        if n == 0 and not byte & 0x40:
            return bytes(out + bytes([byte]))
        out.append(byte | 0x80)


def vec(*items):
    return leb(len(items)) + b''.join(items)


def name(text):
    return leb(len(text)) + text.encode()


def guest(records, trap=False):
    """A module that passes each ``(import, record)`` to the host on every step."""
    i32, i64 = b'\x7f', b'\x7e'
    imports = ['emit', 'llm', 'log']
    body, data, at = b'\x00', [], 16
    for call, record in records:
        raw = encode_profile(record)
        data.append(b'\x00\x41' + leb(at) + b'\x0b' + leb(len(raw)) + raw)
        # i32.const ptr, i32.const len, call, drop
        body += (b'\x41' + leb(at) + b'\x41' + leb(len(raw))
                 + b'\x10' + leb(imports.index(call)) + b'\x1a')
        at += len(raw)
    body += b'\x00\x0b' if trap else b'\x41\x00\x0b'
    alloc = b'\x00\x41' + leb(32768) + b'\x0b'
    sections = [
        (1, vec(b'\x60' + vec(i32, i32) + vec(i32), b'\x60' + vec(i32) + vec(i32),
                b'\x60' + vec(i32, i32, i64, i64, i64) + vec(i32))),
        (2, vec(*[name('coglet_v0') + name(n) + b'\x00\x00' for n in imports])),
        (3, vec(leb(1), leb(2))),
        (5, vec(b'\x01\x01\x01')),
        (7, vec(name('memory') + b'\x02\x00', name('abi_alloc') + b'\x00\x03',
                name('handle') + b'\x00\x04')),
        (10, vec(leb(len(alloc)) + alloc, leb(len(body)) + body)),
        (11, vec(*data)),
    ]
    return b'\x00asm\x01\x00\x00\x00' + b''.join(
        bytes([n]) + leb(len(s)) + s for n, s in sections)


CONFIG = {
    'grants': ['game.move', 'llm.chat'], 'events': ['game.view'],
    'compute': 5_000_000, 'wall_time_us': 10_000_000, 'memory_pages': 16,
    'stack_bytes': 256 << 10, 'host_bytes': 1 << 20, 'outputs': 4,
    'data_bytes': 4096, 'log_bytes': 256,
}
MANIFEST = json.dumps({
    'version': '1.0', 'id': ID, 'subscriptions': ['game.view'],
    'required_capabilities': ['game.move'], 'exclusive_outputs': [],
    'budgets': {'compute': 1, 'compute_mode': 'wamr-2.4.3-fast-cumulative-v1',
                'memory_pages': 16, 'wall_time_us': 1000, 'max_events': 8,
                'host_bytes': 4096},
}).encode()
ENTRY = {'level': 'info', 'message': 'awake', 'fields': {}}
RECORDS = [('log', ENTRY), ('emit', action(1)), ('llm', request(2))]
EVENT = {'source': 'surface:' + '0' * 64, 'kind': 'game.view', 'seq': 1,
         'logical_time': 1, 'payload': {}, 'correlation_id': C}


def test_the_binding_steps_a_real_seat(library):
    with Seat(library, guest(RECORDS), MANIFEST, CONFIG, seed=7) as seat:
        assert seat.subscribes('game.view') and not seat.subscribes('game.map')
        step = seat.step([EVENT], 1)
        assert step == Step([action(1)], [request(2)], b'info: awake\n')
        assert seat.compute > 0 and seat.time_us >= 0
        # The ids are used up.
        assert seat.step([EVENT], 2) == Step([], [], b'info: awake\n')
    with pytest.raises(ValueError, match='closed'):
        seat.step([EVENT], 3)


def test_step_all_and_stopped_steps(library):
    good = Seat(library, guest(RECORDS), MANIFEST, CONFIG)
    bad = Seat(library, guest(RECORDS, trap=True), MANIFEST, CONFIG)
    step, stopped = step_all([(good, [EVENT]), (bad, [EVENT])], 1)
    assert step.actions == [action(1)]
    assert isinstance(stopped, Stopped) and 'unreachable' in stopped.reason
    assert stopped.logs == b'info: awake\n'
    with pytest.raises(Stopped):
        bad.step([EVENT], 2)
    assert step_all([], 2) == []
    for turns, time in (([(good, [EVENT])] * 2, 2), ([(good, [])], 2),
                        ([(good, [EVENT])], -1)):
        with pytest.raises(ValueError):
            step_all(turns, time)


def test_a_refused_package_says_why(library):
    with pytest.raises(SeatError, match='game.move'):
        Seat(library, guest(RECORDS), MANIFEST, CONFIG | {'grants': []})


def test_the_host_loop_drives_a_real_seat(library):
    asked, acted = [], []
    with Seat(library, guest(RECORDS), MANIFEST, CONFIG) as seat:
        loop = SeatHost(seat, model=lambda r: asked.append(r) or {'text': 'hi'},
                        act=lambda a: acted.append(a) or {})
        assert loop.send('game.view', {}) == []
    assert (asked, acted) == ([request(2)], [action(1)])


def test_a_real_seat_is_stepped_only_when_a_wait_ends(library):
    with Seat(library, guest(RECORDS[1:2]), MANIFEST, CONFIG) as seat:
        loop = SeatHost(seat, model=lambda r: {}, act=lambda a: Until('here'),
                        clock=lambda: 1)
        loop.send('game.view', {})
        assert loop.wake_at == action(1)['deadline']
        loop.observe('here')
        assert loop.wake_at == action(1)['deadline']
        loop.observe('there')
        assert loop.wake_at is None
