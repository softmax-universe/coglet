"""The adapter between a scripted runtime and a stand-in relay. No Wasm and no network."""
from functools import partial
import json
from pathlib import Path
import subprocess
import sys
import threading
import time
import uuid

import pytest
from coglet_surface.codec import decode_profile, encode_profile
from websockets.sync.client import connect

from coglet_aide.relay import Relay, bootstrap as read_bootstrap
from coglet_aide.surface import BACKLOG, WAITING, AideSurface
from stand_in import TOKEN, App

S, C = 'surface:' + 'a' * 64, 'coglet:' + 'c' * 64


class Runtime:
    """The runtime's side of the link, driven by hand in place of `serve`."""

    def __init__(self, tmp_path, bootstrap, **options):
        self.surface = AideSurface(S, C, tmp_path / 'ledger', partial(
            Relay, bootstrap, read_bootstrap(bootstrap)[0], retry=0.05), **options)
        self.frames = []
        self.connect()

    def connect(self):
        hello = decode_profile(self.surface.open())
        self._to('hello_reply', dict(selection=dict(version='0.1'),
                                     correlation_id=hello['body']['correlation_id']))
        self.surface.configured()

    def _to(self, kind, body):
        self.surface.receive(encode_profile(dict(type=kind, body=body)))

    def turn(self):
        self.surface.last_received = self.surface.now()     # A runtime that is there sends health.
        self.surface.poll()
        self.surface.tick()
        self.frames += [decode_profile(raw) for raw in self.surface.drain()]

    def until(self, wanted, timeout=10):
        """The first message from the adapter that is `wanted`, which is then forgotten."""
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            self.turn()
            for i, frame in enumerate(self.frames):
                if wanted(frame):
                    return self.frames.pop(i)['body']
            time.sleep(0.005)
        raise AssertionError(f'not seen in {[f["type"] for f in self.frames]}')

    def event(self, kind):
        return self.until(lambda f: f['type'] == 'event' and f['body']['kind'] == kind)['payload']

    def act(self, capability, *, lasts=10_000_000, **args):
        action = dict(id=uuid.uuid4().hex, coglet=C, capability=capability, args=args,
                      deadline=self.surface.now() + lasts, correlation_id=uuid.uuid4().hex)
        self._to('act', dict(grant_epoch=self.surface._get('epoch'), action=action))
        accept = self.until(lambda f: f['type'] == 'accept' and f['body']['id'] == action['id'])
        return action['id'] if accept['accepted'] else accept['error']['code']

    def outcome(self, action):
        return self.until(lambda f: f['type'] == 'event' and f['body']['kind'] == 'action.outcome'
                          and f['body']['payload']['id'] == action)['payload']


@pytest.fixture
def runtime(tmp_path, bootstrap, relay):
    result = Runtime(tmp_path, bootstrap)
    assert relay.bound.wait(5)
    yield result
    result.surface.leave()
    result.surface.close()


@pytest.fixture
def app(runtime, relay):
    app = App(relay)
    app.ask('hello', {'app': {'id': 'lmms'}})
    runtime.event('aide.request')
    return app


def test_a_request_is_an_event_and_its_reply_an_answer(runtime, relay):
    assert relay.path == '/v2/workspaces/00000000-0000-4000-8000-000000000000/aide/2/backend'
    app = App(relay)
    key = app.ask('hello', {'app': {'id': 'lmms'}, 'volume': 0.25})
    event = runtime.event('aide.request')
    assert (event['app'], event['id'], event['method']) == (app.id, key, 'hello')
    assert json.loads(event['params_json']) == {'app': {'id': 'lmms'}, 'volume': 0.25}
    done = runtime.act('aide.reply', app=app.id, id=key, ok=True, body_json='{"chat":{"thread":"t"}}')
    assert runtime.outcome(done)['status'] == 'succeeded'
    assert app.hear(lambda m: True) == {'jsonrpc': '2.0', 'id': key, 'result': {'chat': {'thread': 't'}}}


@pytest.mark.parametrize('name,params', [
    ('act', {'actuator': 'set_control', 'args': {'value': 0.8}}),
    ('pull', {'sensor': 'audio'}),
    ('subscribe', {'sensor': 'transport', 'interval_ms': 500}),
    ('unsubscribe', {'sensor': 'transport'}),
])
def test_a_call_completes_with_the_apps_answer(runtime, app, name, params):
    action = runtime.act('aide.' + name, app=app.id, params_json=json.dumps(params))
    message = app.hear(lambda m: True)
    assert message == {'jsonrpc': '2.0', 'id': str(uuid.UUID(action)), 'method': name, 'params': params}
    app.answer(message['id'], result={'value': 1.5})
    assert runtime.outcome(action)['result'] == {'ok': True, 'body_json': '{"value":1.5}'}


