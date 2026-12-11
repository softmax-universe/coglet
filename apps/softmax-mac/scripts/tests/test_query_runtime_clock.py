import importlib.util
import json
import os
from pathlib import Path
import socket
import tempfile
import threading
import time
import unittest

PATH = Path(__file__).resolve().parents[2] / 'tools/query_runtime_clock.py'
spec = importlib.util.spec_from_file_location('query_clock', PATH)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class QueryRuntimeClockTests(unittest.TestCase):
    def serve(self, transform=lambda v: v, delay=0):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        os.chmod(root.name, 0o700)
        path = Path(root.name).resolve() / 'ready.sock'
        server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        server.bind(str(path)); os.chmod(path, 0o600); server.listen(1)
        server.settimeout(0.5)  # Early client refusal must not strand accept().
        def worker():
            try:
                try:
                    stream, _ = server.accept()
                except (TimeoutError, OSError):
                    return
                with stream:
                    data = b''
                    while not data.endswith(b'\n'):
                        data += stream.recv(1024)
                    request = json.loads(data)
                    value = dict(version=2, ok=True, challenge=request['challenge'],
                                 daemon_instance='a' * 64, runtime_id='receiver',
                                 instance='b' * 64, anchor='c' * 64,
                                 logical_us=1234, continuous_us=5678)
                    time.sleep(delay)
                    try:
                        reply = transform(value)
                        stream.sendall((reply if isinstance(reply, str) else json.dumps(reply)).encode() + b'\n')
                    except BrokenPipeError:
                        pass
            finally:
                server.close()
        thread = threading.Thread(target=worker)
        thread.start()
        self.addCleanup(thread.join, 3)
        return path

    def test_real_unix_socket_sample_and_pinned_instances(self):
        path = self.serve()
        value = module.query(path, 'receiver', expect_daemon='a' * 64,
                             expect_instance='b' * 64)
        self.assertEqual(value['logical_us'], 1234)

    def test_refuses_restarts_and_ambiguous_or_foreign_replies(self):
        mutations = [lambda v: {**v, 'challenge': 'wrong'},
                     lambda v: {**v, 'runtime_id': 'different'},
                     lambda v: {**v, 'logical_us': True},
                     lambda v: {**v, 'ok': False},
                     lambda v: {**v, 'extra': 1},
                     lambda v: {**v, 'instance': 'restarted'},
                     lambda v: {**v, 'daemon_instance': 'restarted'},
                     lambda v: {**v, 'logical_us': -1}]
        for mutation in mutations:
            with self.subTest(mutation=mutation):
                path = self.serve(mutation)
                with self.assertRaises(ValueError):
                    module.query(path, 'receiver', expect_daemon='a' * 64,
                                 expect_instance='b' * 64)

    def test_identity_format_without_expected_pins(self):
        for field in ('daemon_instance', 'instance', 'anchor'):
            for invalid in ('short', 'A' * 64, 'g' * 64):
                with self.subTest(field=field, invalid=invalid):
                    path = self.serve(lambda v: {**v, field: invalid})
                    with self.assertRaisesRegex(ValueError, 'identity invalid'):
                        module.query(path, 'receiver')
        # Valid-format changes still fail the independent expected-instance pin.
        for field, options in [('daemon_instance', {'expect_daemon': 'a' * 64}),
                               ('instance', {'expect_instance': 'b' * 64})]:
            path = self.serve(lambda v: {**v, field: 'd' * 64})
            with self.assertRaisesRegex(ValueError, 'instance changed'):
                module.query(path, 'receiver', **options)

    def test_rejects_duplicate_raw_json(self):
        for field in ('logical_us', 'instance', 'challenge'):
            path = self.serve(lambda v: json.dumps(v)[:-1] + ',"' + field + '":0}')
            with self.assertRaisesRegex(ValueError, 'duplicate'):
                module.query(path, 'receiver')

    def test_absolute_deadline_and_oversized_reply(self):
        path = self.serve(delay=0.08)
        with self.assertRaises((TimeoutError, socket.timeout)):
            module.query(path, 'receiver', timeout=0.02)
        path = self.serve(lambda v: {**v, 'extra': 'x' * 8192})
        with self.assertRaises(ValueError):
            module.query(path, 'receiver')

    def test_private_endpoint_required_before_query(self):
        path = self.serve()
        # Release the test server independently; rejected metadata causes no IO.
        os.chmod(path, 0o666)
        with self.assertRaises(ValueError):
            module.query(path, 'receiver')
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
            stream.connect(str(path))
            stream.sendall(b'{"challenge":"cleanup"}\n')
            stream.recv(8192)


if __name__ == '__main__':
    unittest.main()