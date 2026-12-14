#!/usr/bin/env python3
"""Unit tests for the process-isolated parallel Rust test runner."""
import importlib.util
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("cargo_test_parallel", ROOT / "scripts/ci/cargo_test_parallel.py")
assert SPEC is not None and SPEC.loader is not None
runner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(runner)


class ParallelRunnerTests(unittest.TestCase):
    def test_parse_terse_list_extracts_tests_and_rejects_unexpected_lines(self):
        self.assertEqual(
            runner.parse_terse_list("alpha::one: test\nbeta::two: test\nbench_it: benchmark\n"),
            ["alpha::one", "beta::two"],
        )
        with self.assertRaises(ValueError):
            runner.parse_terse_list("2 tests, 0 benchmarks\n")

    def test_partition_round_robin_covers_every_test_once(self):
        names = [f"t{i}" for i in range(10)]
        shards = runner.partition_round_robin(names, 4)
        self.assertEqual(len(shards), 4)
        flat = [name for shard in shards for name in shard]
        self.assertEqual(sorted(flat), sorted(names))
        self.assertEqual(runner.partition_round_robin(["only"], 8), [["only"]])

    def test_device_ci_invocation_respects_wrapper_cargo_only_contract(self):
        workflow = (ROOT / ".github/workflows/rust.yml").read_text()
        step = workflow.split("name: Device lifecycle and ADR-0027 real-daemon restart admission", 1)[1].split("      - name:", 1)[0]
        command = next(line.strip() for line in step.splitlines() if "scripts/ci/cargo-test " in line)
        args = command.split()[1:]
        self.assertNotIn("--", args)
        self.assertEqual(args[args.index("--test") + 1], "device")
        self.assertIn("COGLET_PARALLEL_PROCESSES: \"1\"", step)
        self.assertIn("RUST_TEST_THREADS: \"1\"", step)

    def test_database_qualification_honors_required_check_quarantine(self):
        spec = importlib.util.spec_from_file_location(
            "check_database", ROOT / "crates/coglet-runtime/tools/check-database.py"
        )
        assert spec is not None and spec.loader is not None
        qualification = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(qualification)
        from unittest.mock import patch

        def stop_at_runtime_tests(*args, **kwargs):
            if "scripts/ci/cargo_test_parallel.py" in args:
                raise RuntimeError("runtime tests reached")

        with patch.object(qualification, "run", side_effect=stop_at_runtime_tests) as run:
            with self.assertRaisesRegex(RuntimeError, "runtime tests reached"):
                qualification.main()
        commands = [call.args for call in run.call_args_list]
        runtime_tests = [command for command in commands
                         if "scripts/ci/cargo_test_parallel.py" in command]
        self.assertEqual(len(runtime_tests), 1)
        self.assertIn("--quarantine", runtime_tests[0])
        self.assertLess(runtime_tests[0].index("--quarantine"), runtime_tests[0].index("--"))
        self.assertIn("native-engine", runtime_tests[0])

    def test_has_target_filter_detects_target_flags(self):
        self.assertTrue(runner.has_target_filter(["--locked", "-p", "coglet-runtime", "--test", "device"]))
        self.assertTrue(runner.has_target_filter(["--lib"]))
        self.assertFalse(runner.has_target_filter(["--locked", "-p", "coglet-runtime", "--features", "native-engine"]))

    def test_run_task_fails_closed_when_passed_count_mismatches_expected(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = Path(tmp) / "fake_test.py"
            fake.write_text(
                f"#!{sys.executable}\n"
                "import sys\n"
                "if 'short' in sys.argv:\n"
                "    print('test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out')\n"
                "    sys.exit(0)\n"
                "print('test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')\n"
            )
            fake.chmod(0o755)
            _, _, _, ok_short, *_ = runner.run_task("t", str(fake), ["short", "other"], 2)
            self.assertFalse(ok_short)
            _, _, passed, ok_full, *_ = runner.run_task("t", str(fake), ["a", "b"], 2)
            self.assertTrue(ok_full)
            self.assertEqual(passed, 2)

    def test_run_task_uses_final_summary_when_nested_test_output_appears(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = Path(tmp) / "fake_nested.py"
            fake.write_text(
                f"#!{sys.executable}\n"
                "print('test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 39 filtered out')\n"
                "print('test result: ok. 40 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')\n"
            )
            fake.chmod(0o755)
            _, _, passed, ok, *_ = runner.run_task("native_operational", str(fake), None, 40)
            self.assertTrue(ok)
            self.assertEqual(passed, 40)

    def test_list_tests_excludes_ignored_tests(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = Path(tmp) / "fake_list.py"
            fake.write_text(
                f"#!{sys.executable}\n"
                "import sys\n"
                "if '--ignored' in sys.argv:\n"
                "    print('slow_ignored: test')\n"
                "else:\n"
                "    print('fast_a: test')\n"
                "    print('slow_ignored: test')\n"
                "    print('fast_b: test')\n"
            )
            fake.chmod(0o755)
            self.assertEqual(runner.list_tests(str(fake)), ["fast_a", "fast_b"])


if __name__ == "__main__":
    unittest.main()
