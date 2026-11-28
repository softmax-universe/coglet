import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import unittest
from common_wire import check_page, subset

HERE = Path(__file__).resolve().parent


class CommonAssertions(unittest.TestCase):
    def test_subset_preserves_types_and_missing_null(self):
        self.assertTrue(subset({'open': True}, {'open': True, 'route': 'general'}))
        self.assertFalse(subset({'route': None}, {}))
        self.assertFalse(subset({'revision': 1}, {'revision': True}))

    def test_pages_fail_closed_on_mixed_revision_or_membership(self):
        def page(rows, revision=4, cursor=None):
            return dict(window='settings', revision=revision, controls=[{'id': x} for x in rows], next=cursor)
        seen, cursors = set(), set()
        self.assertEqual(check_page(page(['a', 'b'], cursor='one'), 'settings', 2, None, seen, cursors), (4, 'one'))
        for bad in [page(['a']), page(['c'], revision=5), page(['c', 'd', 'e']), page(['c'], cursor='one'), page([''])]:
            with self.assertRaises(AssertionError):
                check_page(bad, 'settings', 2, 4, set(seen), set(cursors))
        self.assertEqual(check_page(page(['c']), 'settings', 2, 4, seen, cursors), (4, None))


class CommonWireAgainstBehavioralMock(unittest.TestCase):
    @unittest.skipUnless(os.environ.get('SOFTMAX_APP_PEER'), 'requires real compiled app_surface_peer')
    def test_same_scenario_over_real_mock_socket(self):
        with tempfile.TemporaryDirectory(prefix='sm-') as tmp:
            directory = Path(tmp).resolve()
            with (directory / 'mock-stderr').open('wb') as errors:
                mock = subprocess.Popen([sys.executable, str(HERE / 'behavioral_mock.py'), '--directory', str(directory)],
                                        stdout=subprocess.PIPE, stderr=errors)
                try:
                    self.assertTrue(select.select([mock.stdout], [], [], 8)[0], 'mock did not publish listening path')
                    socket = mock.stdout.readline().decode().strip()
                    self.assertEqual(socket, str(directory / 's.sock'),
                                     'invalid mock socket readiness: ' + (directory / 'mock-stderr').read_text())
                    result = subprocess.run([sys.executable, str(HERE / 'common_wire.py'),
                        '--peer', os.environ['SOFTMAX_APP_PEER'], '--socket', socket,
                        '--evidence', str(directory / 'evidence')], capture_output=True, text=True, timeout=60)
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr + (directory / 'evidence/peer-stderr.txt').read_text())
                    report = json.loads((directory / 'evidence/result.json').read_text())
                    self.assertEqual(report['status'], 'passed')
                    self.assertEqual(len(report['steps']), len(json.loads((HERE / 'views-focus.scenario').read_text())['steps']))
                    self.assertEqual(mock.wait(timeout=8), 0, (directory / 'mock-stderr').read_text())
                finally:
                    if mock.poll() is None:
                        mock.terminate(); mock.wait(timeout=3)
                    mock.stdout.close()
                    export = os.environ.get('SOFTMAX_COMMON_EVIDENCE')
                    if export:
                        # Preserve actual bytes, including first-failure evidence;
                        # refuse overwriting another run's receipt directory.
                        destination = Path(export)
                        destination.mkdir(parents=True, exist_ok=False)
                        if (directory / 'evidence').is_dir():
                            shutil.copytree(directory / 'evidence', destination / 'evidence')
                        shutil.copyfile(directory / 'mock-stderr', destination / 'mock-stderr.txt')


if __name__ == '__main__':
    unittest.main()
