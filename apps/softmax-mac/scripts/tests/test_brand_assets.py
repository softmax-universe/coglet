"""Regression coverage for committed app identity and template status marks."""
import json
from pathlib import Path
import unittest
import xml.etree.ElementTree as ET

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
NS = {'s': 'http://www.w3.org/2000/svg'}


class BrandAssetsTests(unittest.TestCase):
    def test_app_icon_uses_token_gradient_not_legacy_green(self):
        source = (ROOT / 'Design/AppIcon.svg').read_text()
        tokens = json.loads((ROOT / 'Design/DesignTokens.json').read_text())
        icon = ET.fromstring(source)
        stops = icon.findall('.//s:linearGradient/s:stop', NS)
        self.assertEqual([s.attrib['stop-color'] for s in stops],
                         [tokens['color']['light']['accent'], tokens['color']['dark']['accent']])
        self.assertNotIn('#87EFBC', source)
        self.assertNotIn('#101917', source)
        assets = ROOT / 'Sources/SoftmaxApp/Resources/Assets.xcassets/AppIcon.appiconset'
        entries = json.loads((assets / 'Contents.json').read_text())['images']
        self.assertEqual(len(entries), 10)
        for entry in entries:
            size = int(entry['size'].split('x')[0]) * int(entry['scale'][0])
            actual = Image.open(assets / entry['filename']).convert('RGBA')
            self.assertEqual(actual.size, (size, size))
            # Sample the forehead away from antialiasing and facial features:
            # every shipped size must contain blue/purple, never the old green.
            red, green, blue, alpha = actual.getpixel((size // 2, size // 3))
            self.assertGreater(blue, green)
            self.assertGreater(blue, red)
            self.assertEqual(alpha, 255)

    def test_error_offline_preserve_entire_idle_mark_with_corner_indicator(self):
        def elements(state):
            tree = ET.parse(ROOT / f'Design/MenuBar/{state}-18@1x.svg')
            return list(tree.find('s:g', NS))

        idle = elements('idle')
        badges = []
        for state in ['error', 'offline']:
            actual = elements(state)
            # Identical outline and eyes are the prefix of both status marks.
            self.assertEqual([ET.tostring(e) for e in actual[:len(idle)]],
                             [ET.tostring(e) for e in idle])
            badge = actual[len(idle):]
            self.assertTrue(badge)
            for element in actual:
                for attribute in ['fill', 'stroke']:
                    if attribute in element.attrib:
                        self.assertIn(element.attrib[attribute], ['none', '#000'])
            # Both indicators are outside the eyes at the lower-right corner.
            self.assertEqual(badge[-1].attrib['cx'], '16')
            self.assertGreater(float(badge[-1].attrib['cy']), 14)
            badges.append([ET.tostring(e) for e in badge])
        self.assertNotEqual(*badges)


if __name__ == '__main__':
    unittest.main()
