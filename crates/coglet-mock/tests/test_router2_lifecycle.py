"""Bridge unit controls are not lifecycle qualification; real oracles live in Rust."""
import importlib.util
import io
import json
from pathlib import Path
import socket
import struct
import sys
import tempfile
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import router2_lifecycle_peer as peer
import run_router2_conformance as gate


class LifecycleTests(unittest.TestCase):
    def test_executable_requires_explicit_cargo_artifact_and_exact_test(self):
        with patch.dict(peer.os.environ, {}, clear=True):
            with self.assertRaises(KeyError):
                peer.executable('expected')
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / 'explicit'
            binary.touch()
            binary.chmod(0o700)
            with patch.dict(peer.os.environ, {'COGLET_ROUTER2_INSTALLED_EXE': str(binary)}):
                result = SimpleNamespace(returncode=0, stdout='expected: test\n')
                with patch.object(peer.subprocess, 'run', return_value=result) as run:
                    self.assertEqual(peer.executable('expected'), binary)
                    self.assertEqual(run.call_args.args[0], [str(binary), '--list'])
                result.stdout = 'other: test\n'
                with patch.object(peer.subprocess, 'run', return_value=result):
                    with self.assertRaises(ValueError):
                        peer.executable('expected')

    def test_four_unchanged_frames_and_eof(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / 'operator.sock'
            requests = [dict(version='local-1', operation_id=f'{n:02x}' * 16, op=op,
                             params=dict(device='fixed-device', target='fixed-target'))
                        for n, op in enumerate(('deploy', 'status', 'stop', 'status'), 1)]
            replies = [dict(operation_id=r['operation_id'], marker=n) for n, r in enumerate(requests)]
            received = []
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
                server.bind(str(path))
                server.listen(4)
                def serve():
                    for reply in replies:
                        with server.accept()[0] as connection, connection.makefile('rb') as incoming:
                            length = struct.unpack('>I', peer.read_exact(incoming, 4))[0]
                            received.append(json.loads(peer.read_exact(incoming, length)))
                            raw = json.dumps(reply).encode()
                            connection.sendall(struct.pack('>I', len(raw)) + raw)
                thread = threading.Thread(target=serve, daemon=True)
                thread.start()
                encoded = [peer.encode(r) for r in requests]
                output = io.BytesIO()
                peer.bridge(io.BytesIO(b''.join(struct.pack('>I', len(r)) + r for r in encoded)), output, path, root)
                thread.join(2)
                self.assertFalse(thread.is_alive())
            self.assertEqual(received, requests)
            stream = io.BytesIO(output.getvalue())
            actual = []
            while prefix := stream.read(4):
                actual.append(peer.decode(peer.read_exact(stream, struct.unpack('>I', prefix)[0])))
            self.assertEqual(actual, replies)
            self.assertEqual(json.loads((root / 'operator-transcript.json').read_text()),
                             [dict(request=r, reply=v) for r, v in zip(requests, replies)])
            self.assertTrue((root / 'operator-eof').exists())

    def test_truncated_oversized_or_empty_input_cannot_publish_eof(self):
        for raw in (b'', b'\0', struct.pack('>I', 1048577), b'\0\0\0\2\xa0'):
            with self.subTest(raw=raw), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                with self.assertRaises((ValueError, EOFError)):
                    peer.bridge(io.BytesIO(raw), io.BytesIO(), root / 'absent', root)
                self.assertFalse((root / 'operator-eof').exists())

    def test_neutral_schedule_reproduces_in_complete_relay_group(self):
        path = ROOT / 'crates/coglet-runtime/tools/generate_router2_sender_lifecycle.py'
        spec = importlib.util.spec_from_file_location('sender_lifecycle_inputs', path)
        assert spec is not None and spec.loader is not None
        generator = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(generator)
        relative = Path('conformance/hub2/sender-lifecycle-deploy-stop-status.json')
        with tempfile.TemporaryDirectory() as tmp, patch.object(generator, 'ROOT', Path(tmp)):
            generator.generate()
            self.assertEqual((Path(tmp) / relative).read_bytes(), (ROOT / relative).read_bytes())
        body = json.loads((ROOT / relative).read_text())
        requests = [s['send'] for s in body['steps'] if 'send' in s]
        self.assertEqual([r['op'] for r in requests], ['deploy', 'status', 'stop', 'status'])
        self.assertEqual({r['version'] for r in requests}, {'local-1'})
        self.assertTrue(all('method' not in r and 'context' not in r for r in requests))
        active, pending = gate.inventory()
        self.assertIn(generator.CASE, active)
        self.assertNotIn('all-method-positive-relay-and-exact-grants', pending)
        self.assertIn('NOT protected R3', body['description'])


if __name__ == '__main__':
    unittest.main()
