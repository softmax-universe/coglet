"""Exercise the helper's production watchdog in a subprocess with stalled auth."""

import os
from pathlib import Path
import select
import socket
import subprocess
import sys
import tempfile
import time
import unittest


class ParentWatchdogTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        build = tempfile.TemporaryDirectory()
        cls.addClassCleanup(build.cleanup)
        cls.fixture = Path(build.name) / "parent-watchdog"
        tests = Path(__file__).resolve().parent
        platform = tests.parent / "Sources/MCPHostPlatform"
        subprocess.run([
            "cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread",
            "-D_POSIX_C_SOURCE=200809L" if os.uname().sysname != "Darwin" else "-D_DARWIN_C_SOURCE",
            "-I", platform / "include", platform / "ParentWatchdog.c",
            tests / "Fixtures/native_parent_watchdog.c", "-o", cls.fixture,
        ], check=True, timeout=30)

    def marker(self, child, expected):
        ready, _, _ = select.select([child.stdout], [], [], 2)
        self.assertTrue(ready, f"fixture did not reach {expected!r}")
        self.assertEqual(os.read(child.stdout.fileno(), 1), expected)

    def check_stalled_process(self, mode, *, buffered=False):
        owner, helper = socket.socketpair()
        with owner, helper, subprocess.Popen(
            [self.fixture, mode], stdin=helper, stdout=subprocess.PIPE,
        ) as child:
            helper.close()
            try:
                self.marker(child, b"S")
                if buffered or mode != "startup":
                    owner.sendall(b"F")
                if mode != "startup":
                    self.marker(child, b"A")
                began = time.monotonic()
                if mode == "startup":
                    owner.close()
                elif mode == "unexpected":
                    owner.sendall(b"X")
                self.assertEqual(child.wait(timeout=2), 1)
                self.assertGreaterEqual(time.monotonic() - began, 0.45 if mode == "expiry" else 0.15)
            finally:
                if child.poll() is None:
                    child.kill()

    def test_parent_eof_during_stalled_startup(self):
        self.check_stalled_process("startup")

    def test_killed_writer_during_stalled_startup(self):
        owner, helper = socket.socketpair()
        with owner, helper, subprocess.Popen(
            [sys.executable, "-c", "import signal; signal.pause()"],
            stdin=owner,
        ) as writer, subprocess.Popen(
            [self.fixture, "startup"], stdin=helper, stdout=subprocess.PIPE,
        ) as child:
            owner.close()
            helper.close()
            try:
                self.marker(child, b"S")
                self.assertIsNone(child.poll())
                writer.kill()
                writer.wait(timeout=2)
                self.assertEqual(child.wait(timeout=2), 1)
            finally:
                if writer.poll() is None:
                    writer.kill()
                if child.poll() is None:
                    child.kill()

    def test_parent_eof_with_unread_launch_bytes(self):
        self.check_stalled_process("startup", buffered=True)

    def test_absolute_expiry_during_stalled_peer_auth(self):
        self.check_stalled_process("expiry")

    def test_extra_bytes_after_launch_revoke_custody(self):
        self.check_stalled_process("unexpected")


if __name__ == "__main__":
    unittest.main()
