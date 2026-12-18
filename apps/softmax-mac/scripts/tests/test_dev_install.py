"""Headless safety regressions; never touch /Applications or real processes."""
import importlib.util
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), HERE / (name + '.py'))
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


installer = load('install-dev')
versions = load('check-xcodegen')


class InstallTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.source = self.root / 'build' / 'Softmax.app'
        self.source.mkdir(parents=True)
        (self.source / 'new').touch()
        self.dst = self.root / 'Softmax.app'
        self.dst.mkdir()
        (self.dst / 'old').touch()
        self.verify = patch.object(installer, 'verify').start()
        self.stop = patch.object(installer, 'stop_installed').start()
        self.command = patch.object(installer, 'run', side_effect=self.ditto).start()
        self.addCleanup(patch.stopall)

    def ditto(self, command, source, stage):
        self.assertEqual(command, 'ditto')
        shutil.copytree(source, stage)

    def test_success_replaces_not_nests(self):
        installer.install(self.source, self.dst)
        self.assertEqual([p.name for p in self.dst.iterdir()], ['new'])
        self.assertFalse(Path(str(self.dst) + '.prev').exists())
        self.assertFalse(Path(str(self.dst) + '.next').exists())
        self.assertEqual(self.verify.call_count, 3)
        self.stop.assert_called_once_with(self.dst)

    def test_first_install(self):
        shutil.rmtree(self.dst)
        installer.install(self.source, self.dst)
        self.assertTrue((self.dst / 'new').exists())

    def test_rename_failure_restores_previous(self):
        rename = Path.rename

        def fail_stage(path, target):
            if str(path).endswith('.next'):
                raise OSError('injected rename failure')
            return rename(path, target)

        with patch.object(Path, 'rename', fail_stage), self.assertRaises(OSError):
            installer.install(self.source, self.dst)
        self.assertTrue((self.dst / 'old').exists())
        self.assertFalse(Path(str(self.dst) + '.prev').exists())

    def test_final_verification_failure_rolls_back(self):
        self.verify.side_effect = [None, None, RuntimeError('bad installed signature')]
        with self.assertRaises(RuntimeError):
            installer.install(self.source, self.dst)
        self.assertTrue((self.dst / 'old').exists())

    def test_bad_stage_or_busy_process_leaves_old_untouched(self):
        for failure in ('verify', 'stop'):
            with self.subTest(failure=failure):
                self.verify.side_effect = [None, RuntimeError('bad stage')] if failure == 'verify' else None
                self.stop.side_effect = RuntimeError('busy') if failure == 'stop' else None
                with self.assertRaises(RuntimeError):
                    installer.install(self.source, self.dst)
                self.assertTrue((self.dst / 'old').exists())
                self.assertFalse(Path(str(self.dst) + '.next').exists())

    def test_stale_backup_is_preserved(self):
        prev = Path(str(self.dst) + '.prev')
        prev.mkdir()
        with self.assertRaises(RuntimeError):
            installer.install(self.source, self.dst)
        self.assertTrue(prev.exists())
        self.command.assert_not_called()

    def test_adhoc_refused(self):
        # Invoke the original function via a freshly loaded module.
        original = load('install-dev')
        with patch.object(original, 'run', return_value=subprocess.CompletedProcess([], 0, '', 'Signature=adhoc')):
            with self.assertRaises(RuntimeError):
                original.verify(self.source)


class VersionTests(unittest.TestCase):
    def test_versions(self):
        spec = (HERE.parent / 'project.yml').read_text()
        for version in ('2.44.1', 'Version: 2.45.0', 'Version: 3.0.0'):
            versions.check(version, spec)
        for version in ('2.42.0', '2.44.0', 'Version: unknown', ''):
            with self.assertRaises(ValueError):
                versions.check(version, spec)


class SigningTests(unittest.TestCase):
    def test_required_identity_refuses_zero_multiple_and_explicit_adhoc(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'Softmax.app' / 'Contents').mkdir(parents=True)
            security = root / 'security'
            security.write_text('#!/bin/sh\nprintf "%s\\n" "$TEST_IDENTITIES"\n')
            security.chmod(0o755)
            for identities, selected in [('', ''), ('1) ' + 'A'*40 + '\n2) ' + 'B'*40, ''), ('', '-')]:
                env = dict(os.environ, PATH=str(root) + ':' + os.environ['PATH'],
                           TEST_IDENTITIES=identities, SOFTMAX_REQUIRE_DEV_IDENTITY='1',
                           SOFTMAX_DEV_SIGNING_IDENTITY=selected, SOFTMAX_DEV_IDENTITY_FILE=str(root / 'pin'))
                result = subprocess.run(['bash', str(HERE / 'sign-dev.sh'), str(root / 'Softmax.app')],
                                        env=env, capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('refusing ad-hoc signing', result.stderr)
                self.assertFalse((root / 'pin').exists())


if __name__ == '__main__':
    unittest.main()
