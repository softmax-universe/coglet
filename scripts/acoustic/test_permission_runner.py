"""Exercise exclusive launcher paths with fake LaunchServices, never real audio."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

RUNNER = Path(__file__).with_name('run.sh').resolve()


class PermissionRunnerTests(unittest.TestCase):
    def run_mode(self, *, supported=True, preflight=False, fail=False, skip_build=True):
        with tempfile.TemporaryDirectory(prefix='t_01a21f98-permission-') as temp:
            root = Path(temp)
            app = root / 'FaceAcoustic.app'
            binary = app / 'Contents/MacOS/face-acoustic'
            binary.parent.mkdir(parents=True)
            binary.write_text('--request-microphone-only' if supported else 'old binary')
            tools = root / 'bin'
            tools.mkdir()
            # Any accidental volume operation makes the test fail.
            (tools / 'osascript').write_text('#!/bin/sh\nexit 99\n')
            (tools / 'open').write_text(
                '#!/bin/sh\n'
                'printf "%s\\n" "$*" > "$CALL_LOG"\n'
                'test "$FAIL_OPEN" != 1 || exit 88\n'
                'while test "$#" -gt 0; do\n'
                '  if test "$1" = --stdout; then shift; printf "microphone_status=3\\n" > "$1"; fi\n'
                '  shift\n'
                'done\n')
            for tool in tools.iterdir():
                tool.chmod(0o700)
            out = root / 'out'
            out.mkdir()
            (out / 'permission.txt').write_text('stale')
            env = dict(os.environ, PATH=str(tools) + ':' + os.environ['PATH'],
                       FACE_ACOUSTIC_APP=str(app), FACE_ACOUSTIC_SKIP_BUILD='1' if skip_build else '0',
                       FACE_ACOUSTIC_REQUEST_MICROPHONE_ONLY='1',
                       FACE_ACOUSTIC_PREFLIGHT_ONLY='1' if preflight else '0',
                       CALL_LOG=str(root / 'calls'), FAIL_OPEN='1' if fail else '0')
            result = subprocess.run(['bash', str(RUNNER), str(out)], env=env,
                                    capture_output=True, text=True)
            calls = (root / 'calls').read_text() if (root / 'calls').exists() else ''
            permission = (out / 'permission.txt').read_text() if (out / 'permission.txt').exists() else None
            return result, calls, permission

    def test_request_exits_before_volume_or_trials(self):
        result, calls, permission = self.run_mode()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('--request-microphone-only', calls)
        self.assertEqual(permission, 'microphone_status=3\n')

    def test_request_cannot_rebuild_or_resign(self):
        result, calls, permission = self.run_mode(skip_build=False)
        self.assertEqual(result.returncode, 2)
        self.assertIn('refusing rebuild/sign', result.stderr)
        self.assertEqual(calls, '')
        self.assertEqual(permission, 'stale')

    def test_old_bundle_refuses_without_launch(self):
        result, calls, _ = self.run_mode(supported=False)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(calls, '')

    def test_preflight_wins_over_request(self):
        result, calls, _ = self.run_mode(supported=False, preflight=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('--permission-status', calls)
        self.assertNotIn('--request-microphone-only', calls)

    def test_launch_failure_cannot_reuse_stale_permission(self):
        result, _, permission = self.run_mode(fail=True)
        self.assertEqual(result.returncode, 88)
        self.assertIsNone(permission)


if __name__ == '__main__':
    unittest.main()
