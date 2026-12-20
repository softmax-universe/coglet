"""Same SDK socket scenario applied to the behavioral and native endpoints.

Native XCTest calls the same settings_safety_wire.py, adding an XCUI witness.
This suite never claims that a Python model is native/macOS qualification.
"""
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
PRODUCT = ROOT / 'apps/softmax-mac/Surface/conformance'
sys.path.insert(0, str(PRODUCT))
from settings_safety_wire import SettingsSafety


class OracleNegatives(unittest.TestCase):
    def test_settings_drains_alternate_publication_before_target_action(self):
        class DelayedPublication(SettingsSafety):
            def __init__(self):
                self.values = dict(appearance='Dark', text_size='large', floating_orb=False,
                                   talk_mode='toggle', sound_cues=False, launch_at_login=False, hotkey={})
                self.pending = None
                self.observed = 0
            def navigate(self, *args): pass
            def state(self): return {'settings': self.values.copy()}
            def action(self, operation, args, error=None):
                if error is not None: return None, 0
                # Model terminal outcome arriving before its onChange event.
                if self.pending is not None:
                    raise AssertionError('previous publication not drained')
                self.values[args['key']] = args['value']
                self.pending = args.copy()
                return None, self.observed
            def changed(self, mark, window, control, value):
                self.assert_projection(value)
                self.pending = None
                self.observed += 1
            def assert_projection(self, value):
                assert self.pending is not None
                key, expected = self.pending['key'], self.pending['value']
                if key == 'talk_mode': expected = expected == 'toggle'
                assert value['value'] == expected
            def checkpoint(self, *args): pass
        suite = DelayedPublication()
        suite.settings()
        self.assertEqual(suite.observed, 10)

    def test_observation_scanner_rejects_secure_input_echo(self):
        class Peer:
            frames = [{'type': 'read_reply', 'body': {'value': {'kind': 'redacted'}}}]
            raw = b'{"kind":"redacted"}'
        suite = SettingsSafety(Peer(), None)
        suite.canaries = ['DISTINCT_PRIVATE_CANARY']
        suite.verify_observations()
        suite.peer.frames = [{'body': {'value': 'DISTINCT_PRIVATE_CANARY'}}]
        with self.assertRaisesRegex(AssertionError, 'decoded observation'):
            suite.verify_observations()
        suite.peer.frames = []
        suite.peer.raw = b'DISTINCT_PRIVATE_CANARY'
        with self.assertRaisesRegex(AssertionError, 'raw wire'):
            suite.verify_observations()


class SettingsSafetyCommonWire(unittest.TestCase):
    @unittest.skipUnless(os.environ.get('SOFTMAX_APP_PEER'), 'requires actual compiled coglet-mock peer')
    def test_settings_sensitive_and_secrets_over_authenticated_socket(self):
        for case in ['settings', 'without_capability', 'with_capability', 'secrets']:
            with self.subTest(case=case), tempfile.TemporaryDirectory(prefix='ss-') as temporary:
                directory = Path(temporary).resolve()
                with (directory / 'mock-stderr').open('wb') as errors:
                    argv = [sys.executable, str(PRODUCT / 'settings_safety_mock.py'), '--directory', str(directory)]
                    if case in ('with_capability', 'secrets'):
                        argv.append('--sensitive-resource')
                    mock = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=errors)
                    try:
                        self.assertTrue(select.select([mock.stdout], [], [], 8)[0])
                        socket = mock.stdout.readline().decode().strip()
                        self.assertEqual(socket, str(directory / 's.sock'), (directory / 'mock-stderr').read_text())
                        result = subprocess.run([sys.executable, str(PRODUCT / 'settings_safety_wire.py'),
                            '--peer', os.environ['SOFTMAX_APP_PEER'], '--socket', socket,
                            '--evidence', str(directory / 'evidence'), '--case', case],
                            capture_output=True, text=True, timeout=90)
                        self.assertEqual(result.returncode, 0, result.stdout + result.stderr +
                            (directory / 'evidence/peer-stderr.txt').read_text() + (directory / 'mock-stderr').read_text())
                        report = json.loads((directory / 'evidence/result.json').read_text())
                        self.assertEqual(report['case'], case)
                        self.assertEqual(report['status'], 'passed')
                        self.assertTrue(all(step['status'] == 'passed' for step in report['steps']))
                        self.assertEqual(mock.wait(timeout=8), 0)
                    finally:
                        if mock.poll() is None:
                            mock.terminate(); mock.wait(timeout=3)
                        mock.stdout.close()
                        export = os.environ.get('SOFTMAX_SETTINGS_SAFETY_EVIDENCE')
                        if export:
                            destination = Path(export) / case
                            destination.mkdir(parents=True, exist_ok=False)
                            if (directory / 'evidence').is_dir():
                                shutil.copytree(directory / 'evidence', destination / 'evidence')
                            shutil.copyfile(directory / 'mock-stderr', destination / 'mock-stderr.txt')


if __name__ == '__main__':
    unittest.main()
