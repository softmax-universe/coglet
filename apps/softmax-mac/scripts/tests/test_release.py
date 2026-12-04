import base64
import datetime
import hashlib
import importlib.util
import os
from pathlib import Path
import plistlib
import sys
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

SCRIPTS=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(SCRIPTS))
from release_policy import PUBLIC_KEY, SPARKLE, configure_bundle, require_mode, validate_appcast, version_for_tag
import release

class ReleasePolicyTests(unittest.TestCase):
    def test_version_grammar(self):
        for tag in ('softmax-mac-v0.0.1-rc1','softmax-mac-v1.2.3','softmax-mac-v1.2.3-beta2'):
            self.assertEqual(version_for_tag(tag),tag.removeprefix('softmax-mac-v'))
        for tag in ('v1.0.0','softmax-mac-v1','softmax-mac-v1.0.0;bad','softmax-mac-v1.0.0/extra'):
            with self.assertRaises(ValueError): version_for_tag(tag)

    def test_adhoc_tag_fail_closed(self):
        require_mode('adhoc','softmax-mac-v0.0.1-rc1','push')
        require_mode('developer-id','softmax-mac-v1.0.0','push')
        with self.assertRaises(ValueError): require_mode('adhoc','softmax-mac-v1.0.0','push')
        with self.assertRaises(ValueError): require_mode('auto','softmax-mac-v1.0.0','push')

    def test_bundle_configuration_and_key_pin(self):
        with tempfile.TemporaryDirectory() as d:
            app=Path(d)/'Softmax.app'; (app/'Contents').mkdir(parents=True)
            info=app/'Contents/Info.plist'
            info.write_bytes(plistlib.dumps({'SUPublicEDKey':PUBLIC_KEY}))
            configure_bundle(app,'1.2.3',17,'developer-id')
            value=plistlib.loads(info.read_bytes())
            self.assertEqual(value['CFBundleVersion'],'17')
            self.assertEqual(value['SoftmaxReleaseChannel'],'developer-id')
            with self.assertRaises(ValueError): configure_bundle(app,'1.2.3',17,'developer-id','proof-key')
            configure_bundle(app,'1.2.3',17,'adhoc','proof-key')
            self.assertEqual(plistlib.loads(info.read_bytes())['SUPublicEDKey'],'proof-key')
            info.write_bytes(plistlib.dumps({'SUPublicEDKey':'wrong'}))
            with self.assertRaises(ValueError): configure_bundle(app,'1.2.3',17,'developer-id')

    def test_appcast_rejects_wrong_versions_url_length_and_signature(self):
        with tempfile.TemporaryDirectory() as d:
            dmg=Path(d)/'Softmax-1.0.0.dmg'; dmg.write_bytes(b'test archive')
            xml=Path(d)/'appcast.xml'; prefix='https://example.test/'
            root=ET.Element('rss'); channel=ET.SubElement(root,'channel'); item=ET.SubElement(channel,'item')
            ET.SubElement(item,SPARKLE+'version').text='4'
            ET.SubElement(item,SPARKLE+'shortVersionString').text='1.0.0'
            enc=ET.SubElement(item,'enclosure',{'url':prefix+dmg.name,'length':str(dmg.stat().st_size),SPARKLE+'edSignature':base64.b64encode(bytes(64)).decode()})
            def save(): ET.ElementTree(root).write(xml)
            save(); self.assertEqual(validate_appcast(xml,dmg,'1.0.0',4,prefix),enc.get(SPARKLE+'edSignature'))
            for name,value in [('url','http://wrong.test/'),('length','0'),(SPARKLE+'edSignature','AAAA')]:
                old=enc.get(name); enc.set(name,value); save()
                with self.assertRaises(ValueError): validate_appcast(xml,dmg,'1.0.0',4,prefix)
                enc.set(name,old)
            save()
            with self.assertRaises(ValueError): validate_appcast(xml,dmg,'1.0.0',5,prefix)
            with self.assertRaises(ValueError): validate_appcast(xml,dmg,'2.0.0',4,prefix)
            ET.SubElement(channel,'item'); save()
            with self.assertRaises(ValueError): validate_appcast(xml,dmg,'1.0.0',4,prefix)

    def test_inside_out_signing_runtime_entitlements_only_outer_app(self):
        with tempfile.TemporaryDirectory() as d:
            app=Path(d)/'Softmax.app'; framework=app/'Contents/Frameworks/Test.framework'
            framework.mkdir(parents=True)
            binary=framework/'Test'; binary.write_bytes(b'\xcf\xfa\xed\xfe\0')
            calls=[]
            certificate=b'fixture-certificate'
            profile={'ExpirationDate':datetime.datetime.now()+datetime.timedelta(days=1),
                     'TeamIdentifier':[release.TEAM], 'ApplicationIdentifierPrefix':[release.TEAM],
                     'DeveloperCertificates':[certificate],
                     'Entitlements':{'com.apple.application-identifier':release.TEAM+'.com.softmax.app',
                                     'com.apple.developer.team-identifier':release.TEAM}}
            (app/'Contents/Info.plist').write_bytes(plistlib.dumps({'CFBundleIdentifier':'com.softmax.app'}))
            def command(*args, **kwargs):
                calls.append(tuple(map(str,args)))
                return plistlib.dumps(profile).decode() if args[:3]==('security','cms','-D') else ''
            with patch.dict(os.environ, {'PROVISIONING_PROFILE':base64.b64encode(b'fixture-cms').decode()}), \
                 patch.object(release,'IDENTITY',hashlib.sha1(certificate).hexdigest().upper()), \
                 patch.object(release,'run',side_effect=command):
                release.sign_tree(app,'identity','developer-id')
            signatures=[c for c in calls if '--sign' in c]
            self.assertEqual([c[-1] for c in signatures],[str(binary),str(framework),str(app)])
            self.assertTrue(all('--timestamp' in c and 'runtime' in c for c in signatures))
            self.assertTrue(all('--deep' not in c for c in signatures))
            self.assertEqual(sum('--entitlements' in c for c in signatures),1)
            self.assertIn('--strict',calls[-1])

    def test_release_requires_both_runtime_and_mcp_universal_helpers(self):
        # Portable policy proof, not an actual universal Mach-O/signature proof.
        names = ('softmax-hub-link', 'cogletd', 'coglet-hub', 'SoftmaxOverlayWorker', 'SoftmaxBrowserHost', 'SoftmaxMCPHost')
        self.assertEqual(release.HELPERS, names)
        with tempfile.TemporaryDirectory() as d:
            app = Path(d)/'Softmax.app'
            helpers = app/'Contents/Helpers'
            helpers.mkdir(parents=True)
            for name in names:
                (helpers/name).write_bytes(b'fixture')
                (helpers/name).chmod(0o755)
            with patch.object(release, 'run', return_value='engine=wamr test') as command:
                release.verify_helpers(app)
                architecture_checks = [c.args for c in command.call_args_list if c.args[0] == 'lipo']
                self.assertEqual(len(architecture_checks), len(names)*2)
                self.assertEqual({(str(c[1]), c[3]) for c in architecture_checks},
                                 {(str(helpers/name), arch) for name in names for arch in ('arm64', 'x86_64')})
            for name in names:
                saved = (helpers/name).read_bytes()
                (helpers/name).unlink()
                with patch.object(release, 'run', return_value='engine=wamr test'):
                    with self.assertRaisesRegex(RuntimeError, name):
                        release.verify_helpers(app)
                (helpers/name).write_bytes(saved)
                (helpers/name).chmod(0o755)

    def test_developer_id_signing_refuses_missing_keychain_profile(self):
        with tempfile.TemporaryDirectory() as d:
            app=Path(d)/'Softmax.app'; (app/'Contents').mkdir(parents=True)
            with patch.dict(os.environ, {}, clear=True), patch.object(release,'run') as command:
                with self.assertRaisesRegex(ValueError, 'provisioning profile'):
                    release.sign_tree(app,'identity','developer-id')
                command.assert_not_called()

    def test_developer_id_embeds_profile_and_authorized_private_app_identity(self):
        with tempfile.TemporaryDirectory() as d:
            app=Path(d)/'Softmax.app'; (app/'Contents').mkdir(parents=True)
            (app/'Contents/Info.plist').write_bytes(plistlib.dumps({'CFBundleIdentifier':'com.softmax.app'}))
            certificate=b'test-certificate-not-a-real-credential'
            profile={'ExpirationDate':datetime.datetime.now()+datetime.timedelta(days=1),
                     'TeamIdentifier':[release.TEAM], 'ApplicationIdentifierPrefix':[release.TEAM],
                     'DeveloperCertificates':[certificate],
                     'Entitlements':{'com.apple.application-identifier':release.TEAM+'.com.softmax.app',
                                     'com.apple.developer.team-identifier':release.TEAM}}
            signed=[]
            def command(*args, **kwargs):
                if args[:3]==('security','cms','-D'): return plistlib.dumps(profile).decode()
                if '--entitlements' in args:
                    signed.append(plistlib.loads(Path(args[args.index('--entitlements')+1]).read_bytes()))
                return ''
            with patch.dict(os.environ, {'PROVISIONING_PROFILE':base64.b64encode(b'test-cms').decode()}), \
                 patch.object(release,'IDENTITY',hashlib.sha1(certificate).hexdigest().upper()), \
                 patch.object(release,'run',side_effect=command):
                release.sign_tree(app,'identity','developer-id')
            self.assertTrue((app/'Contents/embedded.provisionprofile').is_file(), 'Signed Keychain identity needs embedded authorization')
            self.assertEqual((app/'Contents/embedded.provisionprofile').read_bytes(),b'test-cms')
            self.assertEqual(signed[0]['com.apple.application-identifier'],release.TEAM+'.com.softmax.app')
            self.assertEqual(signed[0]['com.apple.developer.team-identifier'],release.TEAM)
            self.assertNotIn('keychain-access-groups',signed[0])
            # Every restriction is independent: refuse before signing when its
            # authorized identity, team, certificate, or lifetime is unsuitable.
            import copy
            invalid=[]
            for key,value in [('TeamIdentifier',['OTHER']),('ApplicationIdentifierPrefix',['OTHER']),
                              ('DeveloperCertificates',[b'wrong-cert']),
                              ('ExpirationDate',datetime.datetime(2000,1,1))]:
                bad=copy.deepcopy(profile);bad[key]=value;invalid.append(bad)
            for key in ('com.apple.application-identifier','com.apple.developer.team-identifier'):
                bad=copy.deepcopy(profile);bad['Entitlements'][key]='OTHER';invalid.append(bad)
            for bad in invalid:
                with self.subTest(profile=bad), \
                     patch.dict(os.environ, {'PROVISIONING_PROFILE':base64.b64encode(b'test-cms').decode()}), \
                     patch.object(release,'run',return_value=plistlib.dumps(bad).decode()) as commands:
                    with self.assertRaisesRegex(ValueError,'Unexpected or expired'):
                        release.sign_tree(app,'identity','developer-id')
                    self.assertEqual(commands.call_count,1, 'Invalid authorization must fail before codesign')

    def test_adhoc_proof_never_installs_restricted_identity(self):
        with tempfile.TemporaryDirectory() as d:
            app=Path(d)/'Softmax.app';(app/'Contents').mkdir(parents=True)
            captured=[]
            def command(*args, **kwargs):
                if '--entitlements' in args:
                    captured.append(plistlib.loads(Path(args[args.index('--entitlements')+1]).read_bytes()))
                return ''
            with patch.dict(os.environ, {'PROVISIONING_PROFILE':'not-used-in-proof'}), patch.object(release,'run',side_effect=command):
                release.sign_tree(app,'-','adhoc')
            self.assertNotIn('com.apple.application-identifier',captured[0])
            self.assertNotIn('com.apple.developer.team-identifier',captured[0])
            self.assertFalse((app/'Contents/embedded.provisionprofile').exists())

    def test_minimal_entitlements(self):
        ent=plistlib.loads((SCRIPTS.parent/'release.entitlements').read_bytes())
        self.assertEqual(set(ent),{'com.apple.security.device.audio-input','com.apple.security.network.client','com.apple.security.network.server'})
        self.assertTrue(all(ent.values()))

    def test_sparkle_seed_format_and_production_key_pin(self):
        from types import SimpleNamespace
        with patch.dict(os.environ,{'OPENSSL':'openssl','SPARKLE_PRIVATE_KEY':base64.b64encode(bytes(32)).decode()}):
            result=SimpleNamespace(stdout=b'public-der-prefix'+base64.b64decode(PUBLIC_KEY))
            with patch.object(release.subprocess,'run',return_value=result):
                private,public=release.prepare_sparkle_key('developer-id')
                self.assertEqual(len(base64.b64decode(private)),32)
                self.assertEqual(public,PUBLIC_KEY)
            with patch.object(release.subprocess,'run',return_value=SimpleNamespace(stdout=bytes(44))):
                with self.assertRaises(ValueError): release.prepare_sparkle_key('developer-id')
        with patch.dict(os.environ,{'SPARKLE_PRIVATE_KEY':base64.b64encode(bytes(64)).decode()}):
            with self.assertRaises(ValueError): release.prepare_sparkle_key('adhoc')

    def test_isolated_acceptance_keeps_upstream_preference_and_production_trust(self):
        # This guards our integration, not Sparkle's implementation or installed
        # update behavior. The native acceptance card exercises the actual route.
        app = SCRIPTS.parent
        info = plistlib.loads((app / 'Info.plist').read_bytes())
        self.assertEqual(info['SUPublicEDKey'], PUBLIC_KEY)
        self.assertEqual(info['SUFeedURL'],
                         'https://github.com/softmax-universe/coglet/releases/download/softmax-mac-updates/appcast.xml')
        updater = (app / 'Sources/SoftmaxApp/Updates.swift').read_text()
        self.assertIn('SoftmaxReleaseChannel', updater)
        self.assertIn('== "developer-id"', updater)
        self.assertIn('startingUpdater: false', updater)
        self.assertIn('if enabled { controller.startUpdater() }', updater)
        self.assertNotIn('clearFeedURLFromUserDefaults', updater)
        self.assertNotIn('feedURLString', updater)
        self.assertNotIn('setFeedURL', updater)
        self.assertNotIn('SUFeedURL', updater)
        workflow = (app.parents[1] / '.github/workflows/softmax-mac-release.yml').read_text()
        self.assertIn("!contains(github.ref_name, '-rc') && !contains(github.ref_name, '-beta')", workflow)
        doc = (app.parents[1] / 'docs/releasing-softmax-mac.md').read_text()
        self.assertIn('defaults write com.softmax.app SUFeedURL -string', doc)
        self.assertIn('defaults delete com.softmax.app SUFeedURL', doc)
        self.assertIn('"$backup/previous"', doc)
        self.assertIn('"$backup/existed"', doc)

    def test_overlay_helper_signing_is_hardened_and_jit_is_helper_only(self):
        with tempfile.TemporaryDirectory() as d:
            app = Path(d)/'Softmax.app'
            helper = app/'Contents/Helpers/SoftmaxOverlayWorker'
            helper.parent.mkdir(parents=True)
            helper.write_bytes(b'\xcf\xfa\xed\xfe\0')
            calls = []
            with patch.object(release, 'run', side_effect=lambda *a, **k: calls.append(tuple(map(str, a))) or ''):
                release.sign_tree(app, '-', 'adhoc')
            signed = [c for c in calls if '--sign' in c]
            worker = next(c for c in signed if c[-1] == str(helper))
            self.assertIn('runtime', worker)
            self.assertEqual(worker[worker.index('--identifier')+1], 'com.softmax.overlay-worker')
            self.assertEqual(plistlib.loads((SCRIPTS.parent/'OverlayWorker/worker.entitlements').read_bytes()),
                             {'com.apple.security.cs.allow-jit': True})
            self.assertNotIn('com.apple.security.cs.allow-jit',
                             plistlib.loads((SCRIPTS.parent/'release.entitlements').read_bytes()))

    def test_overlay_signature_readback_rejects_identity_entitlements_and_runtime_drift(self):
        from types import SimpleNamespace
        import copy
        worker = {'Identifier': 'com.softmax.overlay-worker', 'TeamIdentifier': release.TEAM,
                  'CodeDirectory v': '20500 size=123 flags=0x10000(runtime)'}
        outer = {'Identifier': 'com.softmax.app', 'TeamIdentifier': release.TEAM}
        ent = {'com.apple.security.cs.allow-jit': True}
        def result(fields, values):
            return SimpleNamespace(stdout=plistlib.dumps(values),
                stderr='\n'.join(k+'='+v for k,v in fields.items()).encode())
        with patch.object(release.subprocess, 'run', side_effect=[result(worker, ent), result(outer, {})]):
            release.verify_overlay_signing(Path('Softmax.app'), 'developer-id')
        cases = []
        for key, value in [('Identifier', 'wrong'), ('TeamIdentifier', 'OTHER'), ('CodeDirectory v', '20500 flags=0x0(none)')]:
            bad = copy.deepcopy(worker); bad[key] = value
            cases.append((bad, ent, outer, {}))
        cases.extend([(worker, {}, outer, {}), (worker, {**ent, 'extra': True}, outer, {}),
                      (worker, ent, outer, ent), (worker, ent, {**outer, 'TeamIdentifier': 'OTHER'}, {})])
        for fields, values, app_fields, app_values in cases:
            with self.subTest(fields=fields, values=values, app_values=app_values), patch.object(
                release.subprocess, 'run', side_effect=[result(fields, values), result(app_fields, app_values)]):
                with self.assertRaisesRegex(RuntimeError, 'signing policy mismatch'):
                    release.verify_overlay_signing(Path('Softmax.app'), 'developer-id')

    def test_notary_rejection_is_fatal(self):
        with patch.object(release,'run',side_effect=['{"id":"test-rejection","status":"Invalid"}',None]):
            with self.assertRaises(RuntimeError): release.notarize(Path('app.zip'),Path('temp'))

if __name__=='__main__': unittest.main()
