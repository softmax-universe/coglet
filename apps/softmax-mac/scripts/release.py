#!/usr/bin/env python3
"""Archive, inside-out sign, notarize, staple, package and validate. No fallback."""
import argparse
import base64
import datetime
import hashlib
import json
import os
from pathlib import Path
import plistlib
import secrets
import subprocess
import sys
import tempfile
from xml.parsers.expat import ExpatError
from release_deployment import install_mcp_deployment
from browser_host_features import validate_features as validate_browser_host_features
from router_receiver_features import validate as validate_router_receiver_features
from release_policy import (
    IDENTITY, JIT, OUTER_ENTITLEMENTS, PUBLIC_KEY, TEAM, configure_bundle, is_macho,
    require_mode, signature_matches, signed_feed_parts, signing_targets, validate_appcast, version_for_tag,
)

ROOT = Path(__file__).resolve().parents[1]
SECRET_ENV = {
    'ASC_ISSUER_ID', 'ASC_KEY_ID', 'ASC_PRIVATE_KEY', 'CERTIFICATE_P12',
    'CERTIFICATE_PASSWORD', 'PROVISIONING_PROFILE', 'SPARKLE_PRIVATE_KEY', 'TEAM_ID',
}


def child_environment():
    # Xcode and its build phases must never inherit release credentials.
    return {key: value for key, value in os.environ.items() if key not in SECRET_ENV}

def run(*args, input=None, capture=False, sensitive=False):
    # Never print commands containing credentials, including on subprocess failure.
    if not sensitive:
        print('+', ' '.join(map(str,args)), flush=True)
    p = subprocess.run(list(map(str,args)), input=input, text=True,
                       capture_output=capture or sensitive, env=child_environment())
    if p.returncode:
        if capture and not sensitive:
            print(p.stdout, p.stderr, file=sys.stderr)
        raise RuntimeError('Release command failed: ' + str(args[0]))
    return p.stdout if capture else ''


RETAINED_RECEIVER = 'Contents/Helpers/RetainedReceiver.app'
RETAINED_ENTITLEMENTS = {
    'com.apple.application-identifier': TEAM + '.com.softmax.app',
    'com.apple.developer.team-identifier': TEAM,
}


def build_retained_receiver(app):
    """Package an inert operator launcher; never read Keychain at build time."""
    bundle = app/RETAINED_RECEIVER
    contents = bundle/'Contents'
    (contents/'MacOS').mkdir(parents=True, exist_ok=False)
    (contents/'Info.plist').write_bytes(plistlib.dumps({
        'CFBundleIdentifier': 'com.softmax.app',
        'CFBundleExecutable': 'retained_receiver',
        'CFBundlePackageType': 'APPL',
        'CFBundleVersion': '1',
        'LSUIElement': True,
    }))
    with tempfile.TemporaryDirectory() as directory:
        slices = []
        for arch in ('arm64', 'x86_64'):
            output = Path(directory)/arch
            run('xcrun', 'swiftc', '-parse-as-library', '-O', '-target',
                arch + '-apple-macos14.0', ROOT/'tools/retained_receiver.swift', '-o', output)
            slices.append(output)
        executable = contents/'MacOS/retained_receiver'
        run('lipo', '-create', *slices, '-output', executable)
        for arch in ('arm64', 'x86_64'):
            run('lipo', executable, '-verify_arch', arch)


