"""Portable control-flow tests; fake keychain/codesign are NOT TCC proof."""
import importlib.util
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import sys

# Share the complete bundle and signature-readback fixtures. These fake tools
# prove orchestration only, never a real signature or TCC grant.
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts/tests"))
from test_release import app_fixture, macho
from test_sign_dev import FAKE_CODESIGN

SCRIPT = Path(__file__).resolve().parents[1] / 'scripts/sign-dev.sh'

class DevSigningTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(dir=os.environ.get('TMPDIR'))
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve()
        self.app = app_fixture(self.root)
        framework = self.app / 'Contents/Frameworks/SoftmaxCore.framework'
        (framework / 'Resources').mkdir(parents=True)
        import plistlib
        (framework / 'SoftmaxCore').write_bytes(bytes.fromhex('cffaedfe') + b'fixture')
        (framework / 'Resources/Info.plist').write_bytes(plistlib.dumps({
            'CFBundleIdentifier': 'com.softmax.core', 'CFBundleExecutable': 'SoftmaxCore',
        }))
        self.bin = self.root / 'bin'
        self.bin.mkdir()
        for name, text in {
            'security': '#!/bin/bash\nprintf \'%s\\n\' "$FAKE_IDENTITIES"\n',
            'lipo': '#!/bin/bash\nprintf arm64\n',
            'codesign': ('#!' + sys.executable + '\n' + FAKE_CODESIGN.replace(
                "json.dumps(args)", "' '.join(args)").replace(
                    "Signature=adhoc", 'Signature={os.environ["FAKE_SIGNATURE"]}')),
        }.items():
            path = self.bin / name
            path.write_text(text)
            path.chmod(0o755)
        self.identity = 'A' * 40
        self.env = dict(os.environ, PATH=str(self.bin)+':'+os.environ['PATH'],
                        FAKE_IDENTITIES=f'  1) {self.identity} "Apple Development: Test"',
                        SIGN_LOG=str(self.root/'sign.log'),
                        SIGN_TEST_LOG=str(self.root/'sign.log'),
                        SIGN_TEST_STATE=str(self.root/'state.jsonl'),
                        FAKE_SIGNATURE='certificate',
                        SOFTMAX_DEV_IDENTITY_FILE=str(self.root/'identity'))
        self.env.pop('SOFTMAX_DEV_SIGNING_IDENTITY', None)

    def run_sign(self):
        return subprocess.run(['bash', str(SCRIPT), str(self.app)], env=self.env, text=True, capture_output=True)

    def test_two_rebuilds_reuse_pinned_identity_and_sign_framework_first(self):
        for _ in range(2):
            result = self.run_sign()
            self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.root/'identity').read_text().strip(), self.identity)
        lines = (self.root/'sign.log').read_text().splitlines()
        signing = [line for line in lines if '--force' in line]
        self.assertEqual(len(signing), 4)
        self.assertTrue(all('--sign '+self.identity in line for line in signing))
        self.assertIn('SoftmaxCore.framework', signing[0])
        self.assertIn('--entitlements', signing[1])
        self.assertIn('release.entitlements', signing[1])
        self.assertTrue(signing[1].endswith('Softmax.app'))

    def test_bundled_hub_helper_is_signed_before_outer_app(self):
        helper = self.app / 'Contents/Helpers/softmax-hub-link'
        helper.parent.mkdir()
        helper.write_bytes(bytes.fromhex('cffaedfe') + b'fixture')
        result = self.run_sign()
        self.assertEqual(result.returncode, 0, result.stderr)
        signing = [line for line in (self.root/'sign.log').read_text().splitlines() if '--force' in line]
        helper_lines = [i for i, line in enumerate(signing) if line.endswith('/Helpers/softmax-hub-link')]
        self.assertEqual(len(helper_lines), 1, signing)
        self.assertLess(helper_lines[0], len(signing) - 1)
        self.assertTrue(signing[-1].endswith('Softmax.app'))

    def test_all_runtime_and_mcp_helpers_are_signed_before_outer_app(self):
        # Control flow only; fake binaries/codesign do not prove native signatures.
        names = ('softmax-hub-link', 'cogletd', 'coglet-router-receiver', 'coglet-hub', 'coglet-browser-host', 'SoftmaxMCPHost')
        helpers = self.app / 'Contents/Helpers'
        helpers.mkdir()
        for name in names:
            (helpers / name).write_bytes(bytes.fromhex('cffaedfe') + b'fixture')
        result = self.run_sign()
        self.assertEqual(result.returncode, 0, result.stderr)
        signing = [line for line in (self.root/'sign.log').read_text().splitlines() if '--force' in line]
        for name in names:
            self.assertEqual(sum(line.endswith('/Helpers/'+name) for line in signing), 1)
        self.assertTrue(signing[-1].endswith('Softmax.app'))

    def test_missing_pinned_identity_fails_instead_of_changing_tcc_identity(self):
        self.assertEqual(self.run_sign().returncode, 0)
        self.env['FAKE_IDENTITIES'] = ''
        result = self.run_sign()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('pinned', result.stderr)

    def test_ambiguous_keychain_warns_and_uses_adhoc_without_pin(self):
        self.env['FAKE_IDENTITIES'] += '\n  2) '+ 'B'*40 + ' "Other"'
        self.env['FAKE_SIGNATURE'] = 'adhoc'
        result = self.run_sign()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('ad-hoc', result.stderr)
        self.assertFalse((self.root/'identity').exists())
        self.assertIn('--sign - ', (self.root/'sign.log').read_text())

def load_installer():
    spec = importlib.util.spec_from_file_location('install_dev', SCRIPT.with_name('install-dev.py'))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class InstallIdentifierTests(unittest.TestCase):
    """install-dev.py's identifier check; fake codesign only."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=os.environ.get('TMPDIR'))
        self.addCleanup(tmp.cleanup)
        self.app = app_fixture(tmp.name)
        macho(self.app / 'Contents/Helpers/SoftmaxBrowserHost')
        self.installer = load_installer()

    def verify(self, host_identifier):
        identifiers = {'Softmax.app': 'com.softmax.app', 'SoftmaxBrowserHost': host_identifier}

        def codesign(*args):
            details = (f'Identifier={identifiers[Path(args[-1]).name]}\n'
                       'Authority=Apple Development: Test\n')
            return subprocess.CompletedProcess(args, 0, '', details)

        with patch.object(self.installer, 'run', codesign):
            self.installer.verify(self.app)

    def test_rejects_browser_host_named_after_its_file(self):
        with self.assertRaisesRegex(RuntimeError, 'SoftmaxBrowserHost.*com.softmax.browser-host'):
            self.verify('SoftmaxBrowserHost')

    def test_accepts_pinned_browser_host_identifier(self):
        self.verify('com.softmax.browser-host')


if __name__ == '__main__':
    unittest.main()
