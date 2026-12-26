"""Unit fixtures exercise the gate, not product snapshot evidence."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from PIL import Image

spec = importlib.util.spec_from_file_location('gate', Path(__file__).parents[1] / 'check-design-snapshots.py')
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)

class SnapshotGateTests(unittest.TestCase):
    def test_variants_cover_representatives_and_keep_all_indicator_states(self):
        keys = gate.expected_keys()
        representatives = {'settings-privacy', 'onboarding-0', 'menu-idle', 'commands', 'about', 'conversation'}
        for theme in ['light', 'dark', 'light-contrast', 'dark-contrast']:
            for surface in representatives:
                self.assertIn(f'{theme}-{surface}', keys)
                self.assertIn(f'{theme}-{surface}-large', keys)
        for key in keys:
            name = key.removeprefix('light-').removeprefix('dark-')
            if name.startswith('contrast-') or name.endswith('-large'):
                self.assertIn(name.removeprefix('contrast-').removesuffix('-large'), representatives)
        for prefix, states, count in [
            ('onboarding-voice-', ['notDetermined', 'restricted', 'denied', 'granted', 'notGranted', 'unknown'], 8),
            ('onboarding-login-', ['disabled', 'enabled', 'requiresApproval', 'unavailable', 'unknown'], 7),
            ('menu-', ['idle', 'listening', 'thinking', 'speaking', 'offline', 'update', 'error'], 16),
        ]:
            self.assertEqual(sum(prefix in k for k in keys), count)
            for state in states:
                self.assertIn(f'light-{prefix}{state}', keys)
        for theme in ['light', 'dark']:
            for surface in ['hud-idle', 'hud-listening', 'hud-thinking', 'hud-speaking',
                            'hud-cancelled', 'hud-microphone-denied', 'hud-offline', 'hud-error',
                            'face-idle', 'face-listening', 'face-thinking', 'face-speaking',
                            'face-happy', 'face-concerned', 'app-icons', 'app-icons-expanded', 'template-idle', 'template-error']:
                self.assertIn(f'{theme}-{surface}', keys)
                self.assertNotIn(f'{theme}-{surface}-large', keys)
                self.assertNotIn(f'{theme}-contrast-{surface}', keys)
        self.assertEqual(len(keys), 135)

    def test_missing_baseline_and_manifest_mutation_fail(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            actual, baseline = root / 'actual', root / 'baseline'
            actual.mkdir(); baseline.mkdir()
            (actual / 'manifest.json').write_text('[]')
            self.assertFalse(gate.compare(actual, baseline, root / 'out'))

    def test_changed_pixel_rejected(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            actual, baseline = root / 'actual', root / 'baseline'
            actual.mkdir(); baseline.mkdir()
            original = gate.expected_keys
            gate.expected_keys = lambda: {'test-unit-fixture'}
            try:
                (actual / 'manifest.json').write_text(json.dumps(['test-unit-fixture']))
                for directory in (actual, baseline):
                    image = Image.new('RGB', (10, 10), 'white')
                    image.putpixel((0, 0), (0, 0, 0))
                    image.save(directory / 'test-unit-fixture.png')
                self.assertTrue(gate.compare(actual, baseline, root / 'out'))
                Image.new('RGB', (10, 10), 'black').save(actual / 'test-unit-fixture.png')
                self.assertFalse(gate.compare(actual, baseline, root / 'out'))
            finally:
                gate.expected_keys = original

if __name__ == '__main__': unittest.main()