def sign_tree(app, identity, mode):
    app = app.resolve()
    receiver = app/RETAINED_RECEIVER
    receiver_entitlements = app.parent/'RetainedReceiver-signing.entitlements'
    entitlements = None if mode == 'development' else ROOT/'release.entitlements'
    expected = {} if entitlements is None else OUTER_ENTITLEMENTS
    if entitlements is not None and plistlib.loads(entitlements.read_bytes()) != expected:
        raise ValueError('Unexpected outer app entitlements')
    generated = None
    if mode == 'developer-id':
        encoded = os.environ.get('PROVISIONING_PROFILE')
        if not encoded:
            raise ValueError('Developer ID Keychain access requires a provisioning profile')
        profile_path = app/'Contents/embedded.provisionprofile'
        profile_path.write_bytes(base64.b64decode(encoded, validate=True))
        profile = plistlib.loads(run('security','cms','-D','-i',profile_path,capture=True,sensitive=True).encode())
        app_id = TEAM + '.com.softmax.app'
        authorized = profile.get('Entitlements', {})
        if (profile.get('TeamIdentifier') != [TEAM]
            or profile.get('ApplicationIdentifierPrefix') != [TEAM]
            or authorized.get('com.apple.application-identifier') != app_id
            or authorized.get('com.apple.developer.team-identifier') != TEAM
            or profile.get('ExpirationDate', datetime.datetime.min) <= datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None)
            or IDENTITY not in {hashlib.sha1(c).hexdigest().upper() for c in profile.get('DeveloperCertificates', [])}
            or plistlib.loads((app/'Contents/Info.plist').read_bytes()).get('CFBundleIdentifier') != 'com.softmax.app'):
            raise ValueError('Unexpected or expired Softmax provisioning profile')
        # Add only the private Keychain identity authorized by this profile.
        expected = {
            **expected,
            'com.apple.application-identifier': app_id,
            'com.apple.developer.team-identifier': TEAM,
        }
        generated = app.parent/'Softmax-signing.entitlements'
        entitlements = generated
        if receiver.exists():
            if plistlib.loads((receiver/'Contents/Info.plist').read_bytes()).get('CFBundleIdentifier') != 'com.softmax.app':
                raise ValueError('Unexpected retained receiver identifier')
            (receiver/'Contents/embedded.provisionprofile').write_bytes(profile_path.read_bytes())

    worker_entitlements = ROOT/'OverlayWorker/worker.entitlements'
    if plistlib.loads(worker_entitlements.read_bytes()) != JIT:
        raise ValueError('Unexpected overlay worker entitlements')
    worker = app/'Contents/Helpers/SoftmaxOverlayWorker'
    targets = signing_targets(app)
    if mode != 'development' and targets[-1][2] != 'com.softmax.app':
        raise ValueError('Unexpected outer app signing identifier')
    options = ['--options', 'runtime', '--timestamp' if mode == 'developer-id' else '--timestamp=none']
    try:
        if generated is not None:
            generated.write_bytes(plistlib.dumps(expected))
            if receiver.exists():
                receiver_entitlements.write_bytes(plistlib.dumps(RETAINED_ENTITLEMENTS))
        for target, _, identifier in targets:
            extra = ['--identifier', identifier] if identifier else []
            policy = entitlements if target == app else worker_entitlements if target == worker else None
            if target == receiver and mode == 'developer-id':
                policy = receiver_entitlements
            if policy is not None:
                extra += ['--entitlements', policy]
            run('codesign', '--force', '--sign', identity, *options, *extra, target)
    finally:
        if generated is not None:
            generated.unlink(missing_ok=True)
            receiver_entitlements.unlink(missing_ok=True)

    run('codesign', '--verify', '--deep', '--strict', '--verbose=2', app)
    for target, executable, identifier in targets:
        policy = expected if target == app else JIT if target == worker else {}
        if target == receiver and mode == 'developer-id':
            policy = RETAINED_ENTITLEMENTS
        verify_signature(target, executable, identity, TEAM if mode == 'developer-id' else None,
                         identifier, policy)


def parse_entitlements(output):
    # codesign(1) --entitlements - can retain the EntitlementBlob header:
    # big-endian magic 0xfade7171 followed by the total (header + plist) length.
    # Accept only that exact framing or a plain XML/binary plist; never search
    # past arbitrary output or turn a malformed nonempty readback into {}.
    if not output:
        return {}
    if output.startswith(bytes.fromhex('fade7171')):
        if len(output) <= 8 or int.from_bytes(output[4:8], 'big') != len(output):
            raise ValueError('Invalid codesign entitlement blob length')
        output = output[8:]
    try:
        values = plistlib.loads(output)
    except (ValueError, ExpatError) as exc:
        raise ValueError('Invalid codesign entitlement plist') from exc
    if not isinstance(values, dict):
        raise ValueError('Codesign entitlements must be a dictionary')
    return values


