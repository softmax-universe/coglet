"""Real Linux sockets/UIDs/processes; no broker enrollment or vendor calls."""
import importlib.util
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
import threading
import time
import unittest

spec = importlib.util.spec_from_file_location("bridge", Path(__file__).with_name("realtime_broker_bridge.py"))
assert spec is not None and spec.loader is not None
bridge = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bridge)


@unittest.skipUnless(hasattr(socket, "SO_PEERCRED"), "Linux peer credentials required")
class BridgeTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.broker = self.root / "broker"
        self.marker = self.root / "called"
        self.home = self.root / "home"
        (self.home / ".config" / "token-broker" / "sessions").mkdir(mode=0o700, parents=True)
        previous_home = os.environ.get("HOME")
        os.environ["HOME"] = str(self.home)
        def restore_home():
            if previous_home is None:
                os.environ.pop("HOME", None)
            else:
                os.environ["HOME"] = previous_home
        self.addCleanup(restore_home)

    def executable(self, body):
        self.broker.write_text("#!/usr/bin/python3\n" + body)
        self.broker.chmod(0o700)
        return str(self.broker)

    def provider(self):
        return self.executable(
            "import fcntl,os,pathlib,sys\n"
            "assert sys.argv[1] == 'exec'\n"
            "assert sys.argv[2] == '--scope'\n"
            "assert sys.argv[3] in ('openai.inference','gemini.inference')\n"
            "assert 'OPENAI_API_KEY' not in os.environ\n"
            "assert 'GEMINI_API_KEY' not in os.environ\n"
            "sess = pathlib.Path(os.environ['HOME']) / '.config' / 'token-broker' / 'sessions' / 'canary'\n"
            "fd = os.open(sess, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)\n"
            "with os.fdopen(fd, 'r+') as stream:\n"
            "    fcntl.flock(stream, fcntl.LOCK_EX)\n"
            f"open({str(self.marker)!r},'w').write(sys.argv[3])\n"
            "os.environ[sys.argv[-1]]='fixture-only-canary'\n"
            "os.execv(sys.argv[7],sys.argv[7:])\n"
        )

    def argv(self, scope="openai.inference"):
        return ["exec", "--scope", scope, "--reason", bridge.REASON, "--",
                "/usr/bin/python3", "-I", "-c", bridge.READ_ENV, bridge.BINDINGS[scope]]

    def exchange(self, argv, allowed_uid=None, server_uid=None, payload=None):
        path = str(self.root / "access.sock")
        Path(path).unlink(missing_ok=True)
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
            listener.bind(path)
            listener.listen(1)
            errors = []
            def run():
                connection, _ = listener.accept()
                try:
                    if payload is None:
                        bridge.handle(connection, os.getuid() if allowed_uid is None else allowed_uid,
                                      str(self.broker), timeout=0.3)
                    else:
                        with connection:
                            connection.recv(1)
                            connection.sendall(payload)
                except OSError:
                    pass  # Expected rejected peer closes without reading.
                except Exception as error:
                    errors.append(type(error).__name__)
            thread = threading.Thread(target=run)
            thread.start()
            try:
                result = bridge.client(argv, path, os.getuid() if server_uid is None else server_uid)
            except (ConnectionResetError, BrokenPipeError):
                result = b""
            finally:
                thread.join(2)
            self.assertFalse(thread.is_alive())
            self.assertEqual(errors, [])
            return result

    def test_exact_rust_arguments_both_scopes_and_no_cache(self):
        self.provider()
        for scope in bridge.BINDINGS:
            with self.subTest(scope=scope):
                self.assertEqual(bridge.acquire(str(self.broker), scope), b"fixture-only-canary")
                self.assertEqual(self.marker.read_text(), scope)
                self.marker.unlink()
        self.assertEqual(self.exchange(self.argv()), b"fixture-only-canary")

    def test_no_inherited_provider_keys(self):
        from unittest.mock import patch
        self.provider()
        with patch.dict(os.environ, {"OPENAI_API_KEY": "do-not-reuse", "GEMINI_API_KEY": "do-not-reuse"}):
            self.assertEqual(bridge.acquire(str(self.broker), "openai.inference"), b"fixture-only-canary")

    def test_foreign_client_uid_never_vends(self):
        self.provider()
        self.assertEqual(self.exchange(self.argv(), allowed_uid=os.getuid()+1), b"")
        self.assertFalse(self.marker.exists())

    def test_foreign_server_uid_never_receives_request(self):
        self.provider()
        self.assertEqual(self.exchange(self.argv(), server_uid=os.getuid()+1), b"")
        self.assertFalse(self.marker.exists())

    def test_unknown_scope_and_arbitrary_argv_refused_without_connect(self):
        self.provider()
        self.assertEqual(bridge.acquire(str(self.broker), "user/github"), b"")
        for argv in [[], ["exec", "--scope", "user/github"], self.argv()+["extra"],
                     self.argv()[:-1]+["GH_TOKEN"]]:
            self.assertEqual(bridge.client(argv, "/no/such/socket", os.getuid()), b"")
        self.assertFalse(self.marker.exists())

    def test_output_failure_empty_invalid_and_overflow(self):
        for body in ["import sys; sys.exit(1)", "pass", "print('bad newline')",
                     "import sys; sys.stdout.buffer.write(b'\\xff')",
                     "import sys; sys.stdout.write('A'*16385)"]:
            with self.subTest(body=body):
                self.executable(body)
                self.assertEqual(bridge.acquire(str(self.broker), "openai.inference", timeout=.3), b"")

    def test_child_and_descendant_holding_pipe_are_bounded(self):
        self.executable("import os,time\nif os.fork() == 0: time.sleep(30)\nelse: os._exit(0)\n")
        start = time.monotonic()
        self.assertEqual(bridge.acquire(str(self.broker), "openai.inference", timeout=.15), b"")
        self.assertLess(time.monotonic()-start, 1)

    def test_eof_before_process_exit_is_bounded_and_reaped(self):
        self.executable("import os,time\nos.close(1)\ntime.sleep(30)\n")
        start = time.monotonic()
        self.assertEqual(bridge.acquire(str(self.broker), "openai.inference", timeout=.15), b"")
        self.assertLess(time.monotonic()-start, 1)

    def test_client_rejects_invalid_and_oversized_server_response(self):
        for payload in [b"", b"not a key", b"A"*16385]:
            with self.subTest(payload_length=len(payload)):
                self.assertEqual(self.exchange(self.argv(), payload=payload), b"")

    def test_raw_request_rejects_extra_bytes_before_broker(self):
        self.provider()
        for payload in [b"X", b"OO", b"Omore", b""]:
            left, right = socket.socketpair()
            right.sendall(payload)
            right.shutdown(socket.SHUT_WR)
            bridge.handle(left, os.getuid(), str(self.broker), timeout=.1)
            right.close()
            self.assertFalse(self.marker.exists())

    def test_service_refuses_non_socket_activation(self):
        result = subprocess.run(["/usr/bin/python3", str(Path(__file__).with_name("realtime_broker_bridge.py")), "serve",
                                 "--peer-uid", str(os.getuid()), "--broker", str(self.broker)],
                                capture_output=True, timeout=2,
                                env={"PATH": "/usr/bin:/bin"})
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(result.stderr, b"")

    def request(self, deadline):
        return b"O" + struct.pack("!Q", int(deadline * 1_000_000_000))

    def test_disconnected_before_accept_never_vends(self):
        self.provider()
        left, right = socket.socketpair()
        right.sendall(self.request(time.monotonic()+1))
        right.close()
        bridge.handle(left, os.getuid(), str(self.broker))
        self.assertFalse(self.marker.exists())

    def test_expired_queued_request_never_vends(self):
        self.provider()
        left, right = socket.socketpair()
        with right:
            right.sendall(self.request(time.monotonic()-.1))
            bridge.handle(left, os.getuid(), str(self.broker))
        self.assertFalse(self.marker.exists())

    def test_disconnect_during_acquisition_kills_and_reaps(self):
        self.executable(f"import os,time\nopen({str(self.marker)!r},'w').write(str(os.getpid()))\ntime.sleep(30)\n")
        left, right = socket.socketpair()
        right.sendall(self.request(time.monotonic()+5))
        errors = []
        def run():
            try:
                bridge.handle(left, os.getuid(), str(self.broker))
            except Exception as error:
                errors.append(type(error).__name__)
        thread = threading.Thread(target=run)
        thread.start()
        deadline = time.monotonic()+2
        while not self.marker.exists() and time.monotonic()<deadline:
            time.sleep(.002)
        self.assertTrue(self.marker.exists())
        # Wait for complete fixture PID publication before reading it.
        while not self.marker.read_text() and time.monotonic()<deadline:
            time.sleep(.002)
        pid = int(self.marker.read_text())
        right.close()
        thread.join(1)
        self.assertFalse(thread.is_alive())
        self.assertEqual(errors, [])
        with self.assertRaises(ProcessLookupError):
            os.kill(pid, 0)

    def test_request_absolute_deadline_bounds_acquisition(self):
        self.executable("import time; time.sleep(30)")
        left, right = socket.socketpair()
        with right:
            right.sendall(self.request(time.monotonic()+.1))
            start = time.monotonic()
            bridge.handle(left, os.getuid(), str(self.broker))
            self.assertLess(time.monotonic()-start, .5)
            self.assertEqual(right.recv(1), b"")

    def test_inherited_listener_credentials_belong_to_creator(self):
        # Models PID1 binding then an ubuntu service accepting fd3. SO_PEERCRED
        # must identify the listener creator, never the accepting child's PID.
        path = str(self.root / "inherited.sock")
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
            listener.bind(path)
            listener.listen(1)
            creator = os.getpid()
            child = os.fork()
            if child == 0:
                try:
                    if os.getuid() == 0:
                        os.setgid(65534)
                        os.setuid(65534)
                    connection, _ = listener.accept()
                    with connection:
                        connection.sendall(struct.pack("!Q", os.getuid()))
                    os._exit(0)
                except BaseException:
                    os._exit(1)
            try:
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
                    connection.settimeout(1)
                    connection.connect(path)
                    pid, uid, _ = struct.unpack("3i", connection.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
                    self.assertEqual(pid, creator)
                    self.assertNotEqual(pid, child)
                    self.assertEqual(uid, os.getuid())
                    acceptor_uid = struct.unpack("!Q", connection.recv(8))[0]
                    self.assertEqual(acceptor_uid, 65534 if os.getuid() == 0 else os.getuid())
            finally:
                _, status = os.waitpid(child, 0)
            self.assertEqual(os.waitstatus_to_exitcode(status), 0)

    @unittest.skipIf(os.getuid() == 0, "root bypasses directory mode bits")
    def test_readonly_home_fails_without_writable_sessions_dir(self):
        self.provider()
        sessions = self.home / ".config" / "token-broker" / "sessions"
        sessions.chmod(0o500)
        self.addCleanup(lambda: sessions.chmod(0o700))
        self.assertEqual(self.exchange(self.argv("openai.inference")), b"")
        sessions.chmod(0o700)
        self.assertEqual(self.exchange(self.argv("openai.inference")), b"fixture-only-canary")


class UnitHardeningTests(unittest.TestCase):
    def test_service_keeps_protect_home_readonly_with_narrow_sessions_rw(self):
        unit = (
            Path(__file__).resolve().parents[1]
            / "deploy"
            / "realtime-broker"
            / "coglet-realtime-broker.service"
        ).read_text(encoding="utf-8")
        lines = {line.strip() for line in unit.splitlines() if line.strip() and not line.strip().startswith("#")}
        self.assertIn("ProtectSystem=strict", lines)
        self.assertIn("ProtectHome=read-only", lines)
        self.assertIn("ReadWritePaths=/home/ubuntu/.config/token-broker/sessions", lines)
        for line in lines:
            if line.startswith("ReadWritePaths="):
                self.assertEqual(line, "ReadWritePaths=/home/ubuntu/.config/token-broker/sessions")


if __name__ == "__main__":
    unittest.main()
