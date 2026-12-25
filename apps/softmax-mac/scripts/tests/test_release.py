import base64
import contextlib
import datetime
import hashlib
import io
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

SCRIPTS=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(SCRIPTS))
from release_policy import (
    appcast_build, next_rc_tag,
    JIT, PUBLIC_KEY, SPARKLE, UPDATE_POLICY, configure_bundle, require_mode,
    signing_targets, validate_appcast, version_for_tag,
)
import release
from browser_host_features import EXPECTED as BROWSER_FEATURES

def macho(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(bytes.fromhex('cffaedfe') + b'fixture')
    path.chmod(0o755)
    return path


def app_fixture(directory):
    app = Path(directory).resolve()/'Softmax.app'
    macho(app/'Contents/MacOS/Softmax')
    (app/'Contents/Info.plist').write_bytes(plistlib.dumps({
        'CFBundleIdentifier': 'com.softmax.app', 'CFBundleExecutable': 'Softmax',
    }))
    return app


def sparkle_fixture(app):
    framework = app/'Contents/Frameworks/Sparkle.framework'
    version = framework/'Versions/B'
    main = macho(version/'Sparkle')
    resources = version/'Resources'
    resources.mkdir()
    (resources/'Info.plist').write_bytes(plistlib.dumps({
        'CFBundleIdentifier': 'org.sparkle-project.Sparkle', 'CFBundleExecutable': 'Sparkle',
    }))
    (framework/'Versions/Current').symlink_to('B')
    (framework/'Resources').symlink_to('Versions/Current/Resources')
    (framework/'Sparkle').symlink_to('Versions/Current/Sparkle')
    installer = version/'XPCServices/Installer.xpc'
    installer_main = macho(installer/'Contents/MacOS/Installer')
    (installer/'Contents/Info.plist').write_bytes(plistlib.dumps({
        'CFBundleIdentifier': 'org.sparkle-project.Installer', 'CFBundleExecutable': 'Installer',
    }))
    autoupdate = macho(version/'Autoupdate')
    return framework, main, installer, installer_main, autoupdate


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
            info.write_bytes(plistlib.dumps({**UPDATE_POLICY, 'SUPublicEDKey':PUBLIC_KEY}))
            configure_bundle(app,'1.2.3',17,'developer-id')
            value=plistlib.loads(info.read_bytes())
            self.assertEqual(value['CFBundleVersion'],'17')
            self.assertEqual(value['SoftmaxReleaseChannel'],'developer-id')
            with self.assertRaises(ValueError): configure_bundle(app,'1.2.3',17,'developer-id','proof-key')
            configure_bundle(app,'1.2.3',17,'adhoc','proof-key')
            self.assertEqual(plistlib.loads(info.read_bytes())['SUPublicEDKey'],'proof-key')
            info.write_bytes(plistlib.dumps({**UPDATE_POLICY, 'SUPublicEDKey':'wrong'}))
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
            self.assertEqual(appcast_build(xml),4)
            ET.SubElement(channel,'item'); save()
            with self.assertRaises(ValueError): validate_appcast(xml,dmg,'1.0.0',4,prefix)
            enc.set(SPARKLE+'version','5'); save()
            with self.assertRaises(ValueError): appcast_build(xml)

    def test_bundle_configuration_rejects_each_disabled_verification_control(self):
        with tempfile.TemporaryDirectory() as directory:
            app = app_fixture(directory)
            info = app/'Contents/Info.plist'
            for key, mutant in (
                ('SURequireSignedFeed', False), ('SUVerifyUpdateBeforeExtraction', False),
                ('SUSignedFeedFailureExpirationInterval', 60),
                ('SUFeedURL', 'https://other.test/feed.xml'),
            ):
                with self.subTest(key=key):
                    info.write_bytes(plistlib.dumps({**UPDATE_POLICY, 'SUPublicEDKey': PUBLIC_KEY, key: mutant}))
                    with self.assertRaisesRegex(ValueError, key):
                        configure_bundle(app, '1.0.0', 2, 'developer-id')

    def test_inside_out_signing_skips_main_executable_aliases_and_reads_back_all_targets(self):
        with tempfile.TemporaryDirectory() as directory:
            app = app_fixture(directory)
            main_alias = app/'Contents/MacOS/Softmax'
            outer_main = main_alias.with_name('Softmax-real')
            main_alias.rename(outer_main)
            main_alias.symlink_to(outer_main.name)
            framework, main, installer, installer_main, autoupdate = sparkle_fixture(app)
            helper = macho(app/'Contents/Helpers/SoftmaxBrowserHost')
            worker = macho(app/'Contents/Helpers/SoftmaxOverlayWorker')
            impostor = macho(app/'Contents/MacOS/SoftmaxOverlayWorker')
            # A bare helper alias should never get an additional signature.
            helper.with_name('browser-alias').symlink_to(helper.name)
            calls = []
            with patch.object(release, 'run', side_effect=lambda *a, **k: calls.append(a) or ''), \
                 patch.object(release, 'verify_signature') as verify:
                release.sign_tree(app, '-', 'adhoc')
            signed = [call for call in calls if '--sign' in call]
            paths = [call[-1] for call in signed]
            self.assertCountEqual(paths, [autoupdate, installer, framework, helper, worker, impostor, app])
            self.assertLess(paths.index(installer), paths.index(framework))
            self.assertLess(paths.index(autoupdate), paths.index(framework))
            self.assertEqual(paths[-1], app)
            self.assertTrue(all('runtime' in call and '--timestamp=none' in call for call in signed))
            self.assertTrue(all('--deep' not in call for call in signed))
            self.assertEqual(calls[-1], ('codesign', '--verify', '--deep', '--strict', '--verbose=2', app))
            self.assertEqual([call.args[0] for call in verify.call_args_list], paths)
            readbacks = {call.args[0]: call.args for call in verify.call_args_list}
            self.assertEqual(readbacks[app][1], outer_main)
            self.assertEqual(readbacks[framework][1], main)
            self.assertEqual(readbacks[installer][1], installer_main)
            self.assertEqual(readbacks[worker][-1], JIT)
            self.assertEqual(readbacks[impostor][-1], {})
            self.assertEqual(readbacks[helper][-2], 'com.softmax.browser-host')

    def test_signing_with_aliased_temporary_root_preserves_jit_boundary(self):
        # macOS /var -> /private/var must not change the inventory or policy.
        with tempfile.TemporaryDirectory() as directory:
            real = Path(directory).resolve()/'real'
            real.mkdir()
            alias = real.with_name('alias')
            alias.symlink_to(real, target_is_directory=True)
            app = app_fixture(alias)
            self.assertEqual(app, real/'Softmax.app')
            worker = macho(app/'Contents/Helpers/SoftmaxOverlayWorker')
            impostor = macho(app/'Contents/MacOS/SoftmaxOverlayWorker')
            with patch.object(release, 'run'), patch.object(release, 'verify_signature') as verify:
                release.sign_tree(alias/'Softmax.app', '-', 'adhoc')
            policies = {call.args[0]: call.args[-1] for call in verify.call_args_list}
            self.assertEqual(set(policies), {app, worker, impostor})
            self.assertEqual(policies[worker], JIT)
            self.assertEqual(policies[impostor], {})
            self.assertEqual(policies[app], release.OUTER_ENTITLEMENTS)

    def test_main_executable_alias_cannot_escape_its_bundle(self):
        with tempfile.TemporaryDirectory() as directory:
            app = app_fixture(directory)
            main = app/'Contents/MacOS/Softmax'
            main.unlink()
            external = macho(Path(directory)/'outside')
            main.symlink_to(external)
            with self.assertRaisesRegex(ValueError, 'Invalid Mach-O'):
                signing_targets(app)

    def test_release_requires_both_runtime_and_mcp_universal_helpers(self):
        # Portable policy proof, not an actual universal Mach-O/signature proof.
        names = ('softmax-hub-link', 'cogletd', 'coglet-router-receiver', 'coglet-hub', 'coglet-browser-host', 'SoftmaxOverlayWorker', 'SoftmaxBrowserHost', 'SoftmaxMCPHost')
        self.assertEqual(release.HELPERS, names)
        with tempfile.TemporaryDirectory() as d:
            app = Path(d)/'Softmax.app'
            helpers = app/'Contents/Helpers'
            helpers.mkdir(parents=True)
            for name in names:
                macho(helpers/name)
            def features(*args, **kwargs):
                if args[0] == '/usr/bin/arch':
                    return ('engine=wamr device=true validator=coglet-runtime-git-validator'
                            if Path(args[2]).name == 'coglet-router-receiver' else json.dumps(BROWSER_FEATURES))
                return 'engine=wamr test'
            with patch.object(release, 'run', side_effect=features) as command:
                release.verify_helpers(app)
                architecture_checks = [c.args for c in command.call_args_list if c.args[0] == 'lipo']
                self.assertEqual(len(architecture_checks), len(names)*2)
                self.assertEqual({(str(c[1]), c[3]) for c in architecture_checks},
                                 {(str(helpers/name), arch) for name in names for arch in ('arm64', 'x86_64')})
                self.assertEqual([c.args[1] for c in command.call_args_list if c.args[0] == '/usr/bin/arch'],
                                 ['-arm64', '-arm64', '-x86_64', '-x86_64'])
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
            app = app_fixture(d)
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
                 patch.object(release,'run',side_effect=command), patch.object(release,'verify_signature'):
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
            app = app_fixture(d)
            captured=[]
            def command(*args, **kwargs):
                if '--entitlements' in args:
                    captured.append(plistlib.loads(Path(args[args.index('--entitlements')+1]).read_bytes()))
                return ''
            with patch.dict(os.environ, {'PROVISIONING_PROFILE':'not-used-in-proof'}), patch.object(release,'run',side_effect=command), patch.object(release,'verify_signature'):
                release.sign_tree(app,'-','adhoc')
            self.assertNotIn('com.apple.application-identifier',captured[0])
            self.assertNotIn('com.apple.developer.team-identifier',captured[0])
            self.assertFalse((app/'Contents/embedded.provisionprofile').exists())

    def test_minimal_entitlements(self):
        ent=plistlib.loads((SCRIPTS.parent/'release.entitlements').read_bytes())
        self.assertEqual(set(ent),{'com.apple.security.device.audio-input','com.apple.security.device.camera','com.apple.security.automation.apple-events','com.apple.security.personal-information.calendars','com.apple.security.network.client','com.apple.security.network.server'})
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

    def test_feed_branch_replaces_builds_but_never_moves_back(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d); remote = root/'remote.git'; checkout = root/'checkout'
            git = lambda *a, cwd=checkout: subprocess.run(
                ('git', *a), cwd=cwd, check=True, capture_output=True, text=True).stdout
            git('init', '--bare', str(remote), cwd=root); git('init', str(checkout), cwd=root)
            git('remote', 'add', 'origin', str(remote))
            def publish(channel, build, cwd=checkout):
                feed = root/'appcast.xml'
                # CRLF proves the signed bytes are stored unfiltered.
                feed.write_bytes(f'<rss xmlns:sparkle="{SPARKLE[1:-1]}"><channel><item>\r\n'
                    f'<sparkle:version>{build}</sparkle:version><enclosure/></item></channel></rss>'.encode())
                result = subprocess.run(['bash', str(SCRIPTS/'publish-feed.sh'), channel, str(feed)],
                                        cwd=cwd, capture_output=True, text=True)
                return result.returncode, feed.read_bytes()
            def served(channel):
                return subprocess.run(('git', 'show', f'softmax-mac-updates:{channel}/appcast.xml'),
                                      cwd=remote, check=True, capture_output=True).stdout
            code, first = publish('preview', 9); self.assertEqual((code, served('preview')), (0, first))
            code, second = publish('preview', 10); self.assertEqual((code, served('preview')), (0, second))
            code, _ = publish('preview', 9); self.assertEqual((code, served('preview')), (0, second))
            nested = checkout/'nested'; nested.mkdir()
            code, _ = publish('preview', 9, nested); self.assertEqual((code, served('preview')), (0, second))
            code, stable = publish('stable', 9); self.assertEqual((code, served('stable')), (0, stable))
            self.assertEqual(served('preview'), second)
            self.assertNotEqual(publish('nightly', 11)[0], 0)
            self.assertEqual(git('status', '--porcelain'), '')
            self.assertEqual(git('rev-list', '--count', 'softmax-mac-updates', cwd=remote).strip(), '3')
            shutil.rmtree(remote); self.assertNotEqual(publish('preview', 11)[0], 0)

    def test_isolated_acceptance_keeps_upstream_preference_and_production_trust(self):
        # This guards our integration, not Sparkle's implementation or installed
        # update behavior. The native acceptance card exercises the actual route.
        app = SCRIPTS.parent
        info = plistlib.loads((app / 'Info.plist').read_bytes())
        self.assertEqual(info['SUPublicEDKey'], PUBLIC_KEY)
        self.assertEqual(info['SUFeedURL'],
                         'https://raw.githubusercontent.com/softmax-universe/coglet/refs/heads/softmax-mac-updates/stable/appcast.xml')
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
        self.assertIn("!contains(inputs.tag, '-rc') && !contains(inputs.tag, '-beta')", workflow)
        # The signing keys: only in the job whose environment GitHub gives to main alone.
        before, release_job = workflow.split('\n  release:\n')
        self.assertIn('    environment: softmax-mac-release\n', release_job)
        self.assertNotIn('secrets.', before)
        self.assertNotIn('    tags:', before)
        self.assertIn("run-name: ${{ inputs.tag && format('Release {0}', inputs.tag)", before)
        stable, preview = (workflow.index(f'publish-feed.sh {channel} ') for channel in ('stable', 'preview'))
        # A preview failure must never keep a stable release from its feed.
        self.assertLess(stable, preview)
        self.assertNotIn('gh release upload', workflow)  # published releases are locked
        doc = (app.parents[1] / 'docs/releasing-softmax-mac.md').read_text()
        self.assertIn('defaults write com.softmax.app SUFeedURL -string', doc)
        self.assertIn('defaults delete com.softmax.app SUFeedURL', doc)
        self.assertIn('"$backup/previous"', doc)
        self.assertIn('"$backup/existed"', doc)

    def test_next_rc_orders_numerically_and_follows_a_stable_release(self):
        tag = 'refs/tags/softmax-mac-v'
        self.assertEqual(next_rc_tag([tag+'0.0.1-rc9\n', tag+'0.0.1-rc29\n', tag+'0.0.1-beta40']),
                         'softmax-mac-v0.0.1-rc30')
        self.assertEqual(next_rc_tag([tag+'0.0.1-rc30', tag+'0.0.1']), 'softmax-mac-v0.0.2-rc1')
        self.assertEqual(next_rc_tag([tag+'0.9.0-rc3', tag+'0.10.0-rc1']), 'softmax-mac-v0.10.0-rc2')
        with self.assertRaises(ValueError): next_rc_tag(['refs/tags/v0.0.1-rc5'])

    def test_cut_needs_an_unreleased_main_commit_with_a_full_mac_run(self):
        jobs = 'macos-swift-packages macos-snapshots macos-runtime-conformance macos-app-release'
        with tempfile.TemporaryDirectory() as d:
            repo = Path(d) / 'repo'
            (repo / '.github/workflows').mkdir(parents=True)

            def git(*args):
                return subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@t', *args],
                                      cwd=repo, check=True, capture_output=True, text=True).stdout.strip()

            def commit(path, text):
                (repo / path).write_text(text)
                git('add', '-A'); git('commit', '-qm', text)
                return git('rev-parse', 'HEAD')

            git('init', '-q', '-b', 'main')
            older = commit('app', '1')
            released = commit('app', '2')
            git('tag', 'softmax-mac-v0.0.1-rc1')
            before_workflow = commit('app', '3')
            tested = commit('.github/workflows/w.yml', '4')
            main = commit('app', '5')
            git('checkout', '-q', '-b', 'side', tested)
            side = commit('app', '6')
            gh = Path(d) / 'gh'
            gh.write_text('#!/bin/bash\n[[ -z "$GH_FAILS" ]] || exit 1\ncase "$2" in */softmax-mac-release.yml/runs*) echo "$RECENT";; */jobs*) echo "$JOBS";; *) echo "$RUNS";; esac\n')
            gh.chmod(0o755)

            def check(sha=tested, runs='7', passed=jobs, actor='someone', recent='', gh_fails=''):
                env = {**os.environ, 'PATH': f'{d}:{os.environ["PATH"]}', 'GITHUB_REPOSITORY': 'o/r',
                       'RUNS': runs, 'JOBS': passed, 'ACTOR': actor, 'RECENT': recent,
                       'GH_FAILS': gh_fails}
                done = subprocess.run(['bash', SCRIPTS/'check-cut-commit.sh', sha, main],
                                      cwd=repo, env=env, capture_output=True, text=True)
                return done.returncode, done.stdout, done.stderr

            self.assertEqual(check()[:2], (0, f'commit={tested}\n'))
            self.assertEqual(check(sha=main)[0], 0)
            self.assertEqual(check(recent='softmax-mac-v0.0.1-rc2')[0], 0)  # people have no daily limit
            self.assertEqual(check(actor='app[bot]')[0], 0)
            self.assertNotEqual(check(actor='app[bot]', gh_fails='1')[0], 0)
            for refused, reason in (({'sha': tested[:8]}, 'full commit SHA'), ({'sha': side}, 'not on main'),
                                    ({'sha': released}, 'already released'), ({'sha': older}, 'already released'),
                                    ({'sha': before_workflow}, 'workflow files changed'),
                                    ({'actor': 'app[bot]', 'recent': 'softmax-mac-v0.0.1-rc2'}, 'one release in 24 hours'),
                                    ({'runs': ''}, 'no passing full Mac run'),
                                    ({'passed': jobs.replace('macos-snapshots ', '')}, 'no passing full Mac run')):
                with self.subTest(refused):
                    code, out, err = check(**refused)
                    self.assertEqual((code, out), (1, ''))
                    self.assertIn(reason, err)

    def test_only_a_release_tag_on_main_may_be_signed(self):
        with tempfile.TemporaryDirectory() as d:
            def git(*args):
                return subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@t', '-c', 'commit.gpgsign=false', *args],
                                      cwd=d, check=True, capture_output=True, text=True).stdout.strip()
            git('init', '-q', '-b', 'main')
            git('commit', '-q', '--allow-empty', '-m', 'one')
            tagged = git('rev-parse', 'HEAD')
            git('tag', 'softmax-mac-v0.0.1-rc2')
            git('tag', 'v1.0.0')
            git('tag', 'softmax-mac-v0.0.1')
            git('commit', '-q', '--allow-empty', '-m', 'two')
            main = git('rev-parse', 'HEAD')
            git('checkout', '-q', '-b', 'side')
            git('commit', '-q', '--allow-empty', '-m', 'three')
            git('tag', 'softmax-mac-v0.0.1-rc3')

            def check(tag='softmax-mac-v0.0.1-rc2', actor='someone'):
                done = subprocess.run(['bash', SCRIPTS/'check-release-tag.sh', tag, main], cwd=d,
                                      env={**os.environ, 'ACTOR': actor}, capture_output=True, text=True)
                return done.returncode, done.stdout, done.stderr

            self.assertEqual(check()[:2], (0, f'commit={tagged}\n'))
            self.assertEqual(check(actor='github-actions[bot]')[0], 0)  # the cut
            self.assertEqual(check(tag='softmax-mac-v0.0.1')[0], 0)
            for refused, reason in (({'tag': 'v1.0.0'}, 'expected softmax-mac-v'),
                                    ({'tag': 'softmax-mac-v0.0.1-rc4'}, 'no such tag'),
                                    ({'tag': 'softmax-mac-v0.0.1-rc3'}, 'not on main'),
                                    ({'tag': 'softmax-mac-v0.0.1', 'actor': 'github-actions[bot]'}, 'only a person'),
                                    ({'actor': 'app[bot]'}, 'only release with cut_rc')):
                with self.subTest(refused):
                    code, out, err = check(**refused)
                    self.assertEqual((code, out), (1, ''))
                    self.assertIn(reason, err)

    def test_overlay_helper_signing_is_hardened_and_jit_is_helper_only(self):
        with tempfile.TemporaryDirectory() as d:
            app = app_fixture(d)
            helper = macho(app/'Contents/Helpers/SoftmaxOverlayWorker')
            calls = []
            with patch.object(release, 'run', side_effect=lambda *a, **k: calls.append(tuple(map(str, a))) or ''), \
                 patch.object(release, 'verify_signature'):
                release.sign_tree(app, '-', 'adhoc')
            signed = [c for c in calls if '--sign' in c]
            worker = next(c for c in signed if c[-1] == str(helper))
            self.assertIn('runtime', worker)
            self.assertEqual(worker[worker.index('--identifier')+1], 'com.softmax.overlay-worker')
            self.assertEqual(plistlib.loads((SCRIPTS.parent/'OverlayWorker/worker.entitlements').read_bytes()),
                             {'com.apple.security.cs.allow-jit': True})
            self.assertNotIn('com.apple.security.cs.allow-jit',
                             plistlib.loads((SCRIPTS.parent/'release.entitlements').read_bytes()))

    def test_entitlement_readback_accepts_plain_and_exact_codesign_blob_framing(self):
        # codesign(1): --entitlements - may retain the binary blob header.
        for fmt in (plistlib.FMT_XML, plistlib.FMT_BINARY):
            for expected in ({}, JIT):
                payload = plistlib.dumps(expected, fmt=fmt)
                blob = bytes.fromhex('fade7171') + (len(payload) + 8).to_bytes(4, 'big') + payload
                for output in (payload, blob):
                    with self.subTest(fmt=fmt, expected=expected, framed=output == blob):
                        self.assertEqual(release.parse_entitlements(output), expected)
        self.assertEqual(release.parse_entitlements(b''), {})

    def test_entitlement_readback_rejects_malformed_or_unknown_nonempty_output(self):
        payload = plistlib.dumps(JIT)
        header = bytes.fromhex('fade7171')
        blob = header + (len(payload) + 8).to_bytes(4, 'big') + payload
        invalid = (
            b' \n', b'warning: diagnostic\n' + payload, b'junk' + payload,
            header, header + b'\x00\x00\x00', header + (8).to_bytes(4, 'big'),
            header + (7).to_bytes(4, 'big') + payload,
            header + (len(payload)).to_bytes(4, 'big') + payload,
            blob[:-1], blob + b'junk', blob + blob,
            bytes.fromhex('fade7172') + blob[4:],
            header + (12).to_bytes(4, 'big') + b'junk',
            payload + b'junk', plistlib.dumps(['not a dictionary']),
            plistlib.dumps(['not a dictionary'], fmt=plistlib.FMT_BINARY),
        )
        for output in invalid:
            with self.subTest(output=output), self.assertRaises(ValueError):
                release.parse_entitlements(output)

    @unittest.skipUnless(sys.platform == 'darwin', 'requires native codesign')
    def test_native_entitlement_readback_uses_machine_readable_xml(self):
        # Modern codesign defaults to a human-readable [Dict] display, not a
        # plist. Exercise the real command on disposable code, never the app.
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory)/'SoftmaxOverlayWorker'
            shutil.copyfile('/usr/bin/true', executable)
            executable.chmod(0o755)
            entitlements = Path(directory)/'worker.plist'
            entitlements.write_bytes(plistlib.dumps(JIT))
            subprocess.run(['codesign', '--force', '--sign', '-', '--options', 'runtime',
                            '--timestamp=none', '--identifier', 'com.softmax.overlay-worker',
                            '--entitlements', str(entitlements), str(executable)], check=True)
            release.verify_signature(executable, executable, '-', None,
                                     'com.softmax.overlay-worker', JIT)

    def test_signature_readback_checks_every_slice_and_the_pinned_leaf(self):
        from types import SimpleNamespace
        details = ('Identifier=com.softmax.overlay-worker\n'
                   f'TeamIdentifier={release.TEAM}\n'
                   'CodeDirectory v=20500 size=123 flags=0x10000(runtime)\n')
        worker = Path('SoftmaxOverlayWorker')

        def result(signature=details, entitlements=JIT, framed=False, fmt=plistlib.FMT_XML):
            output = plistlib.dumps(entitlements, fmt=fmt)
            if framed:
                output = bytes.fromhex('fade7171') + (len(output) + 8).to_bytes(4, 'big') + output
            return SimpleNamespace(stdout=output, stderr=signature.encode())

        def verify(*slices):
            with patch.object(release, 'run', side_effect=['', 'arm64 x86_64']) as run, \
                 patch.object(release.subprocess, 'run', side_effect=slices) as display:
                release.verify_signature(worker, worker, release.IDENTITY, release.TEAM,
                                         'com.softmax.overlay-worker', JIT)
                self.assertIn(f'=anchor apple generic and certificate leaf = H"{release.IDENTITY}"',
                              run.call_args_list[0].args)
                self.assertEqual([call.args[0][3] for call in display.call_args_list], ['arm64', 'x86_64'])
                self.assertTrue(all('--xml' in call.args[0] for call in display.call_args_list),
                                'codesign must emit a plist, not its default human-readable display')

        verify(result(), result())
        verify(result(framed=True), result(framed=True, fmt=plistlib.FMT_BINARY))
        mutants = [
            result(details.replace('com.softmax.overlay-worker', 'other')),
            result(details.replace(release.TEAM, 'WRONGTEAM')),
            result(details.replace('0x10000(runtime)', '0x0(none)')),
            result(details + 'Signature=adhoc\n'),
            result(entitlements={}),
            result(entitlements={**JIT, 'unexpected': True}),
            result(entitlements={}, framed=True),
            result(entitlements={**JIT, 'unexpected': True}, framed=True),
        ]
        for mutant in mutants:
            with self.subTest(mutant=mutant), self.assertRaisesRegex(RuntimeError, r'Signing policy mismatch.*x86_64'):
                verify(result(), mutant)

    def test_credentials_are_not_inherited_or_echoed_by_failed_tools(self):
        secret = 'fake-secret-that-must-not-reach-the-log'
        environment = {name: secret for name in release.SECRET_ENV}
        out, err = io.StringIO(), io.StringIO()
        with patch.dict(os.environ, environment), contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(release.run(sys.executable, '-c',
                'import os; print("SPARKLE_PRIVATE_KEY" in os.environ)', capture=True).strip(), 'False')
            with self.assertRaises(RuntimeError):
                release.run(sys.executable, '-c',
                    'import sys; print(sys.stdin.read(), file=sys.stderr); sys.exit(1)',
                    input=secret, sensitive=True)
        self.assertNotIn(secret, out.getvalue() + err.getvalue())

    def test_signed_feed_verifies_real_bytes_and_rejects_cryptographic_mutants(self):
        openssl = os.environ.get('OPENSSL') or shutil.which('openssl')
        if not openssl or not subprocess.check_output([openssl, 'version']).startswith(b'OpenSSL 3.'):
            self.skipTest('OpenSSL 3 is needed for the Ed25519 fixture')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            key, content, signature, feed = (root/name for name in ('key.der', 'content', 'sig', 'appcast.xml'))
            key.write_bytes(bytes.fromhex('302e020100300506032b657004220420') + bytes(range(32)))
            public_der = subprocess.check_output(
                [openssl, 'pkey', '-in', key, '-inform', 'DER', '-pubout', '-outform', 'DER'])
            public = base64.b64encode(public_der[-32:]).decode()
            xml = b'<rss><channel><title>Softmax</title></channel></rss>\n'
            content.write_bytes(xml)
            subprocess.run([openssl, 'pkeyutl', '-sign', '-rawin', '-keyform', 'DER',
                            '-inkey', key, '-in', content, '-out', signature], check=True)
            encoded = base64.b64encode(signature.read_bytes())
            footer = (b'<!-- sparkle-signatures:\nedSignature: ' + encoded +
                      b'\nlength: ' + str(len(xml)).encode() + b'\n-->\n')
            with patch.dict(os.environ, {'OPENSSL': openssl}):
                feed.write_bytes(xml + footer)
                release.verify_feed_signature(feed, public)
                for altered in (xml.replace(b'Softmax', b'BadFeed') + footer,
                                xml + footer.replace(encoded, base64.b64encode(bytes(64)))):
                    feed.write_bytes(altered)
                    with self.assertRaises(RuntimeError):
                        release.verify_feed_signature(feed, public)
                for altered in (xml, xml + footer + b'<unsigned/>', xml + footer.replace(b'length: ', b'length: 10')):
                    feed.write_bytes(altered)
                    with self.assertRaises(ValueError):
                        release.verify_feed_signature(feed, public)

    def test_notary_rejection_is_fatal(self):
        with patch.object(release,'run',side_effect=['{"id":"test-rejection","status":"Invalid"}',None]):
            with self.assertRaises(RuntimeError): release.notarize(Path('app.zip'),Path('temp'))