def test_the_apps_refusal_is_an_answer_not_a_failure(runtime, app):
    action = runtime.act('aide.act', app=app.id, params_json='{}')
    app.answer(app.hear(lambda m: True)['id'], error={'code': -32000, 'message': 'no', 'data': {'code': 'not_found'}})
    outcome = runtime.outcome(action)
    assert outcome['status'] == 'succeeded' and outcome['result']['ok'] is False
    assert json.loads(outcome['result']['body_json'])['data']['code'] == 'not_found'


def test_only_the_app_that_was_asked_can_answer(runtime, relay, app):
    other = App(relay)
    other.ask('hello')
    runtime.event('aide.request')
    action = runtime.act('aide.act', app=app.id, params_json='{}')
    key = app.hear(lambda m: True)['id']
    other.answer(key, result='forged')
    app.answer(key, result='real')
    assert runtime.outcome(action)['result']['body_json'] == '"real"'


def test_chat_and_sensing(runtime, app):
    runtime.act('aide.chat_state', app=app.id, params_json='{"thread":"t","busy":true}')
    message = app.hear(lambda m: True)
    assert message['method'] == 'chat.state' and uuid.UUID(message['id'])
    app.ask('sense', {'sensor': 'transport', 'seq': 1, 'value': {'bar': 12.5}})
    assert json.loads(runtime.event('aide.sense')['params_json'])['value'] == {'bar': 12.5}


def test_an_app_that_leaves_ends_its_calls(runtime, app):
    action = runtime.act('aide.act', app=app.id, params_json='{}')
    app.close()
    assert runtime.outcome(action)['error']['code'] == 'unavailable'
    assert runtime.event('aide.closed') == {'app': app.id}
    assert runtime.act('aide.act', app=app.id, params_json='{}') == 'not_found'


def test_a_lost_relay_closes_every_app_and_is_dialled_again(runtime, relay, app):
    action = runtime.act('aide.act', app=app.id, params_json='{}')
    relay.bound.clear()  # or the wait below may see the connection that is closing
    relay.backend.close()
    assert runtime.outcome(action)['error']['code'] == 'unavailable'
    assert runtime.event('aide.closed') == {'app': app.id}
    assert relay.bound.wait(5)
    app.ask('hello')
    assert runtime.event('aide.request')['app'] == app.id


def test_a_call_expires_at_its_deadline_and_a_late_answer_is_dropped(runtime, app):
    action = runtime.act('aide.act', app=app.id, params_json='{}', lasts=200_000)
    key = app.hear(lambda m: True)['id']
    assert runtime.outcome(action)['status'] == 'expired'
    app.answer(key, result=1)
    ping = app.ask('a.later.method')
    assert runtime.event('aide.request')['method'] == 'a.later.method'
    assert not any(f['type'] == 'event' and f['body']['kind'] == 'action.outcome' for f in runtime.frames)
    runtime.act('aide.reply', app=app.id, id=ping, ok=False, body_json='{"code":-32000,"message":"no"}')
    assert app.hear(lambda m: m['id'] == ping)['error']['message'] == 'no'


def test_bad_arguments_and_oversize_frames(runtime, app):
    assert runtime.act('aide.act', app=app.id, params_json='{') == 'invalid_argument'
    assert runtime.act('aide.act', app=app.id, params_json='NaN') == 'invalid_argument'
    assert runtime.act('aide.act', app='nobody', params_json='{}') == 'not_found'
    key = app.ask('chat.send', {'text': 'x' * 262_144})
    for _ in range(100):
        runtime.turn()
        time.sleep(0.005)
    assert app.hear(lambda m: m['id'] == key)['error']['data']['code'] == 'too_large'


def test_malformed_frames_are_dropped_and_the_link_lives(runtime, relay, app):
    for raw in ('[]', '{"frontend_id":1,"message":{}}', 'nonsense', '{"frontend_id":"a","message":{"jsonrpc":"1.0"}}',
                '{"frontend_id":"a","message":{"jsonrpc":"2.0","method":"x"}}',
                '{"frontend_id":"a","message":{"jsonrpc":"2.0","id":"1","method":"\\ud800"}}'):
        relay.backend.send(raw)
    key = app.ask('chat.history')
    assert runtime.event('aide.request')['id'] == key


def hold(runtime, count):
    """Let `count` events pile up, as they do while the coglet is busy."""
    runtime.surface.backlog = BACKLOG
    runtime.surface.tick = lambda: None
    end = time.monotonic() + 10
    while sum(map(len, runtime.surface.waiting.values())) < count and time.monotonic() < end:
        runtime.turn()
        time.sleep(0.005)
    runtime.turn()
    assert not any(f['type'] == 'event' and f['body']['kind'].startswith('aide.') for f in runtime.frames)


