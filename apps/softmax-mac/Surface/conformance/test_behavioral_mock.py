"""Direct tests use real SDK negotiation, validation, grants and action ledger."""
import os
from pathlib import Path
import select
import socket
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import behavioral_mock as mock
from coglet_surface.codec import encode_profile, decode_profile
from coglet_surface.surface import Rejection
from coglet_surface.transport import Frames, frame


def envelope(kind, body):
    return encode_profile(dict(type=kind, body=body))


class BehavioralTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='softmax-behavioral-')
        self.addCleanup(self.tmp.cleanup)
        self.now = 1_000_000
        self.surface, self.model = mock.make_surface(self.tmp.name, clock=lambda: self.now)
        self.addCleanup(self.surface.close)
        hello = decode_profile(self.surface.open())
        self.surface.receive(envelope('hello_reply', dict(selection={'version': '0.2'},
                             correlation_id=hello['body']['correlation_id'])))
        mock.grant(self.surface)
        self.initial = self.drain()

    def drain(self):
        return [decode_profile(raw) for raw in self.surface.drain()]

    def request(self, op, args, *, action=False):
        request = dict(coglet=mock.OWNER, capability='softmax.app.' + op, args=args,
                       deadline=self.now + 1_000_000, correlation_id=uuid.uuid4().hex)
        epoch = self.surface._get('epoch')
        if action:
            request['id'] = uuid.uuid4().hex
            raw = envelope('act', dict(action=request, grant_epoch=epoch))
        else:
            raw = envelope('read', dict(request, grant_epoch=epoch))
        self.surface.receive(raw)
        return self.drain()

    def read(self, op, args):
        frames = self.request(op, args)
        self.assertEqual(len(frames), 1)
        self.assertTrue(frames[0]['body']['ok'], frames)
        return frames[0]['body']['value']

    def act(self, op, args):
        frames = self.request(op, args, action=True)
        self.assertTrue(frames[0]['body']['accepted'], frames)
        self.assertEqual(frames[-1]['body']['payload']['status'], 'succeeded', frames)
        return [m['body'] for m in frames if m['type'] == 'event'
                and m['body']['kind'] != 'action.outcome']

    def test_exact_caps_grants_and_closed_state(self):
        caps, grants = (m['body'] for m in self.initial)
        entry, = caps['entries']
        self.assertEqual(entry['name'], 'softmax.app')
        self.assertEqual(set(entry['events'] + entry['reads'] + entry['actions']), set(mock.OPERATIONS))
        self.assertEqual(entry['exclusive'], ['softmax.app_control'])
        grant, = grants['entries']
        self.assertEqual(set(grant['operations']), set(mock.OPERATIONS))
        self.assertEqual(grant['resources'], ['softmax.app_control'])
        self.assertEqual(grant['expires'], self.now + 60_000_000)
        state = self.read('state', {})
        self.assertEqual(len(state['windows']), len(mock.WINDOWS))
        self.assertTrue(all(not w['open'] and w['route'] is None for w in state['windows']))
        self.assertIsNone(state['focus'])
        self.assertEqual(self.read('controls', dict(window='settings', after=None, revision=None, limit=2))['controls'], [])

    def test_lifecycle_events_and_semantic_reads(self):
        event, = self.act('open_window', dict(window='settings'))
        self.assertEqual(event['kind'], 'softmax.app.window_changed')
        self.assertEqual(event['source'], mock.IDENTITY)
        self.assertEqual(event['payload'], dict(revision=2, window='settings', open=True, route='general'))
        self.assertEqual(self.act('open_window', dict(window='settings')), [])
        event, = self.act('navigate', dict(window='settings', route='hotkey'))
        self.assertEqual(event['kind'], 'softmax.app.view_changed')
        self.assertEqual(event['payload']['route'], 'hotkey')
        event, = self.act('set_focus', dict(window='settings', control='settings.search'))
        self.assertEqual(event['kind'], 'softmax.app.focus_changed')
        state = self.read('state', {})
        self.assertEqual(state['focus'], dict(window='settings', control='settings.search'))
        self.assertEqual(next(w for w in state['windows'] if w['window'] == 'settings')['route'], 'hotkey')
        events = self.act('close_window', dict(window='settings'))
        self.assertEqual([e['kind'] for e in events], ['softmax.app.window_changed', 'softmax.app.focus_changed'])
        self.assertEqual(events[0]['payload'], dict(revision=5, window='settings', open=False, route=None))
        self.assertIsNone(events[1]['payload']['control'])
        self.assertIsNone(self.read('state', {})['focus'])
        self.act('open_window', dict(window='settings'))
        self.assertEqual(self.model.route, 'general')

    def test_pagination_stability_and_stale_cursor(self):
        self.act('open_window', dict(window='settings'))
        args = dict(window='settings', after=None, revision=None, limit=2)
        first = self.read('controls', args)
        self.assertEqual(first, self.read('controls', args))
        self.assertEqual(len(first['controls']), 2)
        continuation = dict(args, after=first['next'], revision=first['revision'])
        second = self.read('controls', continuation)
        self.assertEqual([c['id'] for c in first['controls'] + second['controls']],
                         ['settings.search', 'settings.mock.action', 'settings.mock.third'])
        self.assertIsNone(second['next'])
        self.act('navigate', dict(window='settings', route='hotkey'))
        reply, = self.request('controls', continuation)
        self.assertFalse(reply['body']['ok'])
        self.assertEqual(reply['body']['error']['code'], 'conflict')
        reply, = self.request('controls', dict(continuation, revision=self.model.revision, after='forged'))
        self.assertEqual(reply['body']['error']['code'], 'conflict')

    def test_refusals_and_prepare_has_no_effect(self):
        before = self.model.state()
        self.model.prepare('softmax.app.open_window', {'window': 'settings'})
        self.model.stop()
        self.assertEqual(before, self.model.state())
        for op, args in [('open_window', {'window': 'main'}),
                         ('navigate', {'window': 'main', 'route': 'main'}),
                         ('navigate', {'window': 'settings', 'route': 'hotkey'}),
                         ('close_window', {'window': 'main'})]:
            frames = self.request(op, args, action=True)
            self.assertEqual(len(frames), 1)
            self.assertFalse(frames[0]['body']['accepted'])
            self.assertEqual(frames[0]['body']['error']['code'], 'unavailable')
            self.assertEqual(before, self.model.state())
        self.act('open_window', {'window': 'settings'})
        before = self.model.state()
        for control in ('missing', 'settings.mock.action'):
            frames = self.request('set_focus', dict(window='settings', control=control), action=True)
            self.assertFalse(frames[0]['body']['accepted'])
            self.assertEqual(frames[0]['body']['error']['code'], 'unavailable')
        self.assertEqual(before, self.model.state())

    def test_event_fences_current_grant_epoch(self):
        old = self.surface._get('epoch')
        mock.grant(self.surface)
        self.drain()
        with self.assertRaises(Rejection):
            self.surface.event(mock.OWNER, 'softmax.app.focus_changed',
                               dict(revision=1, window='settings', control=None), epoch=old)
        self.assertEqual(self.drain(), [])


