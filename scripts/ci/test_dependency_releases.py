"""Exercise the actual privileged shell with a local gh double; never publish here."""
import base64
import json
import os
from pathlib import Path
import subprocess
import tempfile
import textwrap
import unittest
from unittest.mock import patch

import dependency_bundle as bundle

ROOT = Path(__file__).resolve().parents[2]
NAME = 'rust-cargo-' + 'a' * 64

# Emulate only the gh operations admitted by the no-checkout publisher. jq is real.
GH = '''#!/usr/bin/env python3
import base64, json, os, pathlib, subprocess, sys
path = pathlib.Path(os.environ['RELEASE_STATE'])
state = json.loads(path.read_text())
a = sys.argv[1:]
assert a[0] == 'release', a
op, tag = a[1:3]
state['calls'].append([op, tag])
def save(): path.write_text(json.dumps(state))
save()
if op == 'view':
    if tag not in state['releases']: sys.exit(1)
    release = state['releases'][tag]
    data = {'isDraft': release['isDraft'], 'assets': [{'name': n} for n in release['files']]}
    if '--jq' in a:
        subprocess.run(['jq', '-r', a[a.index('--jq')+1]], input=json.dumps(data), text=True, check=True)
    else: print(json.dumps(data))
elif op == 'create':
    assert '--draft' in a and '--latest=false' in a
    assert tag not in state['releases']
    state['releases'][tag] = {'isDraft': True, 'files': {}}
elif op == 'upload':
    assert '--clobber' not in a
    release = state['releases'][tag]
    assert release['isDraft']
    file = pathlib.Path(a[3])
    assert file.name not in release['files']
    assert len(release['files']) < 1000
    release['files'][file.name] = base64.b64encode(file.read_bytes()).decode()
elif op == 'edit':
    assert '--draft=false' in a
    assert len(state['releases'][tag]['files']) == 2
    state['releases'][tag]['isDraft'] = False
elif op == 'download':
    name = a[a.index('--pattern')+1]
    dest = pathlib.Path(a[a.index('--dir')+1]) / name
    dest.write_bytes(base64.b64decode(state['releases'][tag]['files'][name]))
else: raise AssertionError(a)
save()
'''


