"""An app talks to a compiled coglet: stand-in relay, real adapter process, real cogletd, real Wasm."""
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import pytest
from coglet_surface.codec import decode_profile, encode_profile

from coglet_aide.surface import CATALOG
from stand_in import App

TOOLS = ('COGLET_AIDE_DAEMON', 'COGLET_AIDE_WASM')
pytestmark = pytest.mark.skipif(not all(os.environ.get(k) for k in TOOLS),
                                reason='runs in Rust CI through surfaces/aide/check-native.sh')
ROOT = Path(__file__).resolve().parents[3]
S, C = 'surface:' + 'a' * 64, 'coglet:' + 'c' * 64
HELLO = {'app': {'id': 'lmms'},
         'sensors': [{'name': 'transport', 'subscribe': {'reports': 'state', 'min_interval_ms': 250}}],
         'actuators': [{'name': 'set_control'}]}


def setup(wasm):
    """The ABI suite's minimal setup, with this guest, its operations and real budgets."""
    cases = json.loads((ROOT / 'conformance/abi/cases.json').read_text())
    result = next(c['steps'][0]['send'] for c in cases if c['name'] == 'no-effects')
    actions = ['aide.act', 'aide.chat_message', 'aide.reply', 'aide.subscribe']
    result['manifest'].update(id=C, subscriptions=['aide.closed', 'aide.request', 'aide.sense'],
                              required_capabilities=actions, exclusive_outputs=[])
    result['manifest']['budgets'].update(compute_mode='wamr-2.4.3-fast-cumulative-v1', compute=1_000_000_000,
                                         memory_pages=256, wall_time_us=5_000_000, host_bytes=8_000_000)
    files = result['initial_files']
    files['/code/bin/step.wasm'] = wasm.hex()
    provenance = decode_profile(bytes.fromhex(files['/code/build/provenance.cbor']))
    provenance['rewritten_sha256'] = sha256(wasm).hexdigest()
    files['/code/build/provenance.cbor'] = encode_profile(provenance).hex()
    result['native_schedule'] = dict(trace_id=result['inputs']['trace_id'], seed=7,
                                     runtime_bytes=16_777_216, stack_bytes=262_144)
    return result


class Cogent:
    """The two processes a host runs, sharing one short private directory."""

    def __init__(self, home, bootstrap, log):
        self.home, self.bootstrap, self.log = home, bootstrap, log
        (home / 'setup.json').write_text(json.dumps(setup(Path(os.environ[TOOLS[1]]).read_bytes())))
        (home / 'binding.json').write_text(json.dumps(dict(surface=S, permitted_coglets=[C])))
        self.daemon, self.adapter = self.run_daemon(), self.run_adapter()

    def run_daemon(self):
        (self.home / 's/c').unlink(missing_ok=True)     # cogletd never replaces a socket; its supervisor does.
        return subprocess.Popen(
            [os.environ[TOOLS[0]], '--surface-service-socket', self.home / 's/c', self.home / 'binding.json',
             str(os.getuid()), self.home / 'wal', self.home / 'setup.json', '--trusted-extension-catalog',
             CATALOG / 'aide.catalog.v1.json', (CATALOG / 'aide.catalog.v1.sha256').read_text().strip()],
            stderr=self.log)

    def run_adapter(self):
        return subprocess.Popen(
            [sys.executable, '-m', 'coglet_aide', '--socket', self.home / 's/c', '--binding',
             self.home / 'binding.json', '--ledger', self.home / 'ledger', '--bootstrap', self.bootstrap],
            stderr=self.log)

    def stop(self, *processes):
        for process in processes or (self.adapter, self.daemon):
            process.terminate()
            process.wait(timeout=10)


@pytest.fixture
def cogent(tmp_path, bootstrap):
    with tempfile.TemporaryDirectory(prefix='aide-', dir='/tmp') as home, (tmp_path / 'log').open('w+') as log:
        result = Cogent(Path(home).resolve(), bootstrap, log)
        try:
            yield result
        finally:
            result.stop()
            log.seek(0)
            print(log.read())


def says(text):
    return lambda m: m.get('method') == 'chat.message' and m['params']['message']['text'] == text


def test_an_app_talks_to_a_coglet_that_uses_its_actuator(cogent, relay):
    assert relay.bound.wait(30)
    app = App(relay)
    hello = app.ask('hello', HELLO)
    assert app.hear(lambda m: m['id'] == hello)['result'] == {
        'chat': {'thread': 'main', 'last_seq': 0, 'busy': False}}

    subscribe = app.hear(lambda m: m.get('method') == 'subscribe')
    assert subscribe['params'] == {'sensor': 'transport'}
    app.answer(subscribe['id'], result={'interval_ms': 250})
    app.ask('sense', {'sensor': 'transport', 'seq': 1, 'value': {'bar': 12.5}})
    app.ask('chat.send', {'text': '/see transport'})
    app.hear(says('saw: {"bar":12.5}'))

    sent = app.ask('chat.send', {'text': '/act set_control {"control":"master.volume","value":0.8}'})
    assert app.hear(lambda m: m['id'] == sent)['result'] == {'thread': 'main', 'seq': 3}
    act = app.hear(lambda m: m.get('method') == 'act')
    assert act['params'] == {'actuator': 'set_control', 'args': {'control': 'master.volume', 'value': 0.8}}
    app.answer(act['id'], result={'result': 0.8})
    app.hear(says('done: {"result":0.8}'))

    # The same request again is the same message, not a second one.
    app.ask('chat.send', {'text': 'ignored'}, key=sent)
    assert app.hear(lambda m: m['id'] == sent)['result']['seq'] == 3


def test_the_conversation_survives_a_restart_of_the_runtime(cogent, relay):
    assert relay.bound.wait(30)
    app = App(relay)
    app.ask('hello', {'app': {'id': 'lmms'}})
    app.ask('chat.send', {'text': 'hi'})
    app.hear(says('echo: hi'))

    cogent.stop(cogent.daemon)
    end = time.monotonic() + 10
    while relay.bound.is_set() and time.monotonic() < end:
        time.sleep(0.01)
    assert not relay.bound.is_set(), 'the cogent must be absent while its runtime is'

    cogent.daemon = cogent.run_daemon()
    assert relay.bound.wait(30)
    hello = app.ask('hello', {'app': {'id': 'lmms'}})
    assert app.hear(lambda m: m['id'] == hello)['result']['chat']['last_seq'] == 2
    history = app.ask('chat.history', {'after_seq': 1})
    assert [m['text'] for m in app.hear(lambda m: m['id'] == history)['result']['messages']] == ['echo: hi']


def test_one_app_cannot_take_the_cogent_from_another(cogent, relay):
    assert relay.bound.wait(30)
    other, app = App(relay), App(relay)
    link = relay.backend

    def answered(asker, key):
        while True:
            to, message = relay.next(60)
            if to == asker.id and message.get('id') == key:
                return message

    # As large as the runtime takes, then too large for it.
    assert 'result' in answered(app, app.ask('hello', {'app': {'id': 'lmms'}, 'pad': '"' * 130_000}))
    refused = answered(app, app.ask('chat.send', {'text': 'hi', 'context': 'x' * 270_000}))
    assert refused['error']['data']['code'] == 'too_large'
    # Readings faster than the coglet can use them.
    for i in range(400):
        app.ask('sense', {'sensor': 's0', 'seq': i, 'value': i})
    answered(other, other.ask('chat.history', {'after_seq': 1_000_000}))
    assert relay.backend is link and relay.bound.is_set()
