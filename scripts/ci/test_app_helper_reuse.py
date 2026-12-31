"""Exercise the workflow's actual prebuild shell with disposable helper fakes."""
import os
import re
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = ROOT / '.github/workflows/softmax-mac-deep.yml'


class AppHelperReuseTests(unittest.TestCase):
    def setUp(self):
        job = WORKFLOW.read_text().split('  macos-app-release:\n', 1)[1].split('  macos-snapshots:\n', 1)[0]
        self.named = {}
        for block in job.split('      - name: ')[1:]:
            name, body = block.split('\n', 1)
            step = {}
            for key in ('if', 'run'):
                match = re.search(r'^        ' + key + r': (.*)$', body, re.MULTILINE)
                if match:
                    step[key] = match[1]
                    if match[1] in ('|', '>-'):
                        lines = body[match.end() + 1:].splitlines()
                        value = []
                        for line in lines:
                            if line and not line.startswith('          '):
                                break
                            value.append(line)
                        step[key] = textwrap.dedent('\n'.join(value))
            for key in ('env', 'with'):
                match = re.search(r'^        ' + key + r':\n((?:          .*\n)+)', body, re.MULTILINE)
                if match:
                    step[key] = dict(re.findall(r'^          ([\w-]+): (.*)$', match[1], re.MULTILINE))
                    step[key] = {k: v[1:-1] if v.startswith("'") and v.endswith("'") else v
                                 for k, v in step[key].items()}
            self.named[name] = step
        self.prebuild = self.named['Prebuild app release helpers once']

    def test_cold_warm_and_partial_cache_build_only_missing_helpers(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            script = root / 'apps/softmax-mac/scripts/build-helper.sh'
            script.parent.mkdir(parents=True)
            script.write_text('''set -eu
printf '%s\\n' "$1" >> "$RUNNER_TEMP/calls"
test "$COGLET_HELPER_HOST_ONLY" = 1
test "$SOFTMAX_HUB_HELPER_HOST_ONLY" = 1
test "$SOFTMAX_SHARED_CARGO_TARGET_DIR" = 1
[ "${FAIL_HELPER:-}" != "$1" ] || exit 42
printf '#!/bin/sh\\nexit 0\\n' > "$2"
chmod +x "$2"
''')
            env = dict(os.environ, RUNNER_TEMP=tmp, **self.prebuild['env'])
            def run():
                return subprocess.run(['bash', '-c', self.prebuild['run']], cwd=tmp,
                                      env=env, capture_output=True, check=False)
            self.assertEqual(run().returncode, 0)
            calls = root / 'calls'
            expected = ['hub', 'runtime', 'browser', 'router-receiver', 'work-hub']
            self.assertEqual(calls.read_text().splitlines(), expected)
            self.assertEqual(run().returncode, 0)
            self.assertEqual(calls.read_text().splitlines(), expected)
            (root / 'app-release-helpers/softmax-runtime').unlink()
            self.assertEqual(run().returncode, 0)
            self.assertEqual(calls.read_text().splitlines(), expected + ['runtime'])
            (root / 'app-release-helpers/browser-installed-host').chmod(0o644)
            env['FAIL_HELPER'] = 'browser'
            self.assertEqual(run().returncode, 42)

    def test_exact_cache_keys_clear_stale_files_and_do_not_cache_evidence(self):
        key_step = self.named['Key app helper inputs']
        command = key_step['run']
        self.assertIn('git ls-files -s -- . |', command)
        self.assertNotIn('exclude', command)
        self.assertIn('rm -rf "$RUNNER_TEMP/app-release-helpers"', command)
        restore = self.named['Restore app release helpers']['with']
        self.assertNotIn('restore-keys', restore)
        for identity in ('runner.os', 'runner.arch', 'steps.toolchain.outputs.swift_xcode_hash',
                         'steps.app-helper-inputs.outputs.hash'):
            self.assertIn(identity, restore['key'])
        self.assertEqual(restore['path'], '${{ runner.temp }}/app-release-helpers')
        save = self.named['Save app release helpers']
        self.assertEqual(save['with']['path'], restore['path'])
        self.assertIn("github.event_name != 'pull_request'", save['if'])
        self.assertNotIn('always()', save['if'])
        self.assertNotIn('!cancelled()', save['if'])
        names = list(self.named)
        self.assertLess(names.index('Prebuild app release helpers once'), names.index('Save app release helpers'))
        self.assertLess(names.index('Save app release helpers'), names.index('Build Debug products for unit and UI tests'))

    def test_universal_build_and_every_native_qualification_remain(self):
        for name in ('Key app helper inputs', 'Restore app release helpers',
                     'Prebuild app release helpers once', 'Save app release helpers'):
            self.assertIn("needs.changes.outputs.universal != 'true'", self.named[name]['if'])
        for name in ('Build Debug products for unit and UI tests', 'Build shipping Release app'):
            step = self.named[name]
            override = step['env']['SOFTMAX_CI_PREBUILT_HELPER_DIR']
            self.assertIn("needs.changes.outputs.universal != 'true'", override)
            self.assertIn("|| ''", override)
            self.assertNotIn('cache', step['if'])
            self.assertNotIn('DEV_DEBUG', step['env'])
        self.assertNotIn('DEV_DEBUG', self.prebuild['env'])
        for name in ('Build and test app (unit bundles)', 'Verify the Release app links AVKit',
                     'Verify bundled helpers and inside-out signing'):
            self.assertNotIn('cache', self.named[name]['if'])
        self.assertIn('test-without-building', self.named['Build and test app (unit bundles)']['run'])
        # Existing copy path checks architecture and runtime/browser/receiver features.
        common = (ROOT / 'apps/softmax-mac/scripts/helper-build-common.sh').read_text()
        reuse = common.split('if [[ -n "${SOFTMAX_CI_PREBUILT_HELPER_DIR:-}" ]]', 1)[1].split('return 0', 1)[0]
        for check in ('lipo "$staging" -verify_arch', 'engine=wamr',
                      'python3 "$feature_validator"', 'python3 "$receiver_validator"'):
            self.assertIn(check, reuse)


if __name__ == '__main__':
    unittest.main()
