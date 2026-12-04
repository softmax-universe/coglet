#!/usr/bin/env python3
"""Unit controls for the foundation evidence parser, not runtime proof."""
import contextlib
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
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