class UnconfiguredDeploymentTests(unittest.TestCase):
    def test_archive_without_deployment_is_admitted(self):
        with tempfile.TemporaryDirectory() as directory:
            release.reject_mcp_deployment(Path(directory))

    def test_sign_tree_refuses_stale_deployment_before_any_signing_command(self):
        with tempfile.TemporaryDirectory() as directory:
            app = Path(directory)
            resource = app / "Contents/Resources/mcp-deployment.v1.json"
            resource.parent.mkdir(parents=True)
            resource.write_text("{}")
            with patch.object(release, "run") as command:
                with self.assertRaises(ValueError): release.sign_tree(app, "-", "adhoc")
                command.assert_not_called()

    def test_stale_file_directory_and_dangling_symlink_are_rejected(self):
        for kind in ("file", "directory", "symlink"):
            with self.subTest(kind=kind), tempfile.TemporaryDirectory() as directory:
                app = Path(directory)
                resource = app / "Contents/Resources/mcp-deployment.v1.json"
                resource.parent.mkdir(parents=True)
                if kind == "file": resource.write_text("{}")
                elif kind == "directory": resource.mkdir()
                else: resource.symlink_to(resource.with_name("absent.json"))
                with self.assertRaises(ValueError): release.reject_mcp_deployment(app)

if __name__=='__main__': unittest.main()
