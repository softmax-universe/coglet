"""Regression coverage for the website crest and native template status marks."""
import hashlib
import json
from pathlib import Path
import unittest
import xml.etree.ElementTree as ET

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
NS = {'s': 'http://www.w3.org/2000/svg'}


class BrandAssetsTests(unittest.TestCase):
    def test_app_icon_uses_authentic_three_band_crest(self):
        mark = ET.parse(ROOT / 'Design/SoftmaxMark.svg').getroot()
        bands = mark.findall('s:path', NS)
        self.assertEqual([b.attrib['fill'] for b in bands],
                         ['#BBCCF3', '#859EBE', '#0F285B'])
        # Pin the exact owner-supplied geometry, not an approximate mountain/robot.
        self.assertEqual(hashlib.sha256(''.join(b.attrib['d'] for b in bands).encode()).hexdigest(),
                         '01b7e9f2c11577aeade39e73052b09f35961be40e9062f7d5227b7bc9202ada4')
        icon = ET.parse(ROOT / 'Design/AppIcon.svg').getroot()
        self.assertEqual([p.attrib for p in icon.findall('.//s:path', NS)],
                         [{k: b.attrib[k] for k in ['d', 'fill']} for b in bands])
        self.assertEqual(len(icon.findall('.//s:rect', NS)), 1)  # background only
        assets = ROOT / 'Sources/SoftmaxApp/Resources/Assets.xcassets/AppIcon.appiconset'
        entries = json.loads((assets / 'Contents.json').read_text())['images']
        self.assertEqual(len(entries), 10)
        for entry in entries:
            size = int(entry['size'].split('x')[0]) * int(entry['scale'][0])
            actual = Image.open(assets / entry['filename']).convert('RGBA')
            self.assertEqual(actual.size, (size, size))
            self.assertEqual(actual.getpixel((0, 0))[3], 0)
            self.assertEqual(actual.getpixel((size // 2, size // 2))[3], 255)
            # Every size must retain light, medium and navy pixels.
            pixels = list(actual.getdata())
            for lo, hi in [(0, 90), (90, 170), (170, 220)]:
                self.assertTrue(any(lo <= r < hi and b > r and b > g and a == 255
                                    for r, g, b, a in pixels), (size, lo, hi))

    def test_connected_mark_draws_the_same_crest(self):
        source = (ROOT / 'Sources/SoftmaxApp/SoftmaxConnectedMark.swift').read_text()
        for band in ET.parse(ROOT / 'Design/SoftmaxMark.svg').getroot().findall('s:path', NS):
            self.assertIn('"' + band.attrib['d'] + '"', source)
            fill = band.attrib['fill']
            self.assertIn(f'red: 0x{fill[1:3]} / 255, green: 0x{fill[3:5]} / 255, blue: 0x{fill[5:]} / 255', source)

    def test_every_state_and_animation_preserves_complete_black_crest(self):
        bands = ET.parse(ROOT / 'Design/SoftmaxMark.svg').getroot().findall('s:path', NS)
        canonical = [b.attrib['d'] for b in bands]
        sources = list((ROOT / 'Design/MenuBar').rglob('*.svg'))
        self.assertGreaterEqual(len(sources), 11)
        for source in sources:
            root = ET.parse(source).getroot()
            self.assertEqual(root.attrib['viewBox'], '0 0 18 18')
            crest = root.find('s:g/s:g', NS)
            self.assertIsNotNone(crest, source)
            self.assertEqual([p.attrib['d'] for p in crest], canonical)
            self.assertEqual([p.attrib['fill'] for p in crest], ['#000'] * 3)
            self.assertFalse(root.findall('.//s:rect', NS), source)
            for element in root.iter():
                for attribute in ['fill', 'stroke']:
                    if attribute in element.attrib:
                        self.assertIn(element.attrib[attribute], ['none', '#000'])
                self.assertNotIn('opacity', element.attrib)
        animation = json.loads((ROOT / 'Design/MenuBar/animations.json').read_text())
        for frames in animation['states'].values():
            self.assertEqual(len(frames), 4)
            self.assertEqual(len({(ROOT / 'Design' / p).read_text() for p in frames}), 2)
        states = [(ROOT / f'Design/MenuBar/{s}-18@1x.svg').read_text()
                  for s in ['idle', 'thinking', 'offline', 'error', 'update']]
        self.assertEqual(len(set(states)), 5)


if __name__ == '__main__':
    unittest.main()
