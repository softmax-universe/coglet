"""Linux/Unix fixture tests; never touch a live policy or Work listener."""
import importlib.util
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest

SCRIPT = Path(__file__).with_name("bin") / "cogletd-wait-work-sock.py"
spec = importlib.util.spec_from_file_location("work_wait", SCRIPT)
assert spec is not None and spec.loader is not None
work_wait = importlib.util.module_from_spec(spec)
spec.loader.exec_module(work_wait)


class WorkWaitTests(unittest.TestCase):
    def setUp(self):
        # Short Unix pathname, still inside the caller's configured TMPDIR.
        self.temp = tempfile.TemporaryDirectory(prefix="ww-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.config = self.root / "hub.json"
        self.path = self.root / "work.sock"

    def policy(self, work=None):
        self.config.write_text(json.dumps({"work_adapter": work}))

    def configured(self):
        self.policy({"socket": str(self.path), "runtime_uid": os.getuid()})

    def listener(self):
        server = socket.socket(socket.AF_UNIX)
        self.addCleanup(server.close)
        server.bind(str(self.path))
        server.listen(1)
        return server

    def test_router_only_absent_or_null_needs_no_socket(self):
        for policy in ({}, {"work_adapter": None}):
            with self.subTest(policy=policy):
                self.config.write_text(json.dumps(policy))
                result = subprocess.run([sys.executable, str(SCRIPT), "--config", str(self.config)],
                                        capture_output=True, timeout=2)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertFalse(self.path.exists())

    def test_configured_missing_work_fails_bounded(self):
        self.configured()
        start = time.monotonic()
        with self.assertRaises(TimeoutError):
            work_wait.wait_for_work(self.config, timeout=0.05)
        self.assertLess(time.monotonic() - start, 1)

    def test_socket_ready_without_consuming_connection(self):
        self.configured()
        server = self.listener()
        work_wait.wait_for_work(self.config, timeout=0)
        server.settimeout(0.02)
        with self.assertRaises(TimeoutError):
            server.accept()

    def test_waits_for_configured_socket_not_legacy_path(self):
        self.configured()
        waiting = threading.Event()
        release = threading.Event()
        errors = []

        def wait():
            waiting.set()
            try:
                work_wait.wait_for_work(self.config, timeout=1)
            except Exception as error:
                errors.append(error)
            finally:
                release.set()

        thread = threading.Thread(target=wait)
        thread.start()
        self.addCleanup(thread.join, 2)
        self.assertTrue(waiting.wait(1))
        self.assertFalse(release.wait(0.05))
        self.listener()
        self.assertTrue(release.wait(1))
        thread.join()
        self.assertEqual(errors, [])

    def test_missing_or_malformed_policy_never_skips(self):
        with self.assertRaises(FileNotFoundError):
            work_wait.wait_for_work(self.config)
        for raw in ("{", "[]", "null", '{"work_adapter":null,"work_adapter":null}',
                    "x" * (work_wait.MAX_CONFIG_BYTES + 1)):
            with self.subTest(raw=raw[:40]):
                self.config.write_text(raw)
                with self.assertRaises(ValueError):
                    work_wait.wait_for_work(self.config)

    def test_invalid_work_configuration_never_skips(self):
        for work in (False, [], {}, {"socket": str(self.path)},
                     {"socket": "relative", "runtime_uid": os.getuid()},
                     {"socket": "/a/../b", "runtime_uid": os.getuid()},
                     {"socket": "/a/./b", "runtime_uid": os.getuid()},
                     {"socket": "/a\x00b", "runtime_uid": os.getuid()},
                     {"socket": str(self.path), "runtime_uid": True},
                     {"socket": str(self.path), "runtime_uid": -1}):
            with self.subTest(work=work):
                self.policy(work)
                with self.assertRaises(ValueError):
                    work_wait.wait_for_work(self.config)

    def test_regular_file_and_symlink_do_not_satisfy_work(self):
        self.configured()
        self.path.touch()
        with self.assertRaises(ValueError):
            work_wait.wait_for_work(self.config)
        self.path.unlink()
        other = self.root / "other.sock"
        server = socket.socket(socket.AF_UNIX)
        self.addCleanup(server.close)
        server.bind(str(other))
        self.path.symlink_to(other)
        with self.assertRaises(ValueError):
            work_wait.wait_for_work(self.config)

    def test_wrong_owner_does_not_satisfy_work(self):
        self.listener()
        self.policy({"socket": str(self.path), "runtime_uid": os.getuid() + 1})
        with self.assertRaises(ValueError):
            work_wait.wait_for_work(self.config)

    def test_cli_refusal_does_not_disclose_policy(self):
        self.config.write_text('{"private":"SENTINEL-DO-NOT-PRINT",')
        result = subprocess.run([sys.executable, str(SCRIPT), "--config", str(self.config)],
                                capture_output=True, timeout=2)
        self.assertEqual(result.returncode, 1)
        self.assertIn(b"pre-start refused", result.stderr)
        self.assertNotIn(b"SENTINEL", result.stderr + result.stdout)


if __name__ == "__main__":
    unittest.main()