def verify_signature(target, executable, identity, team, identifier, expected):
    # Deep verification doesn't recurse into every location that can contain Mach-O.
    # Verify the selected leaf certificate, independently of the bundle's own DR.
    requirement = []
    if identity != '-':
        anchor = 'anchor apple generic and ' if team is not None else ''
        # Without '=' codesign treats requirement source as a filename.
        requirement = ['-R', f'={anchor}certificate leaf = H"{identity}"']
    run('codesign', '--verify', '--strict', '--all-architectures', *requirement, target)
    architectures = run('lipo', '-archs', executable, capture=True).split()
    if not architectures:
        raise RuntimeError(f'Cannot determine signed architectures: {target}')
    for arch in architectures:
        result = subprocess.run(
            # Modern codesign defaults to a human-readable [Dict] display.
            ['codesign', '-d', '--arch', arch, '--verbose=4', '--entitlements', '-', '--xml', str(target)],
            capture_output=True, check=True, env=child_environment(),
        )
        values = parse_entitlements(result.stdout)
        if not signature_matches(result.stderr.decode(), values, identity, team, identifier, expected):
            raise RuntimeError(f'Signing policy mismatch: {target} ({arch})')


HELPERS = ('softmax-hub-link', 'cogletd', 'coglet-router-receiver', 'coglet-hub', 'coglet-browser-host', 'SoftmaxOverlayWorker', 'SoftmaxBrowserHost', 'SoftmaxMCPHost')


def verify_helpers(app):
    # S5a: the local WAMR runtime executes only in Contents/Helpers/cogletd.
    # Refuse an archive missing either universal helper; never fall back to an
    # in-process runtime or a single-architecture developer build.
    for name in HELPERS:
        helper = app/'Contents/Helpers'/name
        if helper.is_symlink() or not helper.is_file() or not is_macho(helper) or not os.access(helper, os.X_OK):
            raise RuntimeError('Missing bundled helper: ' + name)
        for arch in ('arm64', 'x86_64'):
            run('lipo', helper, '-verify_arch', arch)
    features = run(app/'Contents/Helpers/cogletd', '--features', capture=True)
    if not features.startswith('engine=wamr '):
        raise RuntimeError('Bundled cogletd lacks the WAMR engine')
    # Validate both executable slices, not merely the host-selected universal
    # slice. Missing Rosetta or any invalid feature proof fails the release.
    for arch in ('arm64', 'x86_64'):
        validate_router_receiver_features(run('/usr/bin/arch', '-' + arch,
            app/'Contents/Helpers/coglet-router-receiver', '--features', capture=True))
        validate_browser_host_features(run('/usr/bin/arch', '-' + arch,
            app/'Contents/Helpers/coglet-browser-host', '--features', capture=True))


def notarize(path, temp):
    # ASC key is imported into a throwaway keychain profile; no key/password
    # appears in logs or artifacts.
    output = run('xcrun','notarytool','submit',path,'--keychain',temp/'release.keychain-db',
                 '--keychain-profile','softmax-notary','--wait','--timeout','30m','--output-format','json',capture=True)
    result = json.loads(output)
    print('notarytool:', result['id'], result['status'], flush=True)
    if result['status'] != 'Accepted':
        run('xcrun','notarytool','log',result['id'],'--keychain',temp/'release.keychain-db',
            '--keychain-profile','softmax-notary')
        raise RuntimeError('Apple rejected notarization')


def prepare_sparkle_key(mode):
    private = os.environ.get('SPARKLE_PRIVATE_KEY')
    if mode == 'developer-id' and not private:
        raise ValueError('Developer ID releases require the production Sparkle key')
    seed = base64.b64decode(private, validate=True) if private else secrets.token_bytes(32)
    if len(seed) != 32:
        raise ValueError('Sparkle requires a base64 32-byte Ed25519 seed')
    der=b'\x30\x2e\x02\x01\x00\x30\x05\x06\x03\x2b\x65\x70\x04\x22\x04\x20'+seed
    result=subprocess.run([os.environ['OPENSSL'],'pkey','-inform','DER','-pubout','-outform','DER'],input=der,capture_output=True,check=True,env=child_environment())
    public=base64.b64encode(result.stdout[-32:]).decode()
    if mode == 'developer-id' and public != PUBLIC_KEY:
        raise ValueError('Production Sparkle private/public key mismatch')
    return base64.b64encode(seed).decode(), public


