"""make_server startup-argument guard tests.

Test-only. Pins the ValueError for inconsistent tail-inspection configuration
(coglet_cli / operator_socket / live_export), the accepted combinations, the
live_url shape, loopback-only binding, and that a rejected allow_hosts alias
fails before any socket is bound. Servers are never served; every server that
was actually created is closed.
"""
import argparse
import re
import sys
import tempfile
import unittest
from contextlib import contextmanager
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from server import BASE, make_server

TOPOLOGY = BASE / 'fixtures/demo.json'
LIVE_URL = re.compile(r'^http://127\.0\.0\.1:\d+/#live=[A-Za-z0-9_-]{43}$')
GUARD = 'Tail inspection requires'


class MakeServerArgsTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        # LiveExport only stores the path at construction; the file need not exist.
        self.live = Path(self.temp.name) / 'console.json'
        # Tail would stat a real executable; the guard under test runs before/independent of it.
        patcher = patch('server.Tail')
        self.tail_cls = patcher.start()
        self.addCleanup(patcher.stop)

    @contextmanager
    def created(self, *args, **kwargs):
        server = make_server(TOPOLOGY, 0, *args, **kwargs)
        try:
            yield server
        finally:
            server.server_close()

    def assert_rejected(self, **kwargs):
        made = []
        try:
            with self.assertRaises(ValueError) as caught:
                made.append(make_server(TOPOLOGY, 0, **kwargs))
            self.assertIn(GUARD, str(caught.exception))
        finally:
            for server in made:  # defensive: a loosened guard must not leak sockets
                server.server_close()
        self.tail_cls.assert_not_called()

    # --- rejected combinations ---------------------------------------------------------------
    def test_cli_without_operator_socket_is_rejected(self):
        self.assert_rejected(live_export=self.live, coglet_cli='/startup/coglet')

    def test_operator_socket_without_cli_is_rejected(self):
        self.assert_rejected(operator_socket='/startup/operator.sock')
        self.assert_rejected(live_export=self.live, operator_socket='/startup/operator.sock')

    def test_cli_and_socket_without_live_export_is_rejected(self):
        # Would otherwise expose POST /tail with no capability token.
        self.assert_rejected(coglet_cli='/startup/coglet', operator_socket='/startup/operator.sock')

    # --- accepted combinations ---------------------------------------------------------------
    def test_no_live_no_tail_has_no_live_url(self):
        with self.created() as server:
            self.assertIsNone(server.live_url)
        self.tail_cls.assert_not_called()

    def test_live_only_has_capability_url_and_distinct_tokens(self):
        with self.created(live_export=self.live) as first, self.created(live_export=self.live) as second:
            self.assertRegex(first.live_url, LIVE_URL)
            self.assertRegex(second.live_url, LIVE_URL)
            self.assertIn(f':{first.server_port}/', first.live_url)
            self.assertNotEqual(first.live_url.split('=')[1], second.live_url.split('=')[1])
        self.tail_cls.assert_not_called()

    def test_live_cli_and_socket_together_are_accepted(self):
        with self.created(live_export=self.live, coglet_cli='/startup/coglet',
                          operator_socket='/startup/operator.sock') as server:
            self.assertRegex(server.live_url, LIVE_URL)
        self.tail_cls.assert_called_once_with('/startup/coglet', '/startup/operator.sock')

    # --- allow_hosts / binding ---------------------------------------------------------------
    def test_rejected_allow_host_alias_fails_before_a_server_exists(self):
        for alias in ('localhost:80', '0.0.0.0:80', '*'):
            for hosts in ((alias,), ('127.0.0.1:62259', alias)):
                with self.subTest(hosts=hosts):
                    made = []
                    try:
                        with self.assertRaises(argparse.ArgumentTypeError):
                            made.append(make_server(TOPOLOGY, 0, hosts))
                    finally:
                        for server in made:
                            server.server_close()
                    self.assertEqual(made, [])

    def test_valid_allow_host_aliases_are_accepted(self):
        with self.created(('127.0.0.1:62259', '[::1]:62259')) as server:
            self.assertIsNone(server.live_url)

    def test_binds_exactly_loopback_never_wildcard(self):
        with self.created() as plain, self.created(live_export=self.live) as live:
            for server in (plain, live):
                self.assertEqual(server.server_address[0], '127.0.0.1')
                self.assertNotEqual(server.server_address[0], '0.0.0.0')
                self.assertGreater(server.server_port, 0)


if __name__ == '__main__':
    unittest.main()
