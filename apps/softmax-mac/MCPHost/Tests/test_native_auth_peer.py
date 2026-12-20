#!/usr/bin/env python3
"""Portable tests of the C proof peer itself, NOT adapter/auth qualification.

All socket responses here are explicitly test-fixture bytes. Native production
qualification requires native_host_auth.py with an actual Apple-signed process.
"""
import concurrent.futures
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
import select
import unittest


class NativeAuthPeerFixtureTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.scratch = tempfile.TemporaryDirectory(prefix="peer-fixture-")
        cls.root = Path(cls.scratch.name)
        cls.peer = cls.root / "peer"
        subprocess.run([os.environ.get("CC", "cc"), "-std=c11", "-Wall", "-Wextra", "-Werror",
                        "-DMCP_AUTH_PEER_TEST_HOOKS",
                        str(Path(__file__).with_name("native_auth_peer.c")), "-o", str(cls.peer)],
                       check=True, capture_output=True, timeout=30)
        cls.token = cls.root / "token"
        cls.token.write_bytes(bytes(range(32)))
        cls.token.chmod(0o600)

    @classmethod
    def tearDownClass(cls):
        cls.scratch.cleanup()

    def exchange(self, mode, response, expected_count):
        with tempfile.TemporaryDirectory(prefix="s-", dir=self.root) as directory:
            path = str(Path(directory) / "s")
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.bind(path)
                listener.listen(1)
                listener.settimeout(4)

                def serve():
                    with listener.accept()[0] as connection:
                        connection.settimeout(4)
                        data = b""
                        if response is None:
                            # Half-close only the response direction. The peer
                            # sends its entire bearer before observing EOF and
                            # closing; drain ALL bytes, not an expected prefix.
                            connection.shutdown(socket.SHUT_WR)
                            while True:
                                part = connection.recv(64)
                                if not part:
                                    return data
                                data += part
                                if len(data) > 64:
                                    raise AssertionError("peer sent oversized test bearer")
                        while len(data) < expected_count:
                            part = connection.recv(expected_count - len(data))
                            if not part:
                                raise AssertionError("peer sent incomplete test bearer")
                            data += part
                        connection.sendall(response)
                        return data

                with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
                    server = pool.submit(serve)
                    result = subprocess.run([str(self.peer), path, str(self.token), mode],
                                            capture_output=True, timeout=6)
                    received = server.result(timeout=5)
                self.assertEqual(result.stderr, b"")
                return result, received

    def test_bound_before_listen_retries_then_reads_complete_frame(self):
        frame = struct.pack(">I", 5) + b"hello"
        with tempfile.TemporaryDirectory(prefix="race-", dir=self.root) as directory:
            path = str(Path(directory) / "s")
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.bind(path)  # Deliberately do NOT listen until refusal is observed.
                listener.settimeout(4)
                peer = subprocess.Popen([str(self.peer), path, str(self.token), "correct"],
                                        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                        env={**os.environ, "MCP_AUTH_TEST_RETRY_SIGNAL": "1"})
                try:
                    if peer.stderr is None:
                        raise AssertionError("fixture stderr pipe was not created")
                    ready = select.select([peer.stderr], [], [], 3)[0]
                    self.assertTrue(ready, "peer never observed bind-before-listen refusal")
                    self.assertEqual(peer.stderr.readline(), b"connect-refused\n")
                    listener.listen(1)
                    with listener.accept()[0] as connection:
                        connection.settimeout(4)
                        received = b""
                        while len(received) < 32:
                            data = connection.recv(32 - len(received))
                            self.assertTrue(data)
                            received += data
                        connection.sendall(frame)
                    output, diagnostics = peer.communicate(timeout=4)
                    self.assertEqual(peer.returncode, 0)
                    self.assertEqual(output, frame)
                    self.assertTrue(all(line == b"connect-refused" for line in diagnostics.splitlines()))
                    self.assertEqual(received, self.token.read_bytes())
                finally:
                    if peer.poll() is None:
                        peer.kill()
                    peer.communicate(timeout=4)

    def test_negative_modes_send_exact_expected_bearer_and_observe_eof(self):
        for mode, count in (("wrong", 32), ("partial", 31), ("missing", 0)):
            with self.subTest(mode=mode):
                result, received = self.exchange(mode, None, count)
                self.assertEqual(result.returncode, 0)
                self.assertEqual(result.stdout, b"")
                expected = self.token.read_bytes()[:count]
                if mode == "wrong":
                    expected = bytes([expected[0] ^ 0xff]) + expected[1:]
                self.assertEqual(received, expected)

    def test_retained_descriptor_sends_exact_bearer_and_reads_fixture_frame(self):
        # This unauthenticated listener intentionally accepts the retained
        # endpoint. Native signed helper tests must reject the same peer mode.
        frame = struct.pack(">I", 5) + b"hello"
        result, received = self.exchange("retained", frame, 32)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stdout, frame)
        self.assertEqual(received, self.token.read_bytes())

    def test_retained_descriptor_can_observe_actual_refusal(self):
        result, received = self.exchange("retained", None, 32)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(received, self.token.read_bytes())

    def test_partial_frame_is_failure_not_refusal(self):
        result, _ = self.exchange("correct", b"\x00\x00", 32)
        self.assertEqual(result.returncode, 3)
        self.assertEqual(result.stdout, b"")

    def test_oversized_frame_is_failure_not_refusal(self):
        result, _ = self.exchange("correct", struct.pack(">I", 1048577), 32)
        self.assertEqual(result.returncode, 4)
        self.assertEqual(result.stdout, b"")

    def test_connect_failure_is_not_authentication_refusal(self):
        result = subprocess.run([str(self.peer), str(self.root / "absent"), str(self.token), "correct"],
                                capture_output=True, timeout=4)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")


if __name__ == "__main__":
    unittest.main()