def verify_feed_signature(feed, public):
    # Independently check the published bytes against the bundled public pin.
    # Ed25519 is one-shot in OpenSSL, so it needs files with known sizes.
    content, signature = signed_feed_parts(feed.read_bytes())
    public_der = bytes.fromhex('302a300506032b6570032100') + base64.b64decode(public, validate=True)
    with tempfile.TemporaryDirectory() as directory:
        content_file, signature_file, public_file = (
            Path(directory)/name for name in ('feed', 'signature', 'public.der')
        )
        content_file.write_bytes(content)
        signature_file.write_bytes(signature)
        public_file.write_bytes(public_der)
        run(os.environ['OPENSSL'], 'pkeyutl', '-verify', '-rawin', '-pubin', '-keyform', 'DER',
            '-inkey', public_file, '-in', content_file, '-sigfile', signature_file, capture=True)


def sign_and_verify_appcast(tools, out, dmg, version, build, prefix, private, public):
    feed = out/'appcast.xml'
    signer = tools/'sign_update'
    run(tools/'generate_appcast', '--ed-key-file', '-', '--maximum-versions', '1',
        '--maximum-deltas', '0', '--download-url-prefix', prefix, out,
        input=private, sensitive=True)
    # sign_update signs the XML bytes using Sparkle's signed-feed format.
    # Verify the feed itself and the enclosed archive independently.
    run(signer, '--ed-key-file', '-', '-p', feed, input=private, sensitive=True)
    run(signer, '--ed-key-file', '-', '--verify', feed, input=private, sensitive=True)
    verify_feed_signature(feed, public)
    signature = validate_appcast(feed, dmg, version, build, prefix)
    run(signer, '--ed-key-file', '-', '--verify', dmg, signature, input=private, sensitive=True)


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('--mode',choices=['developer-id','adhoc'],required=True)
    parser.add_argument('--tag',required=True)
    args=parser.parse_args()
    require_mode(args.mode,args.tag,os.environ.get('GITHUB_EVENT_NAME','workflow_dispatch'))
    version=version_for_tag(args.tag)
    build=os.environ['GITHUB_RUN_NUMBER']
    temp=Path(os.environ['RUNNER_TEMP'])/'softmax-release'
    temp.mkdir(mode=0o700)
    out=Path(os.environ['RUNNER_TEMP'])/'softmax-output'
    out.mkdir()
    keychain=temp/'release.keychain-db'
    old_keychains=[]
    try:
        identity='-'
        if args.mode=='developer-id':
            if os.environ['TEAM_ID'] != TEAM:
                raise ValueError('Unexpected Developer ID team')
            if not os.environ.get('SPARKLE_PRIVATE_KEY'):
                raise ValueError('Developer ID releases require the production Sparkle key')
            old_keychains=run('security','list-keychains','-d','user',capture=True).replace('"','').split()
            keypass=secrets.token_urlsafe(32)
            run('security','create-keychain','-p',keypass,keychain,sensitive=True)
            run('security','set-keychain-settings','-lut','21600',keychain)
            run('security','unlock-keychain','-p',keypass,keychain,sensitive=True)
            cert=temp/'certificate.p12'
            cert.write_bytes(base64.b64decode(os.environ['CERTIFICATE_P12'],validate=True))
            cert.chmod(0o600)
            run('security','import',cert,'-k',keychain,'-P',os.environ['CERTIFICATE_PASSWORD'],
                '-T','/usr/bin/codesign',sensitive=True)
            run('security','set-key-partition-list','-S','apple-tool:,apple:,codesign:','-s','-k',keypass,keychain,sensitive=True)
            run('security','list-keychains','-d','user','-s',keychain,*old_keychains)
            identities=run('security','find-identity','-v','-p','codesigning',keychain,capture=True)
            if IDENTITY not in identities or 'Developer ID Application:' not in identities:
                raise RuntimeError('Imported identity is not the pinned Developer ID')
            identity=IDENTITY
            asc=temp/'AuthKey.p8'
            asc.write_text(os.environ['ASC_PRIVATE_KEY'])
            asc.chmod(0o600)
            run('xcrun','notarytool','store-credentials','softmax-notary','--keychain',keychain,
                '--key',asc,'--key-id',os.environ['ASC_KEY_ID'],'--issuer',os.environ['ASC_ISSUER_ID'],sensitive=True)
        for key in ('COGLET_HELPER_HOST_ONLY', 'SOFTMAX_HUB_HELPER_HOST_ONLY', 'COGLET_HELPER_DEV_DEBUG'):
            os.environ.pop(key, None)
        run('xcodegen','generate','--spec',ROOT/'project.yml')
        archive=temp/'Softmax.xcarchive'
        run('xcodebuild','archive','-project',ROOT/'Softmax.xcodeproj','-scheme','Softmax',
            '-configuration','Release','-destination','generic/platform=macOS',
            '-archivePath',archive,'CODE_SIGNING_ALLOWED=NO','SKIP_INSTALL=NO',
            'ARCHS=arm64 x86_64','ONLY_ACTIVE_ARCH=NO')
        app=archive/'Products/Applications/Softmax.app'
        verify_helpers(app)
        build_retained_receiver(app)
        # Ship an inert SDK-built, R3-validated acceptance guest and installer. No
        # runtime configuration or grants are activated by packaging the bundle.
        run(sys.executable, ROOT/'tools/install_companion_acceptance.py', '--build-bundle',
            app/'Contents/Resources/CompanionAcceptance')
        managed_deployment = install_mcp_deployment(app, args.tag)
        private, public = prepare_sparkle_key(args.mode)
        configure_bundle(app,version,build,args.mode,public if args.mode=='adhoc' else None)
        sign_tree(app,identity,args.mode)
        if args.mode=='developer-id':
            zipped=temp/'Softmax-notary.zip'
            run('ditto','-c','-k','--keepParent',app,zipped)
            notarize(zipped,temp)
            run('xcrun','stapler','staple',app)
            run('xcrun','stapler','validate',app)
            run('spctl','--assess','--type','execute','--verbose=4',app)
        # A staging copy prevents create-dmg from modifying the signed archive.
        stage=temp/'dmg-source'
        stage.mkdir()
        run('ditto',app,stage/'Softmax.app')
        dmg=out/f'Softmax-{version}.dmg'
        background=ROOT/'Design/DMG/background@1x.png'
        flags=['--background',background] if background.is_file() else []
        run('create-dmg','--volname','Softmax','--window-size','660','440',
            '--icon-size','128','--icon','Softmax.app','180','230',
            '--app-drop-link','480','230',*flags,dmg,stage)
        if args.mode=='developer-id':
            run('codesign','--force','--sign',identity,'--timestamp',dmg)
            notarize(dmg,temp)
            run('xcrun','stapler','staple',dmg)
            run('xcrun','stapler','validate',dmg)
            # Apple's DMG policy is 'open/primary-signature'; 'install' is for PKGs.
            run('spctl','-a','-vvv','-t','open','--context','context:primary-signature',dmg)
        else:
            run('codesign','--force','--sign','-','--timestamp=none',dmg)
            print('AD-HOC PROOF ONLY: not notarized; Gatekeeper acceptance is NOT claimed',flush=True)
        run('codesign','--verify','--strict','--verbose=2',dmg)
        # Signed feed generated by the actual Sparkle tools, not hand-written XML.
        tools=Path(os.environ['SPARKLE_BIN'])
        prefix=f'https://github.com/softmax-universe/coglet/releases/download/{args.tag}/'
        sign_and_verify_appcast(tools, out, dmg, version, build, prefix, private, public)
        (out/'verification.json').write_text(json.dumps({'tag':args.tag,'version':version,'build':build,
            'managed_mcp_deployment':managed_deployment,
            'mode':args.mode,'source':os.environ.get('GITHUB_SHA'),'notarized':args.mode=='developer-id',
            'sparkle_signature_verified':True,'sparkle_feed_signature_verified':True,'production_key':bool(os.environ.get('SPARKLE_PRIVATE_KEY'))},indent=2))
        print('VERIFIED:',out,flush=True)
    finally:
        if old_keychains:
            run('security','list-keychains','-d','user','-s',*old_keychains)
        if keychain.exists():
            run('security','delete-keychain',keychain)
        (temp/'certificate.p12').unlink(missing_ok=True)
        (temp/'AuthKey.p8').unlink(missing_ok=True)

if __name__=='__main__':
    try:
        if sys.argv[1:2] == ['--sign-development'] and len(sys.argv) == 4:
            sign_tree(Path(sys.argv[2]), sys.argv[3], 'development')
        else:
            main()
    except Exception as exc:
        # subprocess exceptions can carry argv with secrets; report type only.
        print('Release failed:',type(exc).__name__,str(exc) if isinstance(exc,(ValueError,RuntimeError,AssertionError)) else '',file=sys.stderr)
        sys.exit(1)
