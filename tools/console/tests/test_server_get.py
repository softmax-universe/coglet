"""GET hardening tests for server.py: Host allowlist, /live capability, /topology errors, headers.

Test-only; uses ephemeral ports, raw sockets where urllib would normalise headers,
and always tears down its server/thread.
"""
import json
import socket
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from schema import MAX_BYTES, parse
from server import BASE, make_server

H = 'aa' * 32
D = 'bb' * 32
C = 'coglet:' + 'cc' * 32

SECURITY_HEADERS = {
    'x-content-type-options': 'nosniff',
    'cache-control': 'no-store',
    'referrer-policy': 'no-referrer',
}


def demo_bytes():
    return (BASE / 'fixtures/demo.json').read_bytes()


def live_fixture():
    return {'version': 1, 'published_at': int(time.time()), 'session': 'ee' * 32, 'hub': H,
            'targets': [{'coglet': C, 'device': D, 'connected': True,
                         'status': {'state': 'running', 'step': '1'}, 'events': []}],
            'presence': None}


def raw_get(port, path, headers, host_default=None):
    """Send a GET with exactly the given header lines (list of (name, value)); return (status, headers, body)."""
    lines = [f'GET {path} HTTP/1.1']
    lines += [f'{name}: {value}' for name, value in headers]
    request = ('\r\n'.join(lines) + '\r\n\r\n').encode()
    with socket.create_connection(('127.0.0.1', port), timeout=5) as sock:
        sock.sendall(request)
        chunks = []
        while True:
            data = sock.recv(65536)
            if not data:
                break
            chunks.append(data)
    response = b''.join(chunks)
    head, _, body = response.partition(b'\r\n\r\n')
    status_line, *header_lines = head.decode('iso-8859-1').split('\r\n')
    parsed = {}
    for line in header_lines:
        name, _, value = line.partition(':')
        parsed[name.strip().lower()] = value.strip()
    return int(status_line.split()[1]), parsed, body


class ServerCase(unittest.TestCase):
    live = False

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='console-get-')
        root = Path(self.temp.name)
        self.source = root / 'topology.json'
        self.source.write_bytes(demo_bytes())
        self.export = root / 'console.json'
        self.export.write_text(json.dumps(live_fixture()))
        self.export.chmod(0o600)
        kwargs = {'live_export': self.export} if self.live else {}
        self.server = make_server(self.source, 0, **kwargs)
        self.thread = threading.Thread(target=self.server.serve_forever)
        self.thread.start()
        self.port = self.server.server_port
        self.host = f'127.0.0.1:{self.port}'
        self.token = self.server.live_url.split('#live=')[1] if self.live else None

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join()
        self.temp.cleanup()

    def get(self, path, headers=None, host=True):
        sent = [('Host', self.host)] if host is True else []
        if isinstance(host, str):
            sent = [('Host', host)]
        sent += headers or []
        sent.append(('Connection', 'close'))
        return raw_get(self.port, path, sent)

    def assert_hardened(self, headers):
        for name, value in SECURITY_HEADERS.items():
            self.assertEqual(headers.get(name), value, name)
        csp = headers.get('content-security-policy', '')
        for directive in ("default-src 'self'", "object-src 'none'", "base-uri 'none'", "frame-ancestors 'none'"):
            self.assertIn(directive, csp)
        self.assertIn('charset=utf-8', headers.get('content-type', ''))


class HostAllowlistTests(ServerCase):
    def test_missing_host_rejected(self):
        status, headers, body = self.get('/topology', host=False)
        self.assertEqual(status, 403)
        self.assertEqual(body, b'Loopback Host required')
        self.assert_hardened(headers)

    def test_duplicate_host_rejected_even_if_both_allowed(self):
        status, headers, _ = self.get('/topology', headers=[('Host', self.host)])
        self.assertEqual(status, 403)
        self.assert_hardened(headers)
        status, _, _ = self.get('/topology', host=self.host, headers=[('Host', f'localhost:{self.port}')])
        self.assertEqual(status, 403)

    def test_non_loopback_and_malformed_hosts_rejected(self):
        for host in ['evil.example', f'evil.example:{self.port}', f'127.0.0.1:{self.port + 1}', '127.0.0.1',
                     f'0.0.0.0:{self.port}', f'[::1]:{self.port}', f'LOCALHOST:{self.port}',
                     f'127.0.0.1:{self.port}.evil.example', f'user@127.0.0.1:{self.port}', '']:
            with self.subTest(host=host):
                status, headers, body = self.get('/topology', host=host)
                self.assertEqual(status, 403)
                self.assertEqual(body, b'Loopback Host required')
                self.assert_hardened(headers)

    def test_host_checked_before_every_path(self):
        for path in ['/', '/app.js', '/topology', '/live', '/nonexistent']:
            with self.subTest(path=path):
                self.assertEqual(self.get(path, host='evil.example')[0], 403)

    def test_default_loopback_hosts_accepted(self):
        for host in [self.host, f'localhost:{self.port}']:
            with self.subTest(host=host):
                self.assertEqual(self.get('/topology', host=host)[0], 200)


