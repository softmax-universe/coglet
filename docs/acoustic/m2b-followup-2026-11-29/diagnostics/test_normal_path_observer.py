"""Pure observer tests: no CoreAudio, app launch, or microphone access."""
import ast
from pathlib import Path
import subprocess
import tempfile
import types
import unittest
from unittest.mock import Mock

SOURCE = Path(__file__).with_name('normal-path-observer.py')
FUNCTIONS = ast.Module(body=[node for node in ast.parse(SOURCE.read_text()).body
                            if isinstance(node, ast.FunctionDef) and node.name in
                            ('pids_for_executable', 'validate_routes', 'owned_pids', 'cleanup_launch', 'supervise_launch')], type_ignores=[])


class NormalPathObserverTests(unittest.TestCase):
    def setUp(self):
        self.mock_run = Mock()
        namespace = {'Path': Path, 'subprocess': types.SimpleNamespace(run=self.mock_run, TimeoutExpired=subprocess.TimeoutExpired)}
        self.namespace = namespace
        exec(compile(FUNCTIONS, str(SOURCE), 'exec'), namespace)
        self.pids = namespace['pids_for_executable']
        self.validate = namespace['validate_routes']

    def testExecutableAliasMatchesCanonicalPsPathAndExcludesOtherBundle(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            physical = root / '.bb-hermes' / 'bundle with spaces' / 'face-acoustic'
            physical.parent.mkdir(parents=True)
            physical.touch()
            (root / '.hermes').symlink_to(root / '.bb-hermes', target_is_directory=True)
            other = root / 'other-face-acoustic'
            other.touch()
            self.mock_run.return_value = types.SimpleNamespace(stdout=(
                f' 123 {physical}\n 124 {other}\n 125 {physical} --permission-status\n'
                ' malformed\n not-a-pid /missing\n 126 /missing\n'))
            self.assertEqual(self.pids(root / '.hermes' / 'bundle with spaces' / 'face-acoustic'), {123})
            self.mock_run.assert_called_once_with(['ps', '-ww', '-axo', 'pid=,comm='],
                                             capture_output=True, text=True, check=True, timeout=2)

    def testProcessInventoryFailurePropagatesRatherThanBecomingNoTargets(self):
        self.mock_run.side_effect = subprocess.CalledProcessError(1, 'ps')
        with self.assertRaises(subprocess.CalledProcessError):
            self.pids(SOURCE)

    def testMissingExecutableFailsBeforeProcessLookup(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(FileNotFoundError):
                self.pids(Path(tmp) / 'missing')
        self.mock_run.assert_not_called()

    def testEmptyOrInactiveRoutesAreNotVerification(self):
        for rows in ([], [{'running_output': [0, 0]}]):
            with self.subTest(rows=rows), self.assertRaises(RuntimeError):
                self.validate(rows, 94, 79)

    def testWrongOrUnreadablePhysicalRoutesFailClosed(self):
        for output in ([0, [73]], [-1, []], [0, [79, 73]]):
            with self.subTest(output=output), self.assertRaises(RuntimeError):
                self.validate([{'running_output': [0, 1], 'input_devices': [0, [94]],
                                'output_devices': output}], 94, 79)

    def testExactPhysicalPairAccepted(self):
        self.assertEqual(self.validate([{'running_output': [0, 1],
                                         'input_devices': [0, [94]],
                                         'output_devices': [0, [79]]}], 94, 79), 1)

    def testOwnershipRequiresUniqueRunOutputNotJustExecutable(self):
        self.namespace['pids_for_executable'] = Mock(return_value={123, 124})
        self.mock_run.side_effect = [types.SimpleNamespace(returncode=0, stdout='app --out /unique/new\n'),
                                     types.SimpleNamespace(returncode=0, stdout='app --out /other\n')]
        self.assertEqual(self.namespace['owned_pids'](SOURCE, Path('/unique/new')), {123})

    def testSamplingFailureStillCleansAndCollectsAfterState(self):
        events = []
        def observe():
            raise RuntimeError('ps failed')
        with self.assertRaisesRegex(RuntimeError, 'ps failed'):
            self.namespace['supervise_launch'](None, observe,
                                               lambda: events.append('cleanup'),
                                               lambda: events.append('after'))
        self.assertEqual(events, ['cleanup', 'after'])

    def testCleanupReportsDisappearanceAndReapsOpenWaiter(self):
        kill = Mock()
        self.namespace.update(os=types.SimpleNamespace(kill=kill),
                              signal=types.SimpleNamespace(SIGTERM=15),
                              time=types.SimpleNamespace(monotonic=lambda: 0, sleep=Mock()),
                              owned_pids=Mock(side_effect=[{123}, {123}, set()]))
        proc = Mock()
        proc.wait.return_value = 0
        receipt = self.namespace['cleanup_launch'](proc, SOURCE, Path('/unique'))
        self.assertEqual(receipt, dict(term_sent=[123], remaining_owned=[], errors=[], open_rc=0))
        kill.assert_called_once_with(123, 15)
        proc.wait.assert_called_once_with(timeout=2)

    def testLookupFailureDoesNotSignalUnknownProcessesOrClaimCleanup(self):
        kill = Mock()
        self.namespace.update(os=types.SimpleNamespace(kill=kill),
                              owned_pids=Mock(side_effect=RuntimeError('ps unavailable')))
        proc = Mock()
        proc.wait.return_value = 0
        receipt = self.namespace['cleanup_launch'](proc, SOURCE, Path('/unique'))
        kill.assert_not_called()
        self.assertIsNone(receipt['remaining_owned'])
        self.assertIn('ps unavailable', receipt['errors'][0])

    def testTermResistantAppIsReportedStillRunning(self):
        self.namespace.update(os=types.SimpleNamespace(kill=Mock()),
                              signal=types.SimpleNamespace(SIGTERM=15),
                              time=types.SimpleNamespace(monotonic=Mock(side_effect=[0, 3])),
                              owned_pids=Mock(return_value={123}))
        proc = Mock()
        proc.wait.return_value = 0
        receipt = self.namespace['cleanup_launch'](proc, SOURCE, Path('/unique'))
        self.assertEqual(receipt['remaining_owned'], [123])


if __name__ == '__main__':
    unittest.main()
