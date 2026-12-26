#!/usr/bin/env python3
"""Unit controls for the foundation evidence parser, not runtime proof."""
import asyncio
import contextlib
import io
import os
import json
import signal
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock
import check_private_foundation as checker
from check_private_foundation import inventory, run_logged, validate_run


class FoundationInventoryTests(unittest.TestCase):
    def test_inventory_requires_nonzero_unique_named_cases(self):
        self.assertEqual(inventory("a: test\nb: test\n", {"a"}), {"a", "b"})
        for text in ["", "a: test\na: test\n", "b: test\n"]:
            with self.subTest(text=text), self.assertRaises(ValueError):
                inventory(text, {"a"})

    def test_subprocess_telemetry_cannot_corrupt_or_supply_outcomes(self):
        good = "test a ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.1s\n"
        telemetry = 'direct telemetry without newline test fake ... ok'
        with tempfile.TemporaryDirectory() as root, contextlib.redirect_stdout(io.StringIO()):
            root = Path(root)
            command = [sys.executable, "-c", "import os,sys; os.write(2,sys.argv[1].encode()); os.write(1,sys.argv[2].encode())", telemetry, good]
            output = run_logged("capture", command, cwd=root, env=dict(os.environ), evidence=root)
            self.assertEqual(output, good)
            self.assertEqual((root / "capture.log").read_text(), good)
            self.assertEqual((root / "capture.stderr.log").read_text(), telemetry)
            validate_run(output, {"a"})
            # A fabricated/missing outcome on stderr never supplies proof.
            command[-2:] = [good, ""]
            output = run_logged("stderr-only", command, cwd=root, env=dict(os.environ), evidence=root)
            with self.assertRaises(ValueError):
                validate_run(output, {"a"})

    def test_failed_subprocess_retains_both_streams_and_refuses(self):
        with tempfile.TemporaryDirectory() as root, contextlib.redirect_stdout(io.StringIO()):
            root = Path(root)
            command = [sys.executable, "-c", "import os,sys; os.write(1,b'partial outcome'); os.write(2,b'failure details'); sys.exit(7)"]
            with self.assertRaises(subprocess.CalledProcessError) as error:
                run_logged("failure", command, cwd=root, env=dict(os.environ), evidence=root)
            self.assertEqual(error.exception.returncode, 7)
            self.assertEqual((root / "failure.log").read_text(), "partial outcome")
            self.assertEqual((root / "failure.stderr.log").read_text(), "failure details")

    def test_partial_bytes_survive_timeout_and_descendants_are_killed(self):
        with tempfile.TemporaryDirectory() as root, contextlib.redirect_stdout(io.StringIO()):
            root = Path(root)
            # A real grandchild inherits both descriptors, ignores TERM, and
            # would keep writing after its leader dies without group cleanup.
            grandchild = "import time,pathlib; time.sleep(1.5); pathlib.Path('escaped').touch()"
            code = (
                "import os,signal,subprocess,sys,time; "
                "signal.signal(signal.SIGTERM,signal.SIG_IGN); "
                f"subprocess.Popen([sys.executable,'-c',{grandchild!r}]); "
                "os.write(1,b'test held ... '+bytes([0xe2,0x82])); "
                "os.write(2,b'fd2 partial\\r\\n'); time.sleep(60)"
            )
            started = time.monotonic()
            with self.assertRaises(subprocess.TimeoutExpired):
                run_logged("held", [sys.executable, "-c", code], cwd=root,
                           env=dict(os.environ), evidence=root, timeout=0.5)
            self.assertLess(time.monotonic() - started, 5)
            self.assertEqual((root / "held.log").read_bytes(), b"test held ... \xe2\x82")
            self.assertEqual((root / "held.stderr.log").read_bytes(), b"fd2 partial\r\n")
            time.sleep(1.6)
            self.assertFalse((root / "escaped").exists())
            self.assertFalse((root / "manifest.json").exists())

    def test_live_files_survive_checker_sigkill_and_sigterm(self):
        for sig in (signal.SIGKILL, signal.SIGTERM):
            with self.subTest(signal=sig), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                code = (
                    "import os,pathlib,time; "
                    "os.write(1,b'test named_in_flight ... '); "
                    "os.write(2,b'raw fd2 without newline'); "
                    "pathlib.Path('child.pid.tmp').write_text(str(os.getpid())); "
                    "os.rename('child.pid.tmp','child.pid'); time.sleep(60)"
                )
                command = [sys.executable, "-c", code]
                wrapper = (
                    "import os,sys; from pathlib import Path; "
                    f"sys.path.insert(0,{str(Path(__file__).resolve().parent)!r}); "
                    "from check_private_foundation import run_logged; "
                    f"run_logged('live',{command!r},cwd=Path.cwd(),env=dict(os.environ),evidence=Path.cwd())"
                )
                child_pid = None
                with subprocess.Popen([sys.executable, "-c", wrapper], cwd=root,
                                      stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as process:
                    try:
                        deadline = time.monotonic() + 5
                        while not (root / "child.pid").exists():
                            if process.poll() is not None or time.monotonic() >= deadline:
                                self.fail("blocked child did not start")
                            time.sleep(0.01)
                        child_pid = int((root / "child.pid").read_text())
                        # Observe bytes WHILE BOTH checker and child are alive,
                        # before any cleanup handler/return/decode could run.
                        self.assertIsNone(process.poll())
                        self.assertEqual((root / "live.log").read_bytes(), b"test named_in_flight ... ")
                        self.assertEqual((root / "live.stderr.log").read_bytes(), b"raw fd2 without newline")
                        process.send_signal(sig)
                        self.assertNotEqual(process.wait(timeout=5), 0)
                        if sig == signal.SIGTERM:
                            with self.assertRaises(ProcessLookupError):
                                os.kill(child_pid, 0)
                        self.assertEqual((root / "live.log").read_bytes(), b"test named_in_flight ... ")
                        self.assertEqual((root / "live.stderr.log").read_bytes(), b"raw fd2 without newline")
                        self.assertFalse((root / "manifest.json").exists())
                        with self.assertRaises(ValueError):
                            validate_run((root / "live.log").read_text(), {"named_in_flight"})
                    finally:
                        if process.poll() is None:
                            process.kill()
                        # SIGKILL cannot execute checker cleanup. The runner
                        # owns orphan cleanup; this test explicitly owns it.
                        if child_pid is not None:
                            try:
                                os.killpg(child_pid, signal.SIGKILL)
                            except ProcessLookupError:
                                pass

    def test_killed_child_retains_partial_streams_and_refuses(self):
        with tempfile.TemporaryDirectory() as root, contextlib.redirect_stdout(io.StringIO()):
            root = Path(root)
            code = "import os,signal; os.write(1,b'test killed ... '); os.write(2,b'raw failure'); os.kill(os.getpid(),signal.SIGKILL)"
            with self.assertRaises(subprocess.CalledProcessError) as error:
                run_logged("killed", [sys.executable, "-c", code], cwd=root,
                           env=dict(os.environ), evidence=root)
            self.assertEqual(error.exception.returncode, -signal.SIGKILL)
            self.assertEqual((root / "killed.log").read_bytes(), b"test killed ... ")
            self.assertEqual((root / "killed.stderr.log").read_bytes(), b"raw failure")

    def test_stalled_console_cannot_block_retention_or_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            code = "import os; os.write(1,b'x'*1048576); os.write(2,b'raw stderr'); raise SystemExit(7)"
            wrapper = (
                "import os,sys; from pathlib import Path; "
                f"sys.path.insert(0,{str(Path(__file__).resolve().parent)!r}); "
                "from check_private_foundation import run_logged; "
                # Fill our unread stdout pipe before run_logged emits its hint.
                "os.set_blocking(1,False)\n"
                "while True:\n"
                "    try: os.write(1,b'x'*4096)\n"
                "    except BlockingIOError: break\n"
                "os.set_blocking(1,True)\n"
                f"run_logged('console',{[sys.executable, '-c', code]!r},cwd=Path.cwd(),env=dict(os.environ),evidence=Path.cwd(),timeout=.5)"
            )
            with subprocess.Popen([sys.executable, "-c", wrapper], cwd=root,
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as child:
                try:
                    self.assertNotEqual(child.wait(timeout=5), 0)
                finally:
                    if child.poll() is None:
                        child.kill()
            self.assertEqual((root / "console.log").read_bytes(), b'x' * 1048576)
            self.assertEqual((root / "console.stderr.log").read_bytes(), b'raw stderr')

    def test_success_retains_unmodified_split_writes(self):
        with tempfile.TemporaryDirectory() as root, contextlib.redirect_stdout(io.StringIO()):
            root = Path(root)
            code = "import os,time; os.write(1,b'test a ... '); os.write(2,b'fd2'); time.sleep(.02); os.write(1,b'ok\\n')"
            output = run_logged("split", [sys.executable, "-c", code], cwd=root,
                                env=dict(os.environ), evidence=root)
            self.assertEqual(output, "test a ... ok\n")
            self.assertEqual((root / "split.log").read_bytes(), b"test a ... ok\n")
            self.assertEqual((root / "split.stderr.log").read_bytes(), b"fd2")

    def test_full_unread_stderr_cannot_block_cli_failure_or_timeout(self):
        for body, failure in (("raise SystemExit(7)", "CalledProcessError"),
                              ("import time; time.sleep(60)", "TimeoutExpired"),
                              ("raise SystemExit(7)", "ClosedStdout")):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                command = [sys.executable, "-c", "import os; os.write(1,b'partial'); os.write(2,b'raw fd2'); " + body]
                wrapper = (
                    "import os,sys; from pathlib import Path; "
                    f"sys.path.insert(0,{str(Path(__file__).resolve().parent)!r}); "
                    "import check_private_foundation as checker; "
                    "os.environ['COGLET_PRIVATE_FOUNDATION_EVIDENCE']=str(Path.cwd()); "
                    "os.set_blocking(2,False)\n"
                    "while True:\n"
                    "    try: os.write(2,b'x'*4096)\n"
                    "    except BlockingIOError: break\n"
                    "os.set_blocking(2,True)\n"
                    + ("os.close(1)\n" if failure == "ClosedStdout" else "") +
                    f"checker.main=lambda: checker.run_logged('failure',{command!r},cwd=Path.cwd(),env=dict(os.environ),evidence=Path.cwd(),timeout=.2)\n"
                    "raise SystemExit(checker.cli())"
                )
                with subprocess.Popen([sys.executable, "-c", wrapper], cwd=root,
                                      stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as process:
                    try:
                        self.assertEqual(process.wait(timeout=5), 1)
                    finally:
                        if process.poll() is None:
                            process.kill()
                expected = "CalledProcessError" if failure == "ClosedStdout" else failure
                self.assertIn(expected, (root / "checker.failure.log").read_text())
                self.assertEqual((root / "failure.log").read_bytes(), b'partial')
                self.assertEqual((root / "failure.stderr.log").read_bytes(), b'raw fd2')
                self.assertFalse((root / "manifest.json").exists())

    def test_blocked_source_metadata_never_publishes_manifest(self):
        with tempfile.TemporaryDirectory() as directory, contextlib.redirect_stdout(io.StringIO()):
            root = Path(directory)
            # A real deliberately blocked git executable, not a mocked wait.
            git = root / "git"
            git.write_text(f"#!{sys.executable}\nimport os,time\nos.write(1,b'partial source metadata')\ntime.sleep(60)\n")
            git.chmod(0o700)
            env = dict(os.environ, PATH=str(root) + os.pathsep + os.environ["PATH"])

            def run(label, args):
                return run_logged(label, args, cwd=root, env=env, evidence=root, timeout=.2)

            with self.assertRaises(subprocess.TimeoutExpired):
                checker.write_manifest(run, root, {}, time.monotonic() + 1)
            self.assertEqual((root / "source-head.log").read_bytes(), b'partial source metadata')
            self.assertFalse((root / "manifest.json").exists())

    def test_expired_deadline_refuses_manifest_after_metadata(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            # Real completed metadata commands; no foundation success claimed.
            def run(label, args):
                return run_logged(label, args, cwd=checker.ROOT, env=dict(os.environ), evidence=root)

            with self.assertRaises(subprocess.TimeoutExpired):
                checker.write_manifest(run, root, {}, time.monotonic() - 1)
            self.assertFalse((root / "manifest.json").exists())

    def test_failed_repeat_removes_old_manifest_and_deadline_is_finite(self):
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            (root / "manifest.json").write_text(json.dumps({"old": "success"}))
            with mock.patch.dict(os.environ, COGLET_PRIVATE_FOUNDATION_EVIDENCE=str(root)), \
                    mock.patch.object(checker, "FOUNDATION_TIMEOUT_SECONDS", 0), \
                    mock.patch.object(checker, "run_logged") as run:
                with self.assertRaises(subprocess.TimeoutExpired):
                    checker.main()
                run.assert_not_called()
            self.assertFalse((root / "manifest.json").exists())
        rust_yml = (checker.ROOT / ".github" / "workflows" / "rust-deep.yml").read_text()
        rust_runtime_section = rust_yml.split("\n  rust-runtime:\n", 1)[1].split("\n  rust-e2e:\n", 1)[0]
        self.assertIn("python3 scripts/ci/check_private_foundation.py", rust_runtime_section)
        rust_runtime_timeout_minutes = int(
            next(
                line.split(":", 1)[1].strip()
                for line in rust_runtime_section.splitlines()
                if line.strip().startswith("timeout-minutes:")
            )
        )
        self.assertLess(checker.COMMAND_TIMEOUT_SECONDS, checker.FOUNDATION_TIMEOUT_SECONDS)
        self.assertLess(checker.FOUNDATION_TIMEOUT_SECONDS, rust_runtime_timeout_minutes * 60)

    def report(self, stdout, stderr, code, check=""):
        """Run cli() over a fake command and return its exit status and console."""
        with tempfile.TemporaryDirectory() as directory:
            command = [sys.executable, "-c",
                       "import os,pathlib,sys; os.write(1,pathlib.Path('out').read_bytes()); "
                       f"os.write(2,pathlib.Path('err').read_bytes()); sys.exit({code})"]
            Path(directory, "out").write_text(stdout)
            Path(directory, "err").write_text(stderr)
            wrapper = (
                "import os,sys; from pathlib import Path\n"
                f"sys.path.insert(0,{str(Path(__file__).resolve().parent)!r})\n"
                "import check_private_foundation as checker\n"
                "os.environ['COGLET_PRIVATE_FOUNDATION_EVIDENCE']=str(Path.cwd())\n"
                "def main():\n"
                f"    output=checker.run_logged('suite',{command!r},cwd=Path.cwd(),env=dict(os.environ),evidence=Path.cwd())\n"
                f"    {check or 'pass'}\n"
                "checker.main=main\n"
                "raise SystemExit(checker.cli())"
            )
            done = subprocess.run([sys.executable, "-c", wrapper], cwd=directory,
                                  capture_output=True, text=True, timeout=20)
            return done.returncode, done.stdout

    def test_failure_report_names_the_failed_test_and_its_error(self):
        stdout = (
            "running 2 tests\ntest suite::good ... ok\ntest suite::bad ... FAILED\n\nfailures:\n\n"
            "---- suite::bad stdout ----\n" + "noise\n" * 2000 +
            "thread 'suite::bad' panicked at src/lib.rs:7:5:\nassertion failed: left == right\n\n\n"
            "failures:\n    suite::bad\n\ntest result: FAILED. 1 passed; 1 failed;\n"
        )
        code, console = self.report(stdout, "error: test failed, to rerun pass `--lib`\n", 101)
        self.assertEqual(code, 1)
        self.assertIn("FAILED suite::bad\n", console)
        self.assertIn("assertion failed: left == right", console)
        self.assertNotIn("suite::good", console)
        self.assertNotIn("noise", console)

    def test_failure_report_without_a_libtest_report(self):
        code, console = self.report(
            "test suite::crash ... ", "   Compiling x\nthread 'suite::crash' has overflowed its stack\n", 134)
        self.assertEqual(code, 1)
        self.assertIn("DID NOT FINISH suite::crash", console)
        self.assertIn("has overflowed its stack", console)
        code, console = self.report(
            "", "   Compiling x\n" * 2000 + "error[E0425]: cannot find value `y`\n", 101)
        self.assertEqual(code, 1)
        self.assertIn("step suite:", console)
        self.assertIn("cannot find value `y`", console)
        self.assertLess(len(console), 6000)

    def test_failure_report_names_a_skipped_test(self):
        stdout = ("test a ... ignored, not here\n"
                  "test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out;\n")
        code, console = self.report(stdout, "", 0, "checker.validate_run(output,{'a'})")
        self.assertEqual(code, 1)
        self.assertIn("a: ignored, not here", console)
        with self.assertRaisesRegex(ValueError, r"missing \['b'\]"):
            inventory("a: test\n", {"b"})

    def test_passing_run_reports_nothing_more(self):
        code, console = self.report("test a ... ok\n", "warning\n", 0)
        self.assertEqual(code, 0)
        self.assertTrue(console.startswith("+ "))
        self.assertEqual(console.count("\n"), 1)
        self.assertNotIn("foundation failed", console)

    def test_failed_wire_case_is_named(self):
        with mock.patch.dict(sys.modules, wire=mock.Mock()), mock.patch.object(sys, "path", list(sys.path)):
            import check_private_wire as wire_check
        with tempfile.TemporaryDirectory() as directory, \
                mock.patch.object(wire_check, "exercise", side_effect=AssertionError("no")), \
                contextlib.redirect_stderr(io.StringIO()) as stderr:
            args = mock.Mock(evidence=Path(directory))
            with self.assertRaises(AssertionError):
                asyncio.run(wire_check.main(args))
        self.assertRegex(stderr.getvalue(), r"^wire case failed: reference private-\S+: AssertionError")

    def test_only_complete_zero_skip_execution_is_accepted(self):
        good = "test a ... ok\ntest b ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.1s\n"
        validate_run(good, {"a", "b"})
        bad = [
            good.replace("test b ... ok\n", ""),
            good.replace("test b ... ok", "test a ... ok"),
            good.replace("test b ... ok", "test b ... ignored"),
            good.replace("test b ... ok", "test b ... FAILED"),
            good.replace("0 ignored", "1 ignored"),
            good.replace("0 filtered out", "1 filtered out"),
            good.replace("2 passed", "0 passed"),
            good + "test c ... ok\n",
            good + good,
        ]
        for text in bad:
            with self.subTest(text=text), self.assertRaises(ValueError):
                validate_run(text, {"a", "b"})


if __name__ == "__main__":
    unittest.main()
