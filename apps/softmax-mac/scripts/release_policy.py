"""Softmax release policy and appcast checks; stdlib, also tested on Linux."""
import base64
import plistlib
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

SPARKLE = '{http://www.andymatuschak.org/xml-namespaces/sparkle}'
PUBLIC_KEY = 'wqqPlN6h4M2gm0N8cRpfGkUQe/bBns+xvxuqgVkyJjo='
IDENTITY = '333D6D009F5B83C7CBB1C21439F7A34F3C070ECD'
TEAM = 'Z7589R323Y'
REPOSITORY = 'softmax-universe/coglet'
FEED_URL = f'https://raw.githubusercontent.com/{REPOSITORY}/refs/heads/softmax-mac-updates/stable/appcast.xml'
UPDATE_POLICY = {
    'SUFeedURL': FEED_URL,
    'SURequireSignedFeed': True,
    'SUVerifyUpdateBeforeExtraction': True,
    'SUSignedFeedFailureExpirationInterval': 0,
}

def version_for_tag(tag):
    match = re.fullmatch(r'softmax-mac-v(\d+\.\d+\.\d+(?:-(?:rc|beta)\d+)?)', tag)
    if not match:
        raise ValueError('Expected softmax-mac-vX.Y.Z[-rcN|-betaN]')
    return match[1]

def next_rc_tag(refs):
    """Next RC of the newest version, or of its next patch once that is stable."""
    versions = {}
    for ref in refs:
        match = re.fullmatch(r'(?:refs/tags/)?softmax-mac-v(\d+)\.(\d+)\.(\d+)(?:-(rc|beta)(\d+))?', ref.strip())
        if match:
            kinds = versions.setdefault(tuple(map(int, match.group(1, 2, 3))), {})
            kinds.setdefault(match[4] or 'stable', []).append(int(match[5] or 0))
    if not versions:
        raise ValueError('No existing Softmax release tag')
    version = max(versions)
    rc = max(versions[version].get('rc', [0])) + 1
    if 'stable' in versions[version]:
        version, rc = (*version[:2], version[2] + 1), 1
    return 'softmax-mac-v{}.{}.{}-rc{}'.format(*version, rc)

def require_mode(mode, tag, event):
    version_for_tag(tag)
    if mode not in ('developer-id', 'adhoc'):
        raise ValueError('Unknown signing mode')
    if mode == 'adhoc' and event == 'push' and tag != 'softmax-mac-v0.0.1-rc1':
        raise ValueError('Ad-hoc tag publication allowed only for the named proof tag')

def signed_feed_parts(data):
    content, separator, footer = data.rpartition(b'<!-- sparkle-signatures:\n')
    fields = re.fullmatch(rb'edSignature: ([A-Za-z0-9+/=]+)\nlength: ([0-9]+)\n-->\s*', footer)
    if not separator or fields is None or int(fields[2]) != len(content):
        raise ValueError('Missing or malformed Sparkle feed signature')
    signature = base64.b64decode(fields[1], validate=True)
    if len(signature) != 64:
        raise ValueError('Invalid Sparkle feed signature length')
    return content, signature


def validate_appcast(path, dmg, version, build, prefix):
    root = ET.parse(path).getroot()
    items = root.findall('./channel/item')
    if len(items) != 1:
        raise ValueError('Expected exactly one full update')
    item = items[0]
    enclosures = item.findall('enclosure')
    if len(enclosures) != 1 or item.find(SPARKLE + 'deltas') is not None:
        raise ValueError('Expected one full update enclosure')
    enclosure = enclosures[0]
    if enclosure.get(SPARKLE + 'installationType', 'application') != 'application':
        raise ValueError('Unexpected update installation type')
    def field(name):
        elements = item.findall(SPARKLE + name)
        values = [element.text for element in elements]
        if (attribute := enclosure.get(SPARKLE + name)) is not None:
            values.append(attribute)
        if len(set(values)) != 1 or len(elements) > 1:
            raise ValueError(f'Missing or ambiguous appcast field: {name}')
        return values[0]
    if field('version') != str(build) or field('shortVersionString') != version:
        raise ValueError('Appcast bundle version mismatch')
    if enclosure.get('url') != prefix + Path(dmg).name:
        raise ValueError('Appcast URL mismatch')
    if enclosure.get('length') != str(Path(dmg).stat().st_size):
        raise ValueError('Appcast length mismatch')
    signature = enclosure.get(SPARKLE + 'edSignature', '')
    if len(base64.b64decode(signature, validate=True)) != 64:
        raise ValueError('Missing/invalid Ed25519 signature')
    return signature

def appcast_build(path):
    """The single build number an appcast offers."""
    root = ET.parse(path).getroot()
    builds = {element.text for element in root.iter(SPARKLE + 'version')}
    builds |= {enclosure.get(SPARKLE + 'version') for enclosure in root.iter('enclosure')} - {None}
    if len(builds) != 1 or not re.fullmatch(r'[0-9]+', value := builds.pop() or ''):
        raise ValueError('Missing or ambiguous appcast build')
    return int(value)

