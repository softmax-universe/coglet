"""Exercise provisioning decisions without installing into the test host."""
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

import install_armv7_dependencies as provision


class ProvisionTests(unittest.TestCase):
    def execute(self, codes):
        calls = []

        def run(argv, **kwargs):
            # Read the actual generated sources before their temporary cleanup.
            source = next(a.split('=', 1)[1] for a in argv
                          if a.startswith('Dir::Etc::sourcelist='))
            calls.append((argv, Path(source).read_text(), kwargs, source))
            code = next(codes)
            if kwargs.get('check') and code:
                raise subprocess.CalledProcessError(code, argv)
            return subprocess.CompletedProcess(argv, code)

        with patch.object(provision.subprocess, 'run', side_effect=run):
            try:
                provision.install()
            except (SystemExit, subprocess.CalledProcessError) as error:
                return calls, error
        return calls, None

    def test_first_mirror_success_preserves_packages_and_signatures(self):
        calls, error = self.execute(iter([0, 0, 0]))
        self.assertIsNone(error)
        self.assertEqual(len(calls), 3)
        for argv, sources, _, source in calls:
            self.assertIn('Dir::Etc::sourceparts=-', argv)
            self.assertIn('Acquire::Retries=1', argv)
            self.assertIn('Acquire::http::Timeout=10', argv)
            self.assertIn('Acquire::https::Timeout=10', argv)
            self.assertIn('APT::Update::Error-Mode=any', argv)
            self.assertEqual(sources.count('signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg'), 3)
            for suite in ('noble', 'noble-updates', 'noble-security'):
                self.assertIn(f'{provision.MIRRORS[0]} {suite} ', sources)
            self.assertNotIn('trusted=yes', sources)
            self.assertFalse(Path(source).exists(), 'temporary source leaked')
        self.assertEqual(calls[0][0][:4], ['timeout', '--kill-after=5s', '45s', 'apt-get'])
        self.assertEqual(calls[1][0][:4], ['timeout', '--kill-after=5s', '180s', 'apt-get'])
        self.assertEqual(calls[1][0][-10:], ['install', '-y', '--download-only', *provision.PACKAGES])
        self.assertEqual(calls[2][0][0], 'apt-get', 'never interrupt dpkg to switch mirrors')
        self.assertEqual(calls[2][0][-10:], ['install', '-y', '--no-download', *provision.PACKAGES])
        self.assertTrue(calls[2][2]['check'])

    def test_update_failure_falls_back_without_download(self):
        calls, error = self.execute(iter([100, 0, 0, 0]))
        self.assertIsNone(error)
        self.assertEqual(len(calls), 4)
        self.assertIn(provision.MIRRORS[1], calls[1][1])
        self.assertEqual(calls[1][0][-1], 'update')

    def test_trickling_download_timeout_falls_back(self):
        calls, error = self.execute(iter([0, 124, 0, 0, 0]))
        self.assertIsNone(error)
        self.assertEqual(len(calls), 5)
        self.assertIn(provision.MIRRORS[1], calls[2][1])

    def test_both_update_failures_remain_fatal(self):
        calls, error = self.execute(iter([100, 124]))
        self.assertIsInstance(error, SystemExit)
        self.assertEqual(len(calls), 2)

    def test_both_download_failures_never_install(self):
        calls, error = self.execute(iter([0, 100, 0, 124]))
        self.assertIsInstance(error, SystemExit)
        self.assertEqual(len(calls), 4)
        self.assertFalse(any('--no-download' in c[0] for c in calls))

    def test_install_failure_is_not_mirrored_or_hidden(self):
        calls, error = self.execute(iter([0, 0, 100]))
        self.assertIsInstance(error, subprocess.CalledProcessError)
        assert isinstance(error, subprocess.CalledProcessError)
        self.assertEqual(error.returncode, 100)
        self.assertEqual(len(calls), 3)

    def test_workflow_retains_all_real_platform_tests_and_caps(self):
        workflow = (Path(__file__).resolve().parents[2] /
                    '.github/workflows/wamr-platforms.yml').read_text()
        arm = workflow.split('  armv7-qemu:\n')[1]
        self.assertIn('    timeout-minutes: 15\n', arm)
        self.assertIn('sudo python3 scripts/ci/install_armv7_dependencies.py', arm)
        self.assertIn('run: bash spikes/wamr-platforms/test-armv7.sh', arm)
        self.assertIn('cargo test --locked -p coglet-engine-wamr --target armv7-unknown-linux-gnueabihf -- --test-threads=1', arm)
        self.assertEqual(workflow.count("'scripts/ci/*armv7_dependencies.py'"), 2)


if __name__ == '__main__':
    unittest.main()
