"""Portable browser helper orchestration; fake tools are NOT native proof."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

APP = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(APP / 'scripts'))
from browser_host_features import EXPECTED, validate_features, verify_binary
import release

SCRIPT = APP / 'scripts/build-helper.sh'


class BrowserPackagingTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(dir=os.environ.get('TMPDIR'))
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        tools = self.root / 'bin'
        tools.mkdir()
        # Fixtures write executable feature reporters, not synthetic native proof.
        bodies = {
            'cargo': '''import os, pathlib, sys
args = sys.argv[1:]
with open(os.environ['BUILD_LOG'], 'a') as log:
    log.write('cargo ' + ' '.join(args) + '\\n')
profile = 'debug' if '--profile' in args else 'release'
for target in [args[i + 1] for i, arg in enumerate(args) if arg == '--target']:
    binary = pathlib.Path(os.environ['CARGO_TARGET_DIR']) / target / profile / 'browser-installed-host'
    binary.parent.mkdir(parents=True, exist_ok=True)
    features = os.environ['BROWSER_FEATURES']
    if os.environ.get('BAD_SLICE') == target:
        features = '{}'
    binary.write_text('#!' + sys.executable + '\\nprint(' + repr(features) + ')\\n')
    binary.chmod(0o755)
''',
            'rustc': "print('host: aarch64-apple-darwin')\n",
            'lipo': '''import os, pathlib, shutil, sys
args = sys.argv[1:]
with open(os.environ['BUILD_LOG'], 'a') as log:
    log.write('lipo ' + ' '.join(args) + '\\n')
if args[0] == '-create':
    shutil.copyfile(args[1], args[args.index('-output') + 1])
else:
    assert len(args) == 3 and args[1] == '-verify_arch'
    assert pathlib.Path(args[0]).is_file()
    if os.environ.get('BAD_ARCH') == args[2]:
        sys.exit(1)
''',
        }
        for name, body in bodies.items():
            path = tools / name
            path.write_text('#!' + sys.executable + '\n' + body)
            path.chmod(0o755)
        self.log = self.root / 'build.log'
        self.log.write_text('')
        self.env = dict(os.environ, PATH=str(tools) + os.pathsep + os.environ['PATH'],
                        BUILD_LOG=str(self.log), CARGO_TARGET_DIR=str(self.root / 'target'),
                        BROWSER_FEATURES=json.dumps(EXPECTED))
        for key in ('COGLET_HELPER_HOST_ONLY', 'COGLET_HELPER_DEV_DEBUG',
                    'SOFTMAX_CI_PREBUILT_HELPER_DIR', 'BAD_SLICE', 'BAD_ARCH'):
            self.env.pop(key, None)
        self.destination = self.root / 'App With Spaces.app/Contents/Helpers/coglet-browser-host'

    def run_build(self):
        return subprocess.run(['bash', str(SCRIPT), "browser", str(self.destination)],
                              env=self.env, text=True, capture_output=True, timeout=30)

    def test_universal_build_checks_both_slices_and_ignores_dev_prebuilt_settings(self):
        self.env.update(COGLET_HELPER_DEV_DEBUG='1', SOFTMAX_CI_PREBUILT_HELPER_DIR='/nonexistent')
        result = self.run_build()
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = self.log.read_text().splitlines()
        cargo = [line for line in lines if line.startswith('cargo ')]
        self.assertEqual(len(cargo), 1)
        for target in ('aarch64-apple-darwin', 'x86_64-apple-darwin'):
            self.assertTrue(any('--target ' + target in line for line in cargo))
        for line in cargo:
            for arg in ('--locked', '--release', '-p coglet-hub', '--bin browser-installed-host',
                        '--no-default-features', '--features browser-installed-host'):
                self.assertIn(arg, line)
            self.assertNotIn('test-controls', line)
            self.assertNotIn('--profile dev', line)
        self.assertTrue(any(' -verify_arch arm64' in line for line in lines))
        self.assertTrue(any(' -verify_arch x86_64' in line for line in lines))
        self.assertEqual(verify_binary(self.destination), EXPECTED)

    def test_browser_outputs_are_isolated_from_other_cargo_builds(self):
        result = self.run_build()
        self.assertEqual(result.returncode, 0, result.stderr)
        target_root = Path(self.env['CARGO_TARGET_DIR'])
        for target in ('aarch64-apple-darwin', 'x86_64-apple-darwin'):
            binary = (target_root / 'softmax-helpers/browser-installed-host' /
                      target / 'release/browser-installed-host')
            self.assertTrue(binary.is_file())
            self.assertFalse((target_root / target).exists())

    def test_host_only_dev_debug_still_checks_features(self):
        self.env.update(COGLET_HELPER_HOST_ONLY='1', COGLET_HELPER_DEV_DEBUG='1')
        result = self.run_build()
        self.assertEqual(result.returncode, 0, result.stderr)
        cargo = [line for line in self.log.read_text().splitlines() if line.startswith('cargo ')]
        self.assertEqual(len(cargo), 1)
        self.assertIn('--profile dev', cargo[0])
        self.assertEqual(verify_binary(self.destination), EXPECTED)

    def test_bad_slice_or_arch_never_replaces_existing_helper(self):
        self.destination.parent.mkdir(parents=True)
        self.destination.write_bytes(b'existing-helper')
        for key, value in [('BAD_SLICE', 'aarch64-apple-darwin'),
                           ('BAD_SLICE', 'x86_64-apple-darwin'), ('BAD_ARCH', 'x86_64')]:
            with self.subTest(key=key, value=value):
                self.env.pop('BAD_SLICE', None)
                self.env.pop('BAD_ARCH', None)
                self.env[key] = value
                result = self.run_build()
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.destination.read_bytes(), b'existing-helper')
                self.assertEqual(list(self.destination.parent.glob('.browser-installed-host.*')), [])

    def test_prebuilt_is_required_and_strictly_validated_without_cargo_fallback(self):
        prebuilt = self.root / 'prebuilt'
        prebuilt.mkdir()
        self.env.update(COGLET_HELPER_HOST_ONLY='1', SOFTMAX_CI_PREBUILT_HELPER_DIR=str(prebuilt))
        result = self.run_build()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('missing prebuilt helper', result.stderr)
        binary = prebuilt / 'browser-installed-host'
        for value, succeeds in [('{}', False), (json.dumps(EXPECTED), True)]:
            binary.write_text('#!' + sys.executable + '\nprint(' + repr(value) + ')\n')
            binary.chmod(0o755)
            result = self.run_build()
            self.assertEqual(result.returncode == 0, succeeds, result.stderr)
        self.assertNotIn('cargo ', self.log.read_text())
        self.assertEqual(verify_binary(self.destination), EXPECTED)

    def test_features_reject_missing_extra_duplicate_wrong_type_and_wrong_values(self):
        self.assertEqual(validate_features(json.dumps(EXPECTED)), EXPECTED)
        invalid = ['', 'engine=wamr', '[]', 'null', json.dumps(EXPECTED) + ' junk',
                   json.dumps(EXPECTED)[:-1] + ', "control_fd":5}',
                   json.dumps({**EXPECTED, 'test_controls': True})]
        for key, value in EXPECTED.items():
            missing = dict(EXPECTED)
            del missing[key]
            invalid.append(json.dumps(missing))
            for wrong in (None, str(value), False, 1, 0, 30001, 5.0):
                if type(wrong) is type(value) and wrong == value:
                    continue
                invalid.append(json.dumps({**EXPECTED, key: wrong}))
        for value in invalid:
            with self.subTest(value=value), self.assertRaises(ValueError):
                validate_features(value)

    def test_release_rejects_invalid_feature_readback_on_either_slice(self):
        app = self.root / 'Release.app'
        helpers = app / 'Contents/Helpers'
        helpers.mkdir(parents=True)
        for name in release.HELPERS:
            path = helpers / name
            path.write_bytes(bytes.fromhex('cffaedfe') + b'fixture')
            path.chmod(0o755)
        for bad_arch in ('-arm64', '-x86_64'):
            def command(*args, **kwargs):
                if args[0] == '/usr/bin/arch':
                    return '{}' if args[1] == bad_arch else json.dumps(EXPECTED)
                return 'engine=wamr test'
            with self.subTest(arch=bad_arch), patch.object(release, 'run', side_effect=command):
                with self.assertRaises(ValueError):
                    release.verify_helpers(app)

    def test_project_and_independent_ci_build_include_installed_host(self):
        project = (APP / 'project.yml').read_text()
        self.assertIn('scripts/build-helper.sh" browser', project)
        self.assertIn('$(TARGET_BUILD_DIR)/$(CONTENTS_FOLDER_PATH)/Helpers/coglet-browser-host', project)
        workflow = (APP.parents[1] / '.github/workflows/softmax-mac-deep.yml').read_text()
        native, hosted = workflow.split('  macos-snapshots:', 1)
        self.assertIn('browser_helper="$app/Contents/Helpers/coglet-browser-host"', native)
        self.assertIn('python3 scripts/browser_host_features.py "$browser_helper"', native)
        self.assertIn('codesign --verify --strict --verbose=2 "$browser_helper"', native)
        self.assertIn('needs: [changes]', hosted)
        self.assertIn('xcodegen generate', hosted)
        self.assertIn('xcodebuild test -project Softmax.xcodeproj -scheme Softmax', hosted)
        self.assertNotIn('ui-helpers/browser-installed-host', workflow)


if __name__ == '__main__':
    unittest.main()
