"""POST /tail guard tests: request framing, key-set strictness, single slot, session pinning.

Test-only. The Tail CLI wrapper is mocked, so no operator receipt is ever produced.
Raw sockets are used so malformed framing headers reach the server unchanged
(urllib would normalize Content-Length and refuse Transfer-Encoding bodies).
"""
import json
import socket
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from server import BASE, make_server

H = 'aa' * 32
D = 'bb' * 32
C = 'coglet:' + 'cc' * 32
S = 'surface:' + 'dd' * 32
SESSION = 'ee' * 32


def fixture(session=SESSION, coglet=C):
    return {'version': 1, 'published_at': int(time.time()), 'session': session, 'hub': H,
            'targets': [{'coglet': coglet, 'device': D, 'connected': True,
                         'status': {'state': 'running', 'step': '1'},
                         'events': [{'source': S, 'target': coglet, 'seq': '1', 'kind': 'sensor.tick',
                                     'correlation_id': '11' * 16}]}],
            'presence': None}


class TailGuardTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.path = Path(self.temp.name) / 'console.json'
        self.put(fixture())
        patcher = patch('server.Tail')
        self.tail = patcher.start().return_value
        self.addCleanup(patcher.stop)
        self.tail.read.return_value = {'hex': '6869', 'from_offset': '0', 'next_offset': '2'}
        self.server = make_server(BASE / 'fixtures/demo.json', 0, live_export=self.path,
                                  coglet_cli='/startup/coglet', operator_socket='/startup/operator.sock')
        self.thread = threading.Thread(target=self.server.serve_forever)
        self.thread.start()
        self.port = self.server.server_port
        self.host = f'127.0.0.1:{self.port}'
        self.token = self.server.live_url.split('=')[1]
        self.addCleanup(self.stop)

    def stop(self):
        self.server.shutdown()
        self.thread.join()
        self.server.server_close()
        self.temp.cleanup()

    def put(self, value):
        self.path.write_text(json.dumps(value))
        self.path.chmod(0o600)

    def body(self, **overrides):
        value = {'target': C, 'from_offset': '0'}
        value.update(overrides)
        return json.dumps(value).encode()

    def send(self, payload, *, length='auto', extra=(), path='/tail', read_body=True, hold=None):
        """Send one raw POST and return (status, body). `length` may be a str, None (omit) or 'auto'."""
        lines = [f'POST {path} HTTP/1.1', f'Host: {self.host}', f'Origin: http://{self.host}',
                 f'Authorization: Bearer {self.token}', 'Connection: close']
        if length == 'auto':
            lines.append(f'Content-Length: {len(payload)}')
        elif length is not None:
            lines.append(f'Content-Length: {length}')
        lines.extend(extra)
        request = ('\r\n'.join(lines) + '\r\n\r\n').encode() + (payload if read_body else b'')
        with socket.create_connection(('127.0.0.1', self.port), timeout=10) as conn:
            conn.sendall(request)
            if hold is not None:
                hold(conn)
            chunks = []
            while True:
                data = conn.recv(65536)
                if not data:
                    break
                chunks.append(data)
        raw = b''.join(chunks)
        head, _, rest = raw.partition(b'\r\n\r\n')
        return int(head.split(b' ', 2)[1]), rest

    # --- Content-Length regex / 512-byte cap -------------------------------------------------
    def test_valid_request_reaches_tail_exactly_once(self):
        status, body = self.send(self.body())
        self.assertEqual(status, 200)
        self.assertEqual(json.loads(body)['next_offset'], '2')
        self.assertEqual(json.loads(body)['session'], SESSION)
        self.assertEqual(json.loads(body)['target'], C)
        self.tail.read.assert_called_once_with(C, D, '0')

    def test_content_length_must_be_single_canonical_positive_decimal_up_to_three_digits(self):
        payload = self.body()
        # Leading/trailing spaces are stripped by the HTTP header parser (OWS), so the regex never sees them.
        bad = ['0', '00', '0512', '+5', '-5', '5.0', '0x10', '1e2', 'abc', '', '1000', '9999', '٣٣']
        for value in bad:
            with self.subTest(length=value):
                status, _ = self.send(payload, length=value, read_body=False)
                self.assertEqual(status, 400)
        self.tail.read.assert_not_called()

    def test_missing_content_length_refused(self):
        status, _ = self.send(b'', length=None, read_body=False)
        self.assertEqual(status, 400)
        self.tail.read.assert_not_called()

    def test_duplicate_content_length_refused(self):
        payload = self.body()
        status, _ = self.send(payload, extra=[f'Content-Length: {len(payload)}'])
        self.assertEqual(status, 400)
        self.tail.read.assert_not_called()

    def test_512_byte_cap_boundary(self):
        # Pad with insignificant JSON whitespace so the key set stays valid.
        base = self.body()
        at_cap = base + b' ' * (512 - len(base))
        self.assertEqual(len(at_cap), 512)
        status, _ = self.send(at_cap)
        self.assertEqual(status, 200)
        self.assertEqual(self.tail.read.call_count, 1)
        over = base + b' ' * (513 - len(base))
        self.assertEqual(len(over), 513)
        status, _ = self.send(over, read_body=True)
        self.assertEqual(status, 400)
        self.assertEqual(self.tail.read.call_count, 1)

    def test_oversized_declared_length_refused_before_body_is_read(self):
        # Declare a huge body but send none: the guard must answer without waiting for it.
        started = time.monotonic()
        status, _ = self.send(b'', length='513', read_body=False)
        self.assertEqual(status, 400)
        self.assertLess(time.monotonic() - started, 4)
        self.tail.read.assert_not_called()

    # --- Transfer-Encoding refusal ------------------------------------------------------------
    def test_transfer_encoding_refused_even_with_valid_content_length(self):
        payload = self.body()
        for value in ['chunked', 'identity', 'gzip', 'Chunked, gzip']:
            with self.subTest(te=value):
                status, _ = self.send(payload, extra=[f'Transfer-Encoding: {value}'])
                self.assertEqual(status, 400)
        self.tail.read.assert_not_called()

    def test_chunked_body_without_content_length_refused(self):
        chunked = f'{len(self.body()):x}\r\n'.encode() + self.body() + b'\r\n0\r\n\r\n'
        status, _ = self.send(chunked, length=None, extra=['Transfer-Encoding: chunked'])
        self.assertEqual(status, 400)
        self.tail.read.assert_not_called()

    # --- Request key-set strictness -----------------------------------------------------------
    def test_request_key_set_must_be_exactly_target_and_from_offset(self):
        cases = {
            'extra key': {'target': C, 'from_offset': '0', 'device': D},
            'extra operation id': {'target': C, 'from_offset': '0', 'operation_id': '00'},
            'missing from_offset': {'target': C},
            'missing target': {'from_offset': '0'},
            'renamed offset': {'target': C, 'offset': '0'},
            'empty object': {},
        }
        for name, value in cases.items():
            with self.subTest(case=name):
                status, _ = self.send(json.dumps(value).encode())
                self.assertEqual(status, 503)
        self.tail.read.assert_not_called()

    def test_non_object_json_and_malformed_bodies_refused(self):
        for name, raw in {'array': b'[]', 'string': b'"x"', 'number': b'1', 'null': b'null',
                          'truncated': b'{"target":', 'not json': b'xxxxxxxx', 'nan': b'{"target":NaN}'}.items():
            with self.subTest(case=name):
                status, _ = self.send(raw)
                self.assertEqual(status, 503)
        self.tail.read.assert_not_called()

    def test_duplicate_json_keys_refused(self):
        raw = ('{"target":"%s","from_offset":"0","from_offset":"0"}' % C).encode()
        status, _ = self.send(raw)
        self.assertEqual(status, 503)
        self.tail.read.assert_not_called()

    def test_unknown_or_non_coglet_target_refused(self):
        for target in ['coglet:' + '00' * 32, S, 'world', 'runtime:' + D, D, 5, None, [C]]:
            with self.subTest(target=target):
                status, _ = self.send(self.body(target=target))
                self.assertEqual(status, 503)
        self.tail.read.assert_not_called()

    def test_cli_failure_is_a_generic_503_without_detail_leak(self):
        self.tail.read.side_effect = ValueError('secret /private/path detail')
        status, body = self.send(self.body())
        self.assertEqual(status, 503)
        self.assertNotIn(b'secret', body)
        self.assertNotIn(b'/private', body)

    # --- Routing / auth precede the framing checks --------------------------------------------
    def test_wrong_path_is_404_and_never_reaches_tail(self):
        status, _ = self.send(self.body(), path='/tail/extra')
        self.assertEqual(status, 404)
        status, _ = self.send(self.body(), path='/live')
        self.assertEqual(status, 404)
        self.tail.read.assert_not_called()

    # --- Single slot 429 ----------------------------------------------------------------------
    def test_second_concurrent_request_gets_429_and_slot_is_released_afterwards(self):
        entered, release = threading.Event(), threading.Event()

        def slow(*args):
            entered.set()
            self.assertTrue(release.wait(10))
            return {'hex': '6869', 'from_offset': '0', 'next_offset': '2'}

        self.tail.read.side_effect = slow
        first = {}
        worker = threading.Thread(target=lambda: first.update(zip(('status', 'body'), self.send(self.body()))))
        worker.start()
        try:
            self.assertTrue(entered.wait(10))
            status, body = self.send(self.body())
            self.assertEqual(status, 429)
            self.assertEqual(body, b'Log inspection already active')
            self.assertEqual(self.tail.read.call_count, 1)
        finally:
            release.set()
            worker.join()
        self.assertEqual(first['status'], 200)
        # Slot freed after success.
        self.tail.read.side_effect = None
        status, _ = self.send(self.body())
        self.assertEqual(status, 200)

    def test_slot_released_after_failure_and_after_refused_framing(self):
        self.tail.read.side_effect = ValueError('boom')
        self.assertEqual(self.send(self.body())[0], 503)
        self.tail.read.side_effect = None
        self.assertEqual(self.send(self.body())[0], 200)
        # Framing refusals happen before the slot is taken and must not consume it.
        for _ in range(3):
            self.assertEqual(self.send(self.body(), length='0', read_body=False)[0], 400)
        self.assertEqual(self.send(self.body())[0], 200)

    def test_framing_refusal_does_not_wait_on_busy_slot(self):
        entered, release = threading.Event(), threading.Event()

        def slow(*args):
            entered.set()
            release.wait(10)
            return {'hex': '', 'from_offset': '0', 'next_offset': '0'}

        self.tail.read.side_effect = slow
        worker = threading.Thread(target=lambda: self.send(self.body()))
        worker.start()
        try:
            self.assertTrue(entered.wait(10))
            # Bad framing is 400 (checked first), not 429.
            self.assertEqual(self.send(self.body(), length='0', read_body=False)[0], 400)
            self.assertEqual(self.send(self.body(), extra=['Transfer-Encoding: chunked'])[0], 400)
        finally:
            release.set()
            worker.join()

    # --- Mid-request session change -----------------------------------------------------------
    def test_session_change_during_inspection_refuses_and_discloses_nothing(self):
        def swap(*args):
            self.put(fixture(session='ff' * 32))
            return {'hex': '73656372657400', 'from_offset': '0', 'next_offset': '7'}

        self.tail.read.side_effect = swap
        status, body = self.send(self.body())
        self.assertEqual(status, 503)
        self.assertNotIn(b'736563', body)
        self.assertNotIn(b'hex', body)
        self.assertEqual(self.tail.read.call_count, 1)

    def test_target_removed_during_inspection_refuses(self):
        def swap(*args):
            self.put(fixture(coglet='coglet:' + '99' * 32))
            return {'hex': '6869', 'from_offset': '0', 'next_offset': '2'}

        self.tail.read.side_effect = swap
        status, body = self.send(self.body())
        self.assertEqual(status, 503)
        self.assertNotIn(b'hex', body)

    def test_export_becoming_invalid_during_inspection_refuses(self):
        def swap(*args):
            self.path.write_text('{}')
            return {'hex': '6869', 'from_offset': '0', 'next_offset': '2'}

        self.tail.read.side_effect = swap
        status, body = self.send(self.body())
        self.assertEqual(status, 503)
        self.assertNotIn(b'hex', body)

    def test_unchanged_session_across_republish_still_succeeds(self):
        # A fresh publish with the same producer session is not a session change.
        def republish(*args):
            self.put(fixture())
            return {'hex': '6869', 'from_offset': '0', 'next_offset': '2'}

        self.tail.read.side_effect = republish
        status, body = self.send(self.body())
        self.assertEqual(status, 200)
        self.assertEqual(json.loads(body)['session'], SESSION)

    def test_slot_released_after_session_change_refusal(self):
        def swap(*args):
            self.put(fixture(session='ff' * 32))
            return {'hex': '6869', 'from_offset': '0', 'next_offset': '2'}

        self.tail.read.side_effect = swap
        self.assertEqual(self.send(self.body())[0], 503)
        self.put(fixture(session='ff' * 32))
        self.tail.read.side_effect = None
        self.assertEqual(self.send(self.body())[0], 200)


if __name__ == '__main__':
    unittest.main()
