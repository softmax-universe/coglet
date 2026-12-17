"""The adapter between a scripted runtime and a stand-in relay. No Wasm and no network."""
import json
from pathlib import Path
import subprocess
import sys
import time
import uuid

import pytest
from coglet_surface.codec import decode_profile, encode_profile

from coglet_aide.relay import Relay, bootstrap as read_bootstrap
from coglet_aide.surface import BACKLOG, AideSurface
from stand_in import TOKEN, App

S, C = 'surface:' + 'a' * 64, 'coglet:' + 'c' * 64


class Runtime:
    """The runtime's side of the link, driven by hand in place of `serve`."""

    def __init__(self, tmp_path, bootstrap):
        self.surface = AideSurface(S, C, tmp_path / 'ledger', bootstrap,
                                   relay=lambda path: Relay(path, retry=0.05))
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


def test_binds_to_the_aide_2_backend(runtime, relay):
    assert relay.path == '/v2/workspaces/00000000-0000-4000-8000-000000000000/aide/2/backend'
    assert relay.tokens == [TOKEN]


def test_a_request_is_an_event_and_its_reply_an_answer(runtime, relay):
    app = App(relay)
    key = app.ask('hello', {'app': {'id': 'lmms'}, 'volume': 0.25})
    event = runtime.event('aide.request')
    assert (event['app'], event['id'], event['method']) == (app.id, key, 'hello')
    assert json.loads(event['params_json']) == {'app': {'id': 'lmms'}, 'volume': 0.25}
    done = runtime.act('aide.reply', app=app.id, id=key, ok=True, body_json='{"chat":{"thread":"t"}}')
    assert runtime.outcome(done)['status'] == 'succeeded'
    assert app.hear(lambda m: True) == {'jsonrpc': '2.0', 'id': key, 'result': {'chat': {'thread': 't'}}}


def test_a_method_the_protocol_gains_reaches_the_coglet(runtime, app):
    key = app.ask('future.method')
    assert runtime.event('aide.request')['method'] == 'future.method'
    runtime.act('aide.reply', app=app.id, id=key, ok=False, body_json='{"code":-32000,"message":"no"}')
    assert app.hear(lambda m: m['id'] == key)['error']['message'] == 'no'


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
    app.ask('ping')
    runtime.event('aide.request')
    assert not any(f['type'] == 'event' and f['body']['kind'] == 'action.outcome' for f in runtime.frames)


def test_bad_arguments_and_oversize_frames(runtime, app):
    assert runtime.act('aide.act', app=app.id, params_json='{') == 'invalid_argument'
    assert runtime.act('aide.act', app=app.id, params_json='NaN') == 'invalid_argument'
    assert runtime.act('aide.act', app='nobody', params_json='{}') == 'not_found'
    key = app.ask('chat.send', {'text': 'x' * 1_000_001})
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


def test_a_flood_waits_for_the_runtime(runtime, app):
    runtime.surface.backlog = BACKLOG
    for i in range(300):
        app.ask('sense', {'seq': i})
    for _ in range(50):
        runtime.turn()
        time.sleep(0.005)
    assert not any(f['type'] == 'event' and f['body']['kind'] == 'aide.sense' for f in runtime.frames)
    runtime.surface.backlog = 0
    assert [json.loads(runtime.event('aide.sense')['params_json'])['seq'] for _ in range(300)] == list(range(300))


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
