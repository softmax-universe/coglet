#!/usr/bin/env python3
"""Strict native snapshot gate; missing/extra baselines fail (never auto-record in CI).
Run: uv run --with pillow scripts/check-design-snapshots.py --actual build/DesignSnapshots
Reviewed macOS reference PNGs live in Tests/DesignSnapshots.
"""
import argparse
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

def expected_keys():
    names = [f'onboarding-{i}' for i in range(3)]
    names += ['onboarding-voice-' + s for s in ['notDetermined', 'restricted', 'denied', 'granted', 'notGranted', 'unknown']]
    names += ['onboarding-login-' + s for s in ['disabled', 'enabled', 'requiresApproval', 'unavailable', 'unknown']]
    for tab in ['general', 'hotkey', 'privacy', 'connectedapps', 'plugins', 'avatar']:
        names += [f'settings-{tab}']
    names += ['hud-' + s for s in ['idle', 'listening', 'thinking', 'speaking', 'cancelled', 'microphone-denied', 'offline', 'error']]
    for state in ['idle', 'listening', 'thinking', 'speaking', 'offline', 'update', 'error']:
        names += ['menu-' + state, 'template-' + state]
    names += ['face-' + s for s in ['idle', 'listening', 'thinking', 'speaking', 'happy', 'concerned']]
    names += ['app-icons', 'app-icons-expanded']
    names += ['about', 'about-licenses', 'commands', 'commands-filtered', 'commands-empty', 'conversation']
    # Every enum state is exercised in light; dark covers representative success,
    # refusal and expanded-menu layouts instead of duplicating the Cartesian product.
    representatives = {'settings-privacy', 'onboarding-0', 'menu-idle', 'commands', 'about', 'conversation'}
    dark_voice = {'onboarding-voice-granted', 'onboarding-voice-denied'}
    dark_login = {'onboarding-login-disabled', 'onboarding-login-enabled'}
    dark_menu = {'menu-idle', 'menu-update', 'menu-error'}
    keys = set()
    for theme in ['light', 'dark']:
        for name in names:
            if theme == 'dark' and (
                (name.startswith('onboarding-voice-') and name not in dark_voice)
                or (name.startswith('onboarding-login-') and name not in dark_login)
                or (name.startswith('menu-') and name not in dark_menu)
            ):
                continue
            keys.add(f'{theme}-{name}')
        for name in representatives:
            keys.update({f'{theme}-{name}-large', f'{theme}-contrast-{name}',
                         f'{theme}-contrast-{name}-large'})
    return keys

def compare(actual, baseline, output):
    from PIL import Image, ImageChops, ImageStat

    keys = expected_keys()
    manifest = json.loads((actual / 'manifest.json').read_text())
    errors = []
    if len(manifest) != len(set(manifest)) or set(manifest) != keys:
        errors.append('Native manifest does not match explicit surface/state matrix')
    if {p.stem for p in baseline.glob('*.png')} != keys:
        errors.append('Baseline coverage differs from explicit surface/state matrix')
    output.mkdir(parents=True, exist_ok=True)
    for key in sorted(keys):
        if not (actual / (key + '.png')).exists():
            errors.append(f'{key}: missing actual'); continue
        new = Image.open(actual / (key + '.png')).convert('RGB')
        if max(ImageStat.Stat(new).var) < 0.5:
            errors.append(f'{key}: blank or uniform native render')
        if (baseline / (key + '.png')).exists():
            old = Image.open(baseline / (key + '.png')).convert('RGB')
            if old.size != new.size:
                errors.append(f'{key}: size {old.size} != {new.size}')
            else:
                diff = ImageChops.difference(old, new)
                changed = sum(max(pixel) > 10 for pixel in diff.getdata()) / (new.width * new.height)
                if changed > 0.002:
                    errors.append(f'{key}: {changed:.3%} pixels changed (limit 0.2%)')
                    diff.save(output / (key + '-diff.png'))
        else:
            errors.append(f'{key}: missing reviewed baseline')
    report = {'expected': len(keys), 'actual': len(manifest), 'errors': errors}
    (output / 'report.json').write_text(json.dumps(report, indent=2))
    print(json.dumps(report, indent=2))
    return not errors

if __name__ == '__main__':
    p = argparse.ArgumentParser()
    p.add_argument('--actual', type=Path, required=True)
    p.add_argument('--baseline', type=Path, default=ROOT / 'Tests/DesignSnapshots')
    p.add_argument('--output', type=Path, default=ROOT / 'build/DesignComparisons')
    a = p.parse_args()
    raise SystemExit(0 if compare(a.actual, a.baseline, a.output) else 1)
