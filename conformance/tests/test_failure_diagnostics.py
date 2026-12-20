"""Failure observations from real children, sampled before termination."""
import asyncio
import json
import os
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from harness import run_case


class FailureDiagnosticsTests(unittest.TestCase):
    def run_child(self, source, steps=()):
        impl = dict(name='diagnostics', transport='stdio', suites=['test'],
                    command=[sys.executable, '-c', source], ready_line='READY',
                    connect_timeout_ms=2000)
        case = dict(name='observed', timeout_ms=4000, steps=list(steps))
        result = asyncio.run(run_case(impl, 'test', case))
        self.assertIsNone(result[4])
        error = result[3]
        assert error is not None
        diagnostic = json.loads(next(line.removeprefix('diagnostic: ')
                                     for line in error.splitlines()
                                     if line.startswith('diagnostic: ')))
        self.assertGreater(diagnostic['elapsed_ms'], 0)
        self.assertGreaterEqual(diagnostic['phase_elapsed_ms'], 0)
        self.assertTrue(diagnostic['readiness_required'])
        # close() has reaped the actual process; no orphaned child is permitted.
        with self.assertRaises(ProcessLookupError):
            os.kill(diagnostic['child_pid'], 0)
        return error, diagnostic

    def test_missing_readiness_is_startup_with_live_child_before_cleanup(self):
        error, diagnostic = self.run_child('import time; time.sleep(60)')
        self.assertEqual(error.splitlines()[0], 'TimeoutError: ')
        self.assertEqual(diagnostic['phase'], 'startup')
        self.assertFalse(diagnostic['readiness_observed'])
        self.assertIsNone(diagnostic['child_returncode_before_cleanup'])

    def test_early_exit_is_not_reported_as_readiness(self):
        error, diagnostic = self.run_child('import sys; sys.stderr.write("early-exit\\n"); sys.exit(7)')
        self.assertIn('adapter exited before readiness signal', error)
        self.assertEqual(diagnostic['phase'], 'startup')
        self.assertFalse(diagnostic['readiness_observed'])
        # Pipe EOF may race process reaping; no invented exit status is required.
        self.assertIn(diagnostic['child_returncode_before_cleanup'], (None, 7))
        self.assertIn('early-exit', error)

    def test_post_ready_late_frame_is_timeline_failure(self):
        error, diagnostic = self.run_child(
            'import sys,time; print("READY", file=sys.stderr, flush=True); time.sleep(60)',
            [dict(expect={'type': 'reply'}, within_ms=50)])
        self.assertIn('step 0: TimeoutError', error)
        self.assertEqual(diagnostic['phase'], 'timeline')
        self.assertTrue(diagnostic['readiness_observed'])
        self.assertIsNone(diagnostic['child_returncode_before_cleanup'])

    def test_stderr_is_bounded_and_preserves_tail(self):
        error, diagnostic = self.run_child(
            'import sys,time; sys.stderr.write("x"*20000+"\\nTAIL\\n"); '
            'sys.stderr.flush(); time.sleep(60)')
        self.assertFalse(diagnostic['readiness_observed'])
        stderr = error.split('\nstderr: ', 1)[1]
        self.assertLessEqual(len(stderr.encode()), 8192)
        self.assertTrue(stderr.endswith('TAIL\n'))


if __name__ == '__main__':
    unittest.main()