def test_a_busy_app_does_not_hold_up_another_and_its_own_events_stay_in_order(runtime, relay, app):
    other = App(relay)
    for i in range(300):
        app.ask('sense', {'sensor': 'transport', 'seq': i, 'value': i})
    for i in range(3):
        app.ask('sense', {'sensor': 'user_action', 'seq': i, 'events': [i]})
    asked, others = app.ask('chat.history'), other.ask('hello')
    hold(runtime, 6)
    runtime.surface.backlog = 0
    runtime.turn()
    events = [f['body']['payload'] for f in runtime.frames if f['type'] == 'event']
    assert events[1]['id'] == others and events[-1]['id'] == asked
    readings = [json.loads(e['params_json']) for e in events[:1] + events[2:-1]]
    assert [(r['sensor'], r['seq']) for r in readings] == [
        ('transport', 299), ('user_action', 0), ('user_action', 1), ('user_action', 2)]


def test_a_message_from_an_app_that_left_is_still_delivered(runtime, app):
    app.ask('sense', {'sensor': 'transport', 'seq': 1, 'value': 1})
    key = app.ask('chat.send', {'text': 'goodbye'})
    app.close()
    hold(runtime, 2)
    runtime.surface.backlog = 0
    runtime.turn()
    events = [f['body'] for f in runtime.frames if f['type'] == 'event']
    assert [e['kind'] for e in events] == ['aide.request', 'aide.closed'] and events[0]['payload']['id'] == key


def test_more_requests_than_can_wait_are_refused_as_busy(runtime, app):
    for _ in range(WAITING + 1):
        key = app.ask('chat.history')
    hold(runtime, WAITING)
    assert app.hear(lambda m: m['id'] == key)['error']['data']['code'] == 'busy'


def test_a_relay_that_stops_reading_is_survived_then_given_up(runtime, relay, app, monkeypatch):
    link, stuck = relay.backend, threading.Event()
    monkeypatch.setattr(runtime.surface.relay.socket, 'send', lambda text: stuck.wait(20))
    runtime.surface.backlog = BACKLOG
    for _ in range(1000):   # More refusals than can be queued.
        app.ask('chat.history')
        runtime.surface.poll()
    assert runtime.surface.relay.outgoing.full() and relay.backend is link
    monkeypatch.setattr('coglet_aide.relay.STALLED', 0)
    runtime.surface.poll()
    runtime.surface.poll()
    stuck.set()
    runtime.until(lambda f: relay.backend is not link)


def test_a_relay_that_is_stopped_while_dialling_never_binds(bootstrap, relay, monkeypatch):
    dialled = threading.Event()

    def slow(*args, **options):
        dialled.set()
        time.sleep(0.3)
        return connect(*args, **options)
    monkeypatch.setattr('coglet_aide.relay.connect', slow)
    late = Relay(bootstrap, read_bootstrap(bootstrap)[0])
    assert dialled.wait(5)
    late.stop()
    time.sleep(0.8)
    assert relay.tokens == []


def test_only_allowed_operations_are_granted(tmp_path, bootstrap, relay):
    with pytest.raises(ValueError, match='aide.atc'):
        Runtime(tmp_path, bootstrap, allow=['aide.atc'])
    runtime = Runtime(tmp_path, bootstrap, allow=['aide.request', 'aide.reply'])
    assert runtime.until(lambda f: f['type'] == 'grants')['entries'][0]['operations'] == ['aide.reply', 'aide.request']
    assert runtime.act('aide.act', app='any', params_json='{}') == 'permission_denied'
    runtime.surface.leave()
    runtime.surface.close()


def test_a_refused_credential_is_tried_again_and_can_be_rotated(tmp_path, bootstrap, relay):
    relay.accepts = {'rotated'}
    runtime = Runtime(tmp_path, bootstrap)
    time.sleep(0.3)
    assert set(relay.tokens) == {TOKEN} and not relay.bound.is_set()
    bootstrap.write_text(bootstrap.read_text().replace(TOKEN, 'rotated'))
    assert relay.bound.wait(10)
    runtime.surface.leave()
    runtime.surface.close()


def test_the_ledger_survives_a_restart_and_a_clock_behind_it(tmp_path, bootstrap, relay):
    first = Runtime(tmp_path, bootstrap)
    ahead = first.surface.now() + 3_600_000_000
    first.surface.clock = lambda: ahead
    first.surface.now()
    first.surface.leave()
    first.surface.close()
    second = Runtime(tmp_path, bootstrap)
    assert second.surface.now() > ahead
    second.surface.leave()
    second.surface.close()


@pytest.mark.parametrize('change', [
    dict(platform_url='http://example.com'), dict(platform_url='https://u:p@example.com'),
    dict(platform_url='ftp://example.com'), dict(credential=''),
    dict(workspace_id='../other'), dict(frontend_bindings={})])
def test_unsafe_bootstraps_are_refused(bootstrap, change):
    bootstrap.write_text(json.dumps({**json.loads(bootstrap.read_text()), **change}))
    with pytest.raises(ValueError):
        read_bootstrap(bootstrap)


def test_the_pinned_catalog_matches_its_source():
    builder = Path(__file__).resolve().parents[3] / 'spec/tests/build_aide.py'
    subprocess.run([sys.executable, builder, '--check'], check=True)
