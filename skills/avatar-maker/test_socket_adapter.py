"""Disposable socket proof; no installed service, credentials or model calls."""
import json
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from socket_adapter import MAX_FRAME, Adapter, decode
from validate import Invalid


class SocketTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='maker-')
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.store = self.root / 'store'
        self.store.mkdir(mode=0o700)
        self.address = self.root / 'maker.sock'
        self.child = subprocess.Popen([sys.executable, '-B', str(Path(__file__).with_name('socket_adapter.py')),
                                       '--socket', str(self.address), '--store', str(self.store)],
                                      stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        self.addCleanup(self.stop)
        for _ in range(300):
            if self.address.exists():
                break
            if self.child.poll() is not None:
                self.fail(self.child.stderr.read().decode())
            time.sleep(.01)
        self.assertTrue(self.address.exists())

    def stop(self):
        if self.child.poll() is None:
            self.child.terminate()
        self.child.wait(timeout=5)
        self.child.stderr.close()

    def exchange(self, raw):
        with socket.socket(socket.AF_UNIX) as conn:
            conn.settimeout(16)
            conn.connect(str(self.address))
            conn.sendall(raw)
            conn.shutdown(socket.SHUT_WR)
            result = bytearray()
            while part := conn.recv(65536):
                result.extend(part)
            return json.loads(result)

    def call(self, name, arguments=None, **binding):
        return self.exchange(json.dumps({'binding': {'owner': 'owner', 'cogent': 'one', 'conversation': 'chat'} | binding,
                                         'name': name, 'arguments': arguments or {}}).encode())

    def test_real_make_revise_preview_isolation_quota_and_teardown(self):
        self.assertEqual(self.address.stat().st_mode & 0o777, 0o600)
        made = self.call('avatar_make', {'brief': 'make main #123456'})
        self.assertEqual(made['outcome'], 'ok')
        self.assertEqual(len(made['response']['candidates']), 3)
        candidate = made['response']['candidates'][0]['candidate']
        edited = self.call('avatar_edit', {'candidate': candidate, 'brief': 'change main #abcdef'})
        preview = edited['response']['candidates'][0]
        self.assertEqual(preview['visual']['palette']['main'], '#abcdef')
        self.assertEqual(self.call('avatar_preview', {'candidate': preview['candidate']})['response']['candidates'][0], preview)
        for binding in ({'owner': 'other'}, {'cogent': 'other'}, {'conversation': 'other'}):
            self.assertEqual(self.call('avatar_preview', {'candidate': candidate}, **binding), {'outcome': 'invalid'})
        for name in ('avatar_select', 'avatar_undo', 'tools/call'):
            self.assertEqual(self.call(name, {'candidate': candidate, 'person': True}), {'outcome': 'invalid'})
        self.assertEqual(self.call('avatar_make', {'owner': 'other'}), {'outcome': 'invalid'})
        self.assertEqual(self.call('avatar_current')['response']['current'], {'revision': 0, 'selected': None})
        for _ in range(6):
            self.assertEqual(self.call('avatar_make')['outcome'], 'ok')
        self.assertEqual(self.call('avatar_make'), {'outcome': 'quota'})
        self.assertEqual(self.call('avatar_preview', {'candidate': candidate})['outcome'], 'ok')
        self.stop()
        self.assertFalse(self.address.exists())
        # Every per-request Maker was closed; persisted drafts survive shutdown.
        self.assertEqual(len(list(self.store.glob('*/authoring.sqlite'))), 4)

    def test_invalid_frames_and_deadline(self):
        for raw in (b'{}', b'null', b'[]', b'\xff', b'{"binding":NaN}', b'{}{}',
                    b'{"binding":{},"binding":{}}', b' ' * (MAX_FRAME + 1)):
            self.assertEqual(self.exchange(raw), {'outcome': 'invalid'})
        self.assertEqual(self.call('avatar_make', {'brief': 'not supported'}), {'outcome': 'invalid'})
        # Held client read is bounded and does not execute any request.
        with patch('socket_adapter.DEADLINE', .02), Adapter(self.root / 'second.sock', self.root) as adapter:
            left, right = socket.socketpair()
            with left, right:
                adapter.handle(left)
                self.assertEqual(json.loads(right.recv(100)), {'outcome': 'unavailable'})

    def test_scope_bound_and_exclusive_store(self):
        with self.assertRaises((BlockingIOError, Invalid)):
            Adapter(self.root / 'second.sock', self.store)
        self.stop()
        with Adapter(self.root / 'second.sock', self.store) as adapter:
            request = decode(json.dumps({'binding': {'owner': 'a', 'cogent': 'b', 'conversation': 'c'},
                                         'name': 'avatar_current', 'arguments': {}}).encode())
            with patch('socket_adapter.MAX_SCOPES', 0):
                self.assertEqual(json.loads(adapter.dispatch(request, 1)), {'outcome': 'quota'})
            # Expired work never starts; a worker with an exhausted startup
            # budget is killed and joined rather than left behind.
            self.assertEqual(json.loads(adapter.dispatch(request, 0)), {'outcome': 'unavailable'})
            self.assertEqual(json.loads(adapter.dispatch(request, .0001)), {'outcome': 'unavailable'})
            import multiprocessing
            self.assertEqual(multiprocessing.active_children(), [])


if __name__ == '__main__':
    unittest.main()
