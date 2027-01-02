"""Headless safety regressions; never touch /Applications or real processes."""
import importlib.util
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import call, patch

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
        # Non-/Applications installs stay hermetic and do not touch host LS.
        self.assertEqual(self.command.call_count, 1)

    def test_refresh_launch_services_unregisters_source_then_registers_destination(self):
        lsregister = self.root / 'lsregister'
        lsregister.touch()
        self.command.side_effect = None
        installer.refresh_launch_services(self.source, self.dst, lsregister)
        self.assertEqual(self.command.call_args_list[-2].args,
                         (lsregister, '-u', self.source))
        self.assertEqual(self.command.call_args_list[-1].args,
                         (lsregister, '-f', self.dst))

    def test_refresh_launch_services_skips_same_resolved_path(self):
        lsregister = self.root / 'lsregister'
        lsregister.touch()
        installer.refresh_launch_services(self.source, self.source, lsregister)
        self.command.assert_not_called()

    def test_refresh_launch_services_is_best_effort(self):
        lsregister = self.root / 'lsregister'
        lsregister.touch()
        self.command.side_effect = OSError('lsregister unavailable')
        installer.refresh_launch_services(self.source, self.dst, lsregister)
        self.assertEqual(self.command.call_args_list, [
            call(lsregister, '-u', self.source),
            call(lsregister, '-f', self.dst),
        ])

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


class KeychainEntitlementTests(unittest.TestCase):
    developer_id = 'Authority=Developer ID Application: Example (Z7589R323Y)\nAuthority=Apple Root CA\n'
    entitled = {
        'com.apple.application-identifier': 'Z7589R323Y.com.softmax.app',
        'com.apple.developer.team-identifier': 'Z7589R323Y',
    }

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.app = Path(tmp.name) / 'Softmax.app'
        (self.app / 'Contents').mkdir(parents=True)
        self.profile = self.app / 'Contents/embedded.provisionprofile'
        self.profile.write_bytes(b'profile')
        self.mod = load('install-dev')
        # The nested-code identifier check has its own tests (test_dev_signing.py).
        targets = patch.object(self.mod, 'signing_targets', return_value=[])
        targets.start()
        self.addCleanup(targets.stop)

    def verify(self, authority, entitlements):
        xml = entitlements if isinstance(entitlements, bytes) else plistlib.dumps(entitlements) if entitlements else b''

        def run(*args, text=True):
            stdout = xml if '--entitlements' in args else ''
            return subprocess.CompletedProcess(args, 0, stdout, authority)

        with patch.object(self.mod, 'run', side_effect=run) as command:
            self.mod.verify(self.app)
        return command

    def test_entitled_developer_id_bundle_is_accepted(self):
        command = self.verify(self.developer_id, self.entitled)
        self.assertIn(call('codesign', '-d', '--entitlements', '-', '--xml', self.app, text=False),
                      command.call_args_list)

    def test_developer_id_bundle_without_profile_is_refused(self):
        self.profile.unlink()
        with self.assertRaisesRegex(RuntimeError, 'embedded.provisionprofile'):
            self.verify(self.developer_id, self.entitled)

    def test_developer_id_bundle_without_either_entitlement_is_refused(self):
        for key in self.entitled:
            for value in (None, 'OTHER'):
                with self.subTest(key=key, value=value):
                    entitlements = dict(self.entitled)
                    if value is None:
                        del entitlements[key]
                    else:
                        entitlements[key] = value
                    with self.assertRaisesRegex(RuntimeError, '-34018.*' + key):
                        self.verify(self.developer_id, entitlements)

    def test_unreadable_entitlements_are_refused(self):
        for output in (b'', b'not a plist', b'<?xml version="1.0"?><plist><dict>', plistlib.dumps([])):
            with self.subTest(output=output), self.assertRaisesRegex(RuntimeError, '-34018'):
                self.verify(self.developer_id, output)

    def test_entitlement_blob_header_is_accepted(self):
        xml = plistlib.dumps(self.entitled)
        self.verify(self.developer_id, bytes.fromhex('fade7171') + (len(xml) + 8).to_bytes(4, 'big') + xml)

    def test_apple_development_build_needs_no_profile(self):
        self.profile.unlink()
        command = self.verify('Authority=Apple Development: Example (ABCDE12345)\n', {})
        self.assertEqual(command.call_count, 2)


class StopInstalledTests(unittest.TestCase):
    app = Path('/Applications/Softmax.app')
    main = '/Applications/Softmax.app/Contents/MacOS/Softmax'
    helper = '/Applications/Softmax.app/Contents/Helpers/cogletd'

    def setUp(self):
        self.events = []
        self.alive = {10: self.main, 11: self.helper}
        original = load('install-dev')
        self.mod = original
        patch.object(original.time, 'sleep', lambda _: None).start()
        patch.object(original, 'installed_process_paths', lambda app: dict(self.alive)).start()
        patch.object(original.os, 'kill', self.kill).start()
        self.addCleanup(patch.stopall)

    def kill(self, pid, sig):
        self.events.append(('kill', pid))
        self.alive.pop(pid, None)

    def test_clean_quit_precedes_and_avoids_sigterm(self):
        def quit_app(app):
            self.events.append(('quit', str(app)))
            self.alive.clear()
        with patch.object(self.mod, 'request_quit', quit_app):
            self.mod.stop_installed(self.app)
        self.assertEqual(self.events, [('quit', str(self.app))])

    def test_no_quit_request_when_main_app_not_running(self):
        self.alive = {11: self.helper}
        with patch.object(self.mod, 'request_quit') as quit_app:
            self.mod.stop_installed(self.app)
        quit_app.assert_not_called()
        self.assertEqual(self.events, [('kill', 11)])

    def test_fallback_sigterm_terminates_main_before_helpers(self):
        with patch.object(self.mod, 'request_quit') as quit_app, \
                patch.object(self.mod, 'GRACEFUL_QUIT_WAIT', 0):
            self.mod.stop_installed(self.app)
        quit_app.assert_called_once_with(self.app)
        self.assertEqual(self.events, [('kill', 10), ('kill', 11)])

    def test_unstoppable_process_raises(self):
        with patch.object(self.mod.os, 'kill', lambda pid, sig: None), patch.object(self.mod, 'request_quit'), patch.object(self.mod, 'GRACEFUL_QUIT_WAIT', 0), \
                patch.object(self.mod.time, 'monotonic', side_effect=[0, 1, 100, 200, 300, 400, 500]):
            with self.assertRaises(RuntimeError):
                self.mod.stop_installed(self.app)

    def test_request_quit_uses_bounded_osascript_and_swallows_failure(self):
        with patch.object(self.mod.subprocess, 'run', side_effect=subprocess.TimeoutExpired('osascript', 5)) as run:
            self.mod.request_quit(self.app)
        args, kwargs = run.call_args
        self.assertEqual(args[0][0], 'osascript')
        self.assertEqual(args[0][-1], str(self.app))
        self.assertEqual(kwargs['timeout'], self.mod.QUIT_REQUEST_TIMEOUT)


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