class SocketTests(unittest.TestCase):
    def test_cli_sdk_socket_negotiation_and_cleanup(self):
        with tempfile.TemporaryDirectory(prefix='ss-') as directory:
            # macOS TMPDIR often starts at /var -> /private/var. Canonicalize
            # only this newly-created fixture, never caller input in the server.
            directory = str(Path(directory).resolve())
            process = subprocess.Popen([sys.executable, str(mock.HERE / 'behavioral_mock.py'),
                                        '--directory', directory], stdout=subprocess.PIPE,
                                       stderr=subprocess.PIPE, text=True)
            try:
                self.assertTrue(select.select([process.stdout], [], [], 10)[0], 'no readiness')
                line = process.stdout.readline().strip()
                if line != str(Path(directory) / 's.sock'):
                    _, errors = process.communicate(timeout=5)
                    self.fail('invalid mock readiness: ' + errors)
                self.assertEqual(line, str(Path(directory) / 's.sock'))
                with socket.socket(socket.AF_UNIX) as peer:
                    peer.settimeout(5)
                    peer.connect(line)
                    parser = Frames()
                    messages = []
                    while not messages:
                        data = peer.recv(65536)
                        self.assertTrue(data, 'unexpected socket EOF')
                        messages += [decode_profile(x) for x in parser.feed(data)]
                    hello, = messages
                    peer.sendall(frame(envelope('hello_reply', dict(selection={'version': '0.2'},
                        correlation_id=hello['body']['correlation_id']))))
                    messages = []
                    while len(messages) < 2:
                        data = peer.recv(65536)
                        self.assertTrue(data, 'unexpected socket EOF')
                        messages += [decode_profile(x) for x in parser.feed(data)]
                    self.assertEqual([m['type'] for m in messages], ['capabilities', 'grants'])
                stdout, stderr = process.communicate(timeout=10)
                self.assertEqual(process.returncode, 0, stderr)
                self.assertEqual(stdout, '')
                self.assertFalse(Path(line).exists())
                self.assertTrue((Path(directory) / 'ledger.sqlite3').is_file())
            finally:
                if process.poll() is None:
                    process.kill()
                    process.communicate()

    def test_owned_fixture_resolves_temporary_root_but_server_refuses_symlink_input(self):
        with tempfile.TemporaryDirectory(prefix='sa-') as tmp:
            root = Path(tmp).resolve()
            real = root / 'real'
            real.mkdir(mode=0o700)
            alias = root / 'alias'
            alias.symlink_to(real, target_is_directory=True)
            # Caller-supplied alias remains refused before any ledger creation.
            result = subprocess.run([sys.executable, str(mock.HERE / 'behavioral_mock.py'),
                                     '--directory', str(alias)], capture_output=True, text=True, timeout=10)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('not symlinked', result.stderr)
            self.assertFalse((real / 'ledger.sqlite3').exists())
            # A test-owned temp child under the same alias is explicitly resolved
            # before passing to the server; every socket/receipt assertion runs.
            with patch.object(tempfile, 'tempdir', str(alias)):
                self.test_cli_sdk_socket_negotiation_and_cleanup()

    def test_cli_rejects_nonprivate_directory_before_ledger(self):
        with tempfile.TemporaryDirectory(prefix='softmax-insecure-') as directory:
            os.chmod(directory, 0o755)
            result = subprocess.run([sys.executable, str(mock.HERE / 'behavioral_mock.py'),
                                     '--directory', directory], capture_output=True, text=True, timeout=10)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, '')
            self.assertFalse((Path(directory) / 'ledger.sqlite3').exists())


if __name__ == '__main__':
    unittest.main(verbosity=2)