class ReleaseTests(unittest.TestCase):
    def publish(self, releases, names=(NAME,), omit_archive=False):
        workflow = (ROOT / '.github/workflows/dependency-mirror.yml').read_text()
        publisher = workflow.split('      - name: Publish immutable input-addressed assets\n', 1)[1].split('  proof-rust:', 1)[0]
        self.assertNotIn('checkout', publisher)
        shell = textwrap.dedent(publisher.split('        run: |\n', 1)[1])
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'bundles').mkdir()
            for name in names:
                (root / 'bundles' / (name + '.json')).write_bytes(b'manifest')
                if not omit_archive:
                    (root / 'bundles' / (name + '.tar.gz')).write_bytes(b'archive')
            gh = root / 'gh'
            gh.write_text(GH)
            gh.chmod(0o755)
            state = root / 'state.json'
            state.write_text(json.dumps({'releases': releases, 'calls': []}))
            env = {**os.environ, 'PATH': str(root) + os.pathsep + os.environ['PATH'],
                   'RELEASE_STATE': str(state), 'SOURCE_SHA': 'b' * 40}
            result = subprocess.run(['bash', '-e', '-c', shell], cwd=root, env=env,
                                    capture_output=True, text=True)
            return result, json.loads(state.read_text())

    def test_at_cap_v1_new_identities_are_bounded_to_two_assets(self):
        legacy = {'isDraft': False, 'files': {f'old-{n}': '' for n in range(1000)}}
        names = (NAME, 'rust-cargo-' + 'a' * 63 + 'b', 'conformance-rustup-' + 'a' * 64)
        result, state = self.publish({'dependency-mirror-v1': legacy}, names)
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(state['releases']['dependency-mirror-v1'], legacy)
        self.assertFalse(any(tag == 'dependency-mirror-v1' for _, tag in state['calls']))
        for name in names:
            release = state['releases'][bundle.mirror_release(name)]
            self.assertEqual(set(release['files']), {name + '.json', name + '.tar.gz'})
            self.assertFalse(release['isDraft'])
        # Repeated publication on an immutable complete release is read-only.
        result, again = self.publish(state['releases'], names)
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(again['releases'], state['releases'])
        self.assertEqual({op for op, _ in again['calls']}, {'view'})

    def test_interrupted_draft_resumes_only_same_bytes(self):
        for data, succeeds in ((b'manifest', True), (b'older manifest', False)):
            with self.subTest(data=data):
                draft = {'isDraft': True, 'files': {NAME + '.json': base64.b64encode(data).decode()}}
                result, state = self.publish({bundle.mirror_release(NAME): draft})
                self.assertEqual(result.returncode == 0, succeeds, result.stderr)
                if not succeeds:
                    self.assertEqual(state['releases'][bundle.mirror_release(NAME)], draft)

    def test_archive_only_draft_does_not_receive_mismatched_manifest(self):
        draft = {'isDraft': True, 'files': {NAME + '.tar.gz': base64.b64encode(b'old archive').decode()}}
        result, state = self.publish({bundle.mirror_release(NAME): draft})
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(state['releases'][bundle.mirror_release(NAME)], draft)
        self.assertNotIn('upload', [op for op, _ in state['calls']])

    def test_at_cap_or_unexpected_v2_assets_fail_before_upload(self):
        for count in (1, 1000):
            with self.subTest(count=count):
                bad = {'isDraft': True, 'files': {f'unexpected-{n}': '' for n in range(count)}}
                result, state = self.publish({bundle.mirror_release(NAME): bad})
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual({op for op, _ in state['calls']}, {'view'})
                self.assertEqual(state['releases'][bundle.mirror_release(NAME)], bad)

    def test_invalid_names_and_missing_pair_never_publish(self):
        for name in ('rust-cargo-not-a-digest', 'rust-cargo-' + 'A' * 64):
            with self.assertRaises(ValueError):
                bundle.mirror_release(name)
            result, state = self.publish({}, (name,))
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(state['calls'])

        result, state = self.publish({}, omit_archive=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(state['calls'])

    def test_restore_new_legacy_explicit_and_complete_pair_fallback(self):
        # Use actual manifest verification + extraction, mocking only the network.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'source'
            source.mkdir()
            (source / 'crate').write_bytes(b'package')
            archive = root / 'archive.tar.gz'
            bundle.pack({'registry': source}, archive)
            manifest = json.dumps({'name': NAME, 'schema': 1, 'sha256': bundle.digest(archive),
                                   'source_sha': 'b' * 40}).encode()
            for available, override in (({bundle.mirror_release(NAME)}, 'auto'),
                                        ({'dependency-mirror-v1'}, 'auto'),
                                        ({'dependency-candidate-head'}, 'dependency-candidate-head')):
                calls = []
                def download(command, **kwargs):
                    location = command[3]
                    asset = command[command.index('--pattern') + 1]
                    calls.append((location, asset))
                    if location not in available:
                        raise subprocess.CalledProcessError(1, command)
                    dest = Path(command[command.index('--dir') + 1]) / asset
                    dest.write_bytes(manifest if asset.endswith('.json') else archive.read_bytes())
                with patch.object(bundle.subprocess, 'run', side_effect=download):
                    self.assertTrue(bundle.restore_releases(NAME, {'registry': root / 'installed'},
                                                           'owner/repo', release=override, required=True))
                self.assertEqual((root / 'installed/crate').read_bytes(), b'package')
                self.assertTrue(all(location in available for location, _ in calls[-2:]))
            # A v2 manifest with missing archive must restart the WHOLE pair on v1.
            calls = []
            def partial(command, **kwargs):
                location, asset = command[3], command[command.index('--pattern') + 1]
                calls.append((location, asset))
                if location == bundle.mirror_release(NAME) and asset.endswith('.tar.gz'):
                    raise subprocess.CalledProcessError(1, command)
                dest = Path(command[command.index('--dir') + 1]) / asset
                dest.write_bytes(manifest if asset.endswith('.json') else archive.read_bytes())
            with patch.object(bundle.subprocess, 'run', side_effect=partial):
                self.assertTrue(bundle.restore_releases(NAME, {'registry': root / 'installed'}, 'owner/repo', required=True))
            self.assertEqual([loc for loc, _ in calls], [bundle.mirror_release(NAME)] * 2 + ['dependency-mirror-v1'] * 2)
            with patch.object(bundle.subprocess, 'run', side_effect=subprocess.TimeoutExpired('gh', 180)):
                self.assertFalse(bundle.restore_releases(NAME, {}, 'owner/repo'))
                with self.assertRaisesRegex(RuntimeError, 'required dependency bundle'):
                    bundle.restore_releases(NAME, {}, 'owner/repo', required=True)


if __name__ == '__main__':
    unittest.main()
