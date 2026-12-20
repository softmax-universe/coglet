"""Portable packaging custody checks; native CI proves universal executable bytes."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import release
from release_policy import HELPER_IDENTIFIERS
from router_receiver_features import EXPECTED, validate
from test_release import BROWSER_FEATURES, macho

ROOT = Path(__file__).resolve().parents[2]
NAME = 'coglet-router-receiver'


class RouterReceiverPackagingTests(unittest.TestCase):
    def test_exact_features_refuse_app_runtime_reference_and_missing_device(self):
        validate(EXPECTED + '\n')
        for invalid in ('engine=wamr app-runtime=1', EXPECTED.replace('device=true', 'device=false'),
                        EXPECTED.replace('wamr', 'reference'), EXPECTED + ' ffi-test-hooks=1', ''):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                validate(invalid)

    def test_prebuilt_receiver_is_distinct_and_invalid_input_never_replaces_destination(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            tools, prebuilt = root/'tools', root/'prebuilt'
            tools.mkdir()
            prebuilt.mkdir()
            lipo = tools/'lipo'
            lipo.write_text('#!/bin/sh\ntest "$2" = -verify_arch\n')
            lipo.chmod(0o755)
            destination = root/'App With Spaces.app/Contents/Helpers'/NAME
            destination.parent.mkdir(parents=True)
            app_runtime = destination.with_name('cogletd')
            app_runtime.write_bytes(b'original app-supervised runtime')
            destination.write_bytes(b'previous receiver')
            environment = dict(os.environ, PATH=str(tools)+os.pathsep+os.environ['PATH'],
                               COGLET_HELPER_HOST_ONLY='1', SOFTMAX_CI_PREBUILT_HELPER_DIR=str(prebuilt))
            command = ['bash', str(ROOT/'scripts/build-helper.sh'), 'router-receiver', str(destination)]
            binary = prebuilt/NAME
            for features in (None, 'engine=wamr app-runtime=1', EXPECTED):
                if features is not None:
                    binary.write_text('#!/bin/sh\nprintf "%s\\n" "'+features+'"\n')
                    binary.chmod(0o755)
                result = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=10)
                self.assertEqual(result.returncode == 0, features == EXPECTED, result.stderr)
                if features != EXPECTED:
                    self.assertEqual(destination.read_bytes(), b'previous receiver')
                else:
                    self.assertEqual(destination.read_bytes(), binary.read_bytes())
                self.assertEqual(app_runtime.read_bytes(), b'original app-supervised runtime')
                self.assertFalse(list(destination.parent.glob('.browser-installed-host.*')))

    def test_release_refuses_wrong_receiver_slice(self):
        import json
        with tempfile.TemporaryDirectory() as directory:
            app = Path(directory)/'Softmax.app'
            for name in release.HELPERS:
                macho(app/'Contents/Helpers'/name)
            for bad_arch in ('-arm64', '-x86_64'):
                seen = []
                def run(*args, **kwargs):
                    if args[0] == '/usr/bin/arch':
                        if Path(args[2]).name == NAME:
                            seen.append(args[1])
                            return 'engine=wamr app-runtime=1' if args[1] == bad_arch else EXPECTED
                        return json.dumps(BROWSER_FEATURES)
                    return 'engine=wamr app-runtime=1'
                with patch.object(release, 'run', side_effect=run), self.assertRaises(ValueError):
                    release.verify_helpers(app)
                self.assertIn(bad_arch, seen)

    def test_launcher_signing_and_independent_gui_build_contract(self):
        identifier = HELPER_IDENTIFIERS[NAME]
        self.assertNotEqual(identifier, HELPER_IDENTIFIERS['cogletd'])
        runtime = (ROOT/'Runtime/Sources/SoftmaxRuntime/RuntimeInstalledBrowserProcess.swift').read_text()
        self.assertIn(f'identifier "{identifier}" and certificate leaf[subject.OU] = {release.TEAM}', runtime)
        self.assertLess(runtime.index('SecCodeCheckValidity'), runtime.index('SecItemCopyMatching'))
        builder = (ROOT/'scripts/build-helper.sh').read_text()
        self.assertIn('package="coglet-hub"; binary="coglet-router-receiver"', builder)
        self.assertIn('--no-default-features,--features,browser-installed-host', builder)
        project = (ROOT/'project.yml').read_text()
        self.assertIn('build-helper.sh" router-receiver', project)
        self.assertIn('Helpers/'+NAME, project)
        workflow = (ROOT.parents[1]/'.github/workflows/softmax-mac-deep.yml').read_text()
        # The hosted GUI job builds this project independently of the native job;
        # its in-job prebuild step compiles all 5 Rust helpers once with shared target dir.
        snapshots = workflow.split('  macos-snapshots:', 1)[1].split('\n  softmax-mac-deep-gate:', 1)[0]
        self.assertIn('needs: [changes]', snapshots)
        self.assertIn("COGLET_HELPER_HOST_ONLY: '1'", snapshots)
        self.assertIn('build-helper.sh router-receiver', snapshots)
        self.assertIn('xcodebuild test -project Softmax.xcodeproj -scheme Softmax', snapshots)
        self.assertNotIn('actions/download-artifact', snapshots)
        self.assertNotIn('ui-helpers', snapshots)
        # The app-owned runtime's source binary and supervision contract are unchanged.
        self.assertIn('"softmax-runtime"', (ROOT/'scripts/build-helper.sh').read_text())


if __name__ == '__main__':
    unittest.main()