class LiveDisabledTests(ServerCase):
    def test_live_404_when_disabled_even_with_bearer(self):
        self.assertIsNone(self.server.live_url)
        for auth in [[], [('Authorization', 'Bearer anything')]]:
            with self.subTest(auth=auth):
                status, headers, body = self.get('/live', headers=auth)
                self.assertEqual(status, 404)
                self.assertEqual(body, b'Live mode disabled')
                self.assert_hardened(headers)


class LiveCapabilityTests(ServerCase):
    live = True

    def test_missing_wrong_and_duplicate_authorization_rejected(self):
        good = 'Bearer ' + self.token
        cases = {
            'missing': [],
            'wrong': [('Authorization', 'Bearer wrong')],
            'bare token without scheme': [('Authorization', self.token)],
            'lowercase scheme': [('Authorization', 'bearer ' + self.token)],
            'trailing junk': [('Authorization', good + 'x')],
            'truncated': [('Authorization', good[:-1])],
            'empty': [('Authorization', '')],
            'duplicate good': [('Authorization', good), ('Authorization', good)],
            'good then wrong': [('Authorization', good), ('Authorization', 'Bearer wrong')],
            'wrong then good': [('Authorization', 'Bearer wrong'), ('Authorization', good)],
        }
        for name, headers in cases.items():
            with self.subTest(case=name):
                status, resp, body = self.get('/live', headers=headers)
                self.assertEqual(status, 403)
                self.assertEqual(body, b'Live capability required')
                self.assert_hardened(resp)

    def test_token_in_query_string_is_not_a_capability(self):
        status, _, _ = self.get('/live?live=' + self.token)
        self.assertEqual(status, 404)  # exact-path routing: query never reaches /live
        status, _, _ = self.get('/live#live=' + self.token)
        self.assertEqual(status, 404)  # fragment is not stripped server-side either

    def test_valid_bearer_returns_snapshot_with_hardened_headers(self):
        status, headers, body = self.get('/live', headers=[('Authorization', 'Bearer ' + self.token)])
        self.assertEqual(status, 200)
        self.assertEqual(headers['content-type'], 'application/json; charset=utf-8')
        self.assert_hardened(headers)
        snapshot = json.loads(body)
        self.assertIs(snapshot['tail_enabled'], False)
        self.assertEqual(snapshot['hub'], H)

    def test_host_checked_before_capability(self):
        status, _, body = self.get('/live', host='evil.example', headers=[('Authorization', 'Bearer ' + self.token)])
        self.assertEqual(status, 403)
        self.assertEqual(body, b'Loopback Host required')

    def test_stale_export_is_503_not_leaky(self):
        stale = live_fixture()
        stale['published_at'] -= 60
        self.export.write_text(json.dumps(stale))
        status, headers, body = self.get('/live', headers=[('Authorization', 'Bearer ' + self.token)])
        self.assertEqual(status, 503)
        self.assertEqual(json.loads(body), {'error': 'Live export unavailable, invalid or stale'})
        self.assertNotIn(self.temp.name.encode(), body)
        self.assert_hardened(headers)

    def test_malformed_target_record_is_503_then_valid_export_recovers(self):
        auth = [('Authorization', 'Bearer ' + self.token)]
        for bad in (None, 1, 'x', []):
            with self.subTest(target=bad):
                malformed = live_fixture()
                malformed['targets'] = [bad]
                self.export.write_text(json.dumps(malformed))
                status, headers, body = self.get('/live', headers=auth)
                self.assertEqual(status, 503)
                self.assertEqual(json.loads(body), {'error': 'Live export unavailable, invalid or stale'})
                self.assertEqual(headers['content-length'], str(len(body)))
                self.assert_hardened(headers)
                self.export.write_text(json.dumps(live_fixture()))
                status, _, body = self.get('/live', headers=auth)
                self.assertEqual(status, 200)
                self.assertEqual(json.loads(body)['hub'], H)

    def test_compare_digest_used_for_capability(self):
        import server as server_module
        calls = []
        real = server_module.secrets.compare_digest

        def spy(a, b):
            calls.append((a, b))
            return real(a, b)
        server_module.secrets.compare_digest = spy
        try:
            self.get('/live', headers=[('Authorization', 'Bearer wrong')])
            self.get('/live', headers=[('Authorization', 'Bearer ' + self.token)])
        finally:
            server_module.secrets.compare_digest = real
        self.assertEqual(calls, [('Bearer wrong', 'Bearer ' + self.token),
                                 ('Bearer ' + self.token, 'Bearer ' + self.token)])


