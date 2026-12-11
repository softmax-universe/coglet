import base64
import datetime
import hashlib
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import release
from test_release import app_fixture, macho


class RetainedReceiverReleaseTests(unittest.TestCase):
    @unittest.skipUnless(sys.platform == 'darwin', 'requires native Apple Security')
    def test_native_production_requirement_and_child_identity(self):
        tools = Path(__file__).resolve().parents[2] / 'tools'
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / 'test-receiver'
            subprocess.run(['xcrun', 'swiftc', '-parse-as-library',
                            '-D', 'RECEIVER_CUSTODY_TEST',
                            str(tools / 'retained_receiver.swift'),
                            str(tools / 'test_retained_receiver.swift'),
                            '-o', str(executable)], check=True, timeout=120)
            subprocess.run([str(executable)], check=True, timeout=30)

    def bundle(self, app):
        def command(*args, **kwargs):
            if args[0] == 'lipo' and '-create' in args:
                macho(Path(args[-1]))
            return ''
        with patch.object(release, 'run', side_effect=command) as run:
            release.build_retained_receiver(app)
        self.assertEqual(sum(c.args[:2] == ('xcrun', 'swiftc') for c in run.call_args_list), 2)
        self.assertEqual(sum('-verify_arch' in c.args for c in run.call_args_list), 2)
        return app/release.RETAINED_RECEIVER

    def test_universal_inert_bundle_and_no_overwrite(self):
        with tempfile.TemporaryDirectory() as d:
            app = app_fixture(d)
            receiver = self.bundle(app)
            info = plistlib.loads((receiver/'Contents/Info.plist').read_bytes())
            self.assertEqual(info['CFBundleIdentifier'], 'com.softmax.app')
            self.assertFalse((receiver/'Contents/embedded.provisionprofile').exists())
            self.assertFalse(list(receiver.rglob('*.key')))
            with self.assertRaises(FileExistsError):
                release.build_retained_receiver(app)

    def test_profile_entitlements_and_inside_out_signature_readback(self):
        with tempfile.TemporaryDirectory() as d:
            app = app_fixture(d)
            receiver = self.bundle(app)
            managed = macho(app/'Contents/Helpers/coglet-router-receiver')
            certificate = b'unit-test-certificate'
            profile = {'ExpirationDate': datetime.datetime.now()+datetime.timedelta(days=1),
                       'TeamIdentifier': [release.TEAM], 'ApplicationIdentifierPrefix': [release.TEAM],
                       'DeveloperCertificates': [certificate],
                       'Entitlements': release.RETAINED_ENTITLEMENTS}
            signed = []
            def command(*args, **kwargs):
                if args[:3] == ('security', 'cms', '-D'):
                    return plistlib.dumps(profile).decode()
                if args[:2] == ('codesign', '--force'):
                    ent = plistlib.loads(Path(args[args.index('--entitlements')+1]).read_bytes()) if '--entitlements' in args else {}
                    signed.append((args[-1], ent))
                return ''
            with patch.dict(os.environ, {'PROVISIONING_PROFILE': base64.b64encode(b'unit-cms').decode()}), \
                 patch.object(release, 'IDENTITY', hashlib.sha1(certificate).hexdigest().upper()), \
                 patch.object(release, 'run', side_effect=command), \
                 patch.object(release, 'verify_signature') as verify:
                release.sign_tree(app, 'identity', 'developer-id')
            self.assertEqual((receiver/'Contents/embedded.provisionprofile').read_bytes(), b'unit-cms')
            self.assertEqual(dict(signed)[receiver], release.RETAINED_ENTITLEMENTS)
            self.assertEqual(dict(signed)[managed], {})
            managed_readback = next(c for c in verify.call_args_list if c.args[0] == managed)
            self.assertEqual(managed_readback.args[-2], 'com.softmax.coglet-router-receiver')
            self.assertLess([x[0] for x in signed].index(receiver), [x[0] for x in signed].index(app))
            self.assertTrue(any(c.args[0] == receiver and c.args[-1] == release.RETAINED_ENTITLEMENTS for c in verify.call_args_list))
            self.assertFalse((app.parent/'RetainedReceiver-signing.entitlements').exists())


if __name__ == '__main__':
    unittest.main()
