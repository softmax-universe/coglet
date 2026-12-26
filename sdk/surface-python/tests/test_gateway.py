"""``coglet_surface.gateway`` against the real program and a local fake provider.

Needs ``cargo build -p coglet-llm --bin coglet-llm-gateway``. The tests look for
it in ``target/`` or at ``COGLET_LLM_GATEWAY``, and skip without it.
"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import threading

import pytest

from coglet_surface import Rejection
from coglet_surface.gateway import GatewayError, ModelGateway
from coglet_surface.seat import SeatHost, Step

ACCOUNT = 'coglet:' + 'a' * 64
OTHER = 'coglet:' + 'b' * 64


def request(n, **changes):
    return {'id': f'{n:032x}', 'correlation_id': 'c' * 32, 'capability': 'llm.chat',
            'model': 'default',
            'input': {'messages': [{'role': 'user', 'content': 'hi'}]}} | changes


@pytest.fixture(scope='module')
def program():
    target = Path(__file__).parents[3] / 'target'
    found = [Path(p) for p in [os.environ.get('COGLET_LLM_GATEWAY')] if p] or [
        p for p in (target / mode / 'coglet-llm-gateway' for mode in ('debug', 'release'))
        if p.exists()]
    if not found:
        pytest.skip('coglet-llm-gateway is not built')
    return found[0]


@pytest.fixture
def provider():
    class Handler(BaseHTTPRequestHandler):
        def do_POST(self):
            self.rfile.read(int(self.headers['content-length']))
            server.calls += 1
            body = json.dumps({
                'choices': [{'message': {'content': 'hello'}, 'finish_reason': 'stop'}],
                'usage': {'prompt_tokens': 10, 'completion_tokens': 2}}).encode()
            self.send_response(server.status)
            self.send_header('content-length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    server.calls, server.status = 0, 200
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield server
    server.shutdown()
    server.server_close()


def config(tmp_path, provider, budget=1_000_000):
    return {'ledger': tmp_path / 'ledger.sqlite', 'budget': budget, 'models': {'default': {
        'api': 'openai', 'model': 'fixture', 'secret_env': 'FIXTURE_KEY',
        'endpoint': f'http://127.0.0.1:{provider.server_port}/v1/chat/completions',
        'max_output_tokens': 100, 'max_prompt_bytes': 1000,
        'input_micro_per_token': 1, 'output_micro_per_token': 3, 'timeout_ms': 5000}}}


ENV = {'FIXTURE_KEY': 'not-a-real-key'}
COST = 10 * 1 + 2 * 3
CEILING = (1000 + 1024) * 1 + 100 * 3


def refusal(gateway, account, value):
    with pytest.raises(Rejection) as refused:
        gateway.ask(account, value)
    return refused.value.error['code']


def test_calls_are_charged_and_recorded(program, provider, tmp_path):
    settings = config(tmp_path, provider)
    with ModelGateway(program, settings, env=ENV) as gateway:
        output = gateway.model(ACCOUNT)(request(1))
        assert output['text'] == 'hello'
        assert gateway.ledger(ACCOUNT) == {'budget': 1_000_000, 'spent': COST, 'reserved': 0}
        assert gateway.ledger(OTHER) == {'budget': 1_000_000, 'spent': 0, 'reserved': 0}
        assert refusal(gateway, ACCOUNT, request(1, input={'messages': []})) == 'conflict'
        assert refusal(gateway, ACCOUNT, request(2, model='missing')) == 'not_found'
        assert refusal(gateway, ACCOUNT, request(3, capability='llm.complete')) == (
            'permission_denied')
    # The recording outlives the process and needs neither budget nor provider.
    with ModelGateway(program, settings | {'budget': 0}, env=ENV) as gateway:
        assert gateway.ask(ACCOUNT, request(1)) == output
        assert refusal(gateway, ACCOUNT, request(4)) == 'resource_exhausted'
        assert gateway.ledger(ACCOUNT) == {'budget': 0, 'spent': COST, 'reserved': 0}
        assert refusal(gateway, OTHER, request(1)) == 'resource_exhausted'
    assert provider.calls == 1


def test_a_call_without_a_receipt_is_not_sent_again(program, provider, tmp_path):
    provider.status = 500
    with ModelGateway(program, config(tmp_path, provider), env=ENV) as gateway:
        for _ in range(2):
            assert refusal(gateway, ACCOUNT, request(1)) == 'unavailable'
        assert gateway.ledger(ACCOUNT)['reserved'] == CEILING
    assert provider.calls == 1


def test_a_seat_host_is_answered(program, provider, tmp_path):
    class Scripted:
        def __init__(self):
            self.events = []

        def step(self, events, logical_time):
            self.events.extend(events)
            return Step([], [request(1)] if len(self.events) == 1 else [], b'')

    seat = Scripted()
    with ModelGateway(program, config(tmp_path, provider), env=ENV) as gateway:
        SeatHost(seat, model=gateway.model(ACCOUNT), act=None).send('game.view', {})
    reply = seat.events[1]['payload']
    assert reply['status'] == 'succeeded' and reply['output']['text'] == 'hello'


def test_an_interrupted_call_closes_the_gateway(program, provider, tmp_path, monkeypatch):
    def interrupted():
        raise KeyboardInterrupt

    with ModelGateway(program, config(tmp_path, provider), env=ENV) as gateway:
        monkeypatch.setattr(gateway._process.stdout, 'readline', interrupted)
        with pytest.raises(KeyboardInterrupt):
            gateway.ask(ACCOUNT, request(1))
        with pytest.raises(GatewayError, match='closed'):
            gateway.ledger(ACCOUNT)


def test_bad_configuration_and_commands_are_errors(program, provider, tmp_path):
    with pytest.raises(GatewayError, match='FIXTURE_KEY'):
        ModelGateway(program, config(tmp_path, provider), env={})
    gateway = ModelGateway(program, config(tmp_path, provider), env=ENV)
    with pytest.raises(GatewayError):
        gateway.ask('nobody', request(1))
    assert gateway.ask(ACCOUNT, request(1))['text'] == 'hello'
    gateway.close()
    with pytest.raises(GatewayError, match='closed'):
        gateway.ledger(ACCOUNT)