class TopologyTests(ServerCase):
    def test_invalid_document_is_422_without_absolute_path(self):
        self.source.write_text('{}')
        status, headers, body = self.get('/topology')
        self.assertEqual(status, 422)
        self.assertEqual(headers['content-type'], 'application/json; charset=utf-8')
        self.assertIn('error', json.loads(body))
        self.assertNotIn(self.temp.name.encode(), body)
        self.assert_hardened(headers)

    def test_unreadable_or_missing_source_is_422_without_path_leak(self):
        self.source.unlink()
        status, headers, body = self.get('/topology')
        self.assertEqual(status, 422)
        self.assertEqual(json.loads(body), {'error': 'source unavailable or unreadable'})
        self.assertNotIn(self.temp.name.encode(), body)
        self.assertNotIn(b'topology.json', body)
        self.assert_hardened(headers)

    def test_directory_source_is_422_without_path_leak(self):
        self.source.unlink()
        self.source.mkdir()
        status, _, body = self.get('/topology')
        self.assertEqual(status, 422)
        self.assertEqual(json.loads(body), {'error': 'source unavailable or unreadable'})
        self.assertNotIn(self.temp.name.encode(), body)

    def test_not_json_and_bad_utf8_are_422(self):
        for raw in [b'not json', b'\xff\xfe\x00', b'']:
            with self.subTest(raw=raw):
                self.source.write_bytes(raw)
                status, _, body = self.get('/topology')
                self.assertEqual(status, 422)
                self.assertNotIn(self.temp.name.encode(), body)

    def test_max_bytes_plus_one_refused_and_exact_bound_not_truncated(self):
        base = json.loads(demo_bytes())
        compact = json.dumps(base, separators=(',', ':')).encode()
        # Pad with trailing whitespace: valid JSON up to the bound, refused one byte over.
        at_limit = compact + b' ' * (MAX_BYTES - len(compact))
        self.assertEqual(len(at_limit), MAX_BYTES)
        parse(at_limit)
        self.source.write_bytes(at_limit)
        status, headers, body = self.get('/topology')
        self.assertEqual(status, 200)
        self.assertEqual(body, at_limit)
        self.assert_hardened(headers)

        over = at_limit + b' '
        self.assertEqual(len(over), MAX_BYTES + 1)
        self.source.write_bytes(over)
        status, headers, body = self.get('/topology')
        self.assertEqual(status, 422)
        self.assertIn('error', json.loads(body))
        self.assertNotIn(self.temp.name.encode(), body)
        self.assert_hardened(headers)

        # Far larger files are refused too (read is bounded, result is the same refusal).
        self.source.write_bytes(over + b' ' * 4096)
        self.assertEqual(self.get('/topology')[0], 422)

    def test_valid_source_served_byte_for_byte(self):
        # Non-canonical formatting must survive: no re-serialisation.
        document = json.loads(demo_bytes())
        raw = b'\n\t' + json.dumps(document, indent=7, ensure_ascii=False).encode() + b'\n\n'
        parse(raw)
        self.source.write_bytes(raw)
        status, headers, body = self.get('/topology')
        self.assertEqual(status, 200)
        self.assertEqual(body, raw)
        self.assertEqual(headers['content-length'], str(len(raw)))
        self.assertEqual(headers['content-type'], 'application/json; charset=utf-8')
        self.assert_hardened(headers)


class EveryResponseHeaderTests(ServerCase):
    live = True

    def test_nosniff_nostore_csp_referrer_on_every_get_response(self):
        auth = [('Authorization', 'Bearer ' + self.token)]
        cases = [
            ('/', [], 200), ('/app.js', [], 200), ('/model.js', [], 200), ('/style.css', [], 200),
            ('/topology', [], 200), ('/live', auth, 200), ('/live', [], 403),
            ('/missing', [], 404), ('/schema.py', [], 404), ('/../server.py', [], 404),
            ('/topology?x=1', [], 404),
        ]
        for path, headers, expected in cases:
            with self.subTest(path=path, expected=expected):
                status, resp, body = self.get(path, headers=headers)
                self.assertEqual(status, expected)
                self.assert_hardened(resp)
                self.assertEqual(resp['content-length'], str(len(body)))
        status, resp, _ = self.get('/', host='evil.example')
        self.assertEqual(status, 403)
        self.assert_hardened(resp)
        status, resp, _ = self.get('/', host=False)
        self.assertEqual(status, 403)
        self.assert_hardened(resp)

    def test_asset_mime_types(self):
        expected = {'/': 'text/html', '/app.js': 'text/javascript', '/model.js': 'text/javascript',
                    '/style.css': 'text/css', '/topology': 'application/json'}
        for path, mime in expected.items():
            with self.subTest(path=path):
                self.assertEqual(self.get(path)[1]['content-type'], mime + '; charset=utf-8')


if __name__ == '__main__':
    unittest.main()
