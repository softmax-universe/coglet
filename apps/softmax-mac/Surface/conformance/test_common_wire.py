import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import unittest
from common_wire import check_page, run, subset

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

    def test_closed_window_checks_visibility_on_every_page(self):
        # AppKit may cache mounted SwiftUI controls after closing Settings.
        # ADR-0030 retains hidden mounts; closure must not expose visible ones.
        class Pages:
            def __init__(self, rows):
                self.rows, self.count, self.closed = rows, 0, False

            def wait(self, predicate):
                assert predicate([{'type': 'grants'}])

            def read(self, operation, args):
                assert operation == 'softmax.app.controls'
                offset = 0 if args['after'] is None else int(args['after'])
                end = min(offset + args['limit'], len(self.rows))
                self.count += 1
                return dict(window='settings', revision=147, controls=self.rows[offset:end],
                            next=str(end) if end < len(self.rows) else None)

            def close(self):
                self.closed = True

        scenario = json.loads((HERE / 'views-focus.scenario').read_text())
        scenario['steps'] = [scenario['steps'][-1]]
        for visibility in ([], [False, False, False], [False, False, True], [False, False, 0],
                           [False, False, None]):
            with self.subTest(visibility=visibility):
                peer = Pages([dict(id=str(i), visible=v) for i, v in enumerate(visibility)])
                if all(v is False for v in visibility):
                    self.assertEqual(run(peer, scenario)['status'], 'passed')
                    self.assertTrue(peer.closed)
                else:
                    with self.assertRaisesRegex(AssertionError, 'closed window exposes visible controls'):
                        run(peer, scenario)
                    self.assertFalse(peer.closed)


class CommonWireAgainstBehavioralMock(unittest.TestCase):
    @unittest.skipUnless(os.environ.get('SOFTMAX_APP_PEER'), 'requires real compiled app_surface_peer')
    def test_same_scenario_over_real_mock_socket(self):
        self.run_scenario('views_focus', 'views-focus.scenario', 'behavioral_mock.py')

    @unittest.skipUnless(os.environ.get('SOFTMAX_APP_PEER'), 'requires real compiled app_surface_peer')
    def test_controls_same_scenario_over_real_mock_socket(self):
        self.run_scenario('controls', 'controls.scenario', 'controls_mock.py')

    def run_scenario(self, profile, scenario, mock_script):
        with tempfile.TemporaryDirectory(prefix='sm-') as tmp:
            directory = Path(tmp).resolve()
            with (directory / 'mock-stderr').open('wb') as errors:
                mock = subprocess.Popen([sys.executable, str(HERE / mock_script), '--directory', str(directory)],
                                        stdout=subprocess.PIPE, stderr=errors)
                try:
                    self.assertTrue(select.select([mock.stdout], [], [], 8)[0], 'mock did not publish listening path')
                    socket = mock.stdout.readline().decode().strip()
                    self.assertEqual(socket, str(directory / 's.sock'),
                                     'invalid mock socket readiness: ' + (directory / 'mock-stderr').read_text())
                    result = subprocess.run([sys.executable, str(HERE / 'common_wire.py'),
                        '--peer', os.environ['SOFTMAX_APP_PEER'], '--socket', socket,
                        '--evidence', str(directory / 'evidence'), '--profile', profile,
                        '--scenario', str(HERE / scenario)], capture_output=True, text=True, timeout=60)
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr + (directory / 'evidence/peer-stderr.txt').read_text())
                    report = json.loads((directory / 'evidence/result.json').read_text())
                    self.assertEqual(report['status'], 'passed')
                    self.assertEqual(len(report['steps']), len(json.loads((HERE / scenario).read_text())['steps']))
                    self.assertEqual(mock.wait(timeout=8), 0, (directory / 'mock-stderr').read_text())
                finally:
                    if mock.poll() is None:
                        mock.terminate(); mock.wait(timeout=3)
                    mock.stdout.close()
                    export = os.environ.get('SOFTMAX_COMMON_EVIDENCE')
                    if export and profile != 'views_focus':
                        export += '-' + profile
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