def configure_bundle(app, version, build, mode, proof_public_key=None):
    path = Path(app) / 'Contents/Info.plist'
    data = plistlib.loads(path.read_bytes())
    if data.get('SUPublicEDKey') != PUBLIC_KEY:
        raise ValueError('Bundle Sparkle public key mismatch')
    for key, value in UPDATE_POLICY.items():
        if type(data.get(key)) is not type(value) or data[key] != value:
            raise ValueError(f'Unexpected Sparkle bundle setting: {key}')
    if proof_public_key is not None:
        if mode != 'adhoc':
            raise ValueError('Proof key forbidden in production bundle')
        data['SUPublicEDKey'] = proof_public_key
    data.update(CFBundleShortVersionString=version, CFBundleVersion=str(build), SoftmaxReleaseChannel=mode)
    path.write_bytes(plistlib.dumps(data))


# Mach-O thin and universal magics, in either byte order.
MACHO = {bytes.fromhex(magic) for magic in (
    'feedface', 'feedfacf', 'cefaedfe', 'cffaedfe',
    'cafebabe', 'bebafeca', 'cafebabf', 'bfbafeca',
)}
JIT = {'com.apple.security.cs.allow-jit': True}
OUTER_ENTITLEMENTS = {
    'com.apple.security.device.audio-input': True,
    'com.apple.security.device.camera': True,
    'com.apple.security.automation.apple-events': True,
    'com.apple.security.personal-information.calendars': True,
    'com.apple.security.network.client': True,
    'com.apple.security.network.server': True,
}
HELPER_IDENTIFIERS = {
    'coglet-hub': 'com.softmax.coglet-hub',
    'softmax-hub-link': 'com.softmax.hub-link',
    'cogletd': 'cogletd',
    'coglet-router-receiver': 'com.softmax.coglet-router-receiver',
    'coglet-browser-host': 'com.softmax.coglet-browser-host',
    'SoftmaxBrowserHost': 'com.softmax.browser-host',
    'SoftmaxOverlayWorker': 'com.softmax.overlay-worker',
}


def is_macho(path):
    with path.open('rb') as stream:
        return stream.read(4) in MACHO


def signing_targets(app):
    """Map each Mach-O to exactly one signing target, then order inside out."""
    bundle_mains = set()
    targets = []
    nested = sorted(p for p in app.rglob('*') if not p.is_symlink() and p.is_dir()
                    and p.suffix in ('.app', '.framework', '.xpc', '.appex', '.plugin', '.bundle'))
    for bundle in [app, *nested]:
        framework = bundle.suffix == '.framework'
        info = bundle / ('Resources/Info.plist' if framework else 'Contents/Info.plist')
        if not info.is_file():
            # SwiftPM and some dependencies embed data-only resource bundles.
            if bundle.suffix == '.bundle':
                continue
            raise ValueError(f'Missing code bundle metadata: {bundle}')
        metadata = plistlib.loads(info.read_bytes())
        name = metadata.get('CFBundleExecutable')
        if not name and bundle.suffix == '.bundle':
            continue
        if not isinstance(name, str) or Path(name).name != name or name in ('', '.', '..'):
            raise ValueError(f'Invalid bundle executable: {bundle}')
        main = (bundle / (name if framework else 'Contents/MacOS/' + name)).resolve(strict=True)
        executable_dir = bundle if framework else bundle / 'Contents/MacOS'
        if not main.is_relative_to(executable_dir) or not main.is_file() or not is_macho(main):
            raise ValueError(f'Invalid Mach-O bundle executable: {bundle}')
        # Follow the framework's Current alias only if it is the sole version.
        # Otherwise a single framework signature would leave a version unsealed.
        versions = bundle / 'Versions'
        if framework and versions.is_dir():
            real_versions = {p.resolve() for p in versions.iterdir() if not p.is_symlink() and p.is_dir()}
            if real_versions != {main.parent}:
                raise ValueError(f'Unexpected framework versions: {bundle}')
        identifier = metadata.get('CFBundleIdentifier')
        if not isinstance(identifier, str) or not identifier or main in bundle_mains:
            raise ValueError(f'Invalid bundle signing identity: {bundle}')
        bundle_mains.add(main)
        targets.append((bundle, main, identifier))

    for path in app.rglob('*'):
        if path.is_symlink() or not path.is_file() or path in bundle_mains or not is_macho(path):
            continue
        pinned_identifier = (HELPER_IDENTIFIERS.get(path.name)
                             if path.parent == app / 'Contents/Helpers' else None)
        targets.append((path, path, pinned_identifier))
    return sorted(targets, key=lambda target: (-len(target[0].parts), target[0]))


def signature_matches(details, entitlements, identity, team, identifier, expected_entitlements):
    fields = dict(line.split('=', 1) for line in details.splitlines() if '=' in line)
    flags = re.search(r'^CodeDirectory .*\bflags=0x([0-9a-fA-F]+)', details, re.MULTILINE)
    return (
        flags is not None and bool(int(flags[1], 16) & 0x10000)
        and (fields.get('Signature') == 'adhoc') == (identity == '-')
        and (team is None or fields.get('TeamIdentifier') == team)
        and bool(fields.get('Identifier'))
        and (identifier is None or fields['Identifier'] == identifier)
        and entitlements == expected_entitlements
    )


if __name__ == '__main__':
    if sys.argv[1:] != ['next-rc']:
        sys.exit('usage: release_policy.py next-rc < tag refs')
    print(next_rc_tag(sys.stdin))
