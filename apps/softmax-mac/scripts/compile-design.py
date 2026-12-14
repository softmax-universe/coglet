#!/usr/bin/env python3
"""Compile design SVGs into native PDF template image sets (uv --with cairosvg)."""
from pathlib import Path
import json
import cairosvg

root = Path(__file__).resolve().parents[1]
assets = root / 'Sources/SoftmaxApp/Resources/Assets.xcassets'
assets.mkdir(parents=True, exist_ok=True)
(assets / 'Contents.json').write_text(json.dumps({'info': {'author': 'xcode', 'version': 1}}))
iconset = assets / 'AppIcon.appiconset'
for image in json.loads((iconset / 'Contents.json').read_text())['images']:
    pixels = int(image['size'].split('x')[0]) * int(image['scale'][:-1])
    cairosvg.svg2png(url=str(root / 'Design/AppIcon.svg'),
                    write_to=str(iconset / image['filename']),
                    output_width=pixels, output_height=pixels)
for source in sorted((root / 'Design/MenuBar').rglob('*18@1x.svg')):
    name = source.stem.replace('-18@1x', '')
    target = assets / f'menu-{name}.imageset'
    target.mkdir(exist_ok=True)
    # PDF pages use points: compile at 72 dpi so 18 CSS px stays 18 AppKit pt.
    cairosvg.svg2pdf(url=str(source), write_to=str(target / 'template.pdf'), dpi=72)
    (target / 'Contents.json').write_text(json.dumps({
        'images': [{'idiom': 'universal', 'filename': 'template.pdf'}],
        'info': {'author': 'xcode', 'version': 1},
        'properties': {'preserves-vector-representation': True, 'template-rendering-intent': 'template'}
    }, indent=2) + '\n')
print('Compiled AppIcon and native menu template PDFs.')
for source in sorted((root / 'Design/Onboarding').glob('*.svg')):
    target = assets / f'onboarding-{source.stem}.imageset'
    target.mkdir(exist_ok=True)
    cairosvg.svg2pdf(url=str(source), write_to=str(target / 'artwork.pdf'))
    (target / 'Contents.json').write_text(json.dumps({
        'images': [{'idiom': 'universal', 'filename': 'artwork.pdf'}],
        'info': {'author': 'xcode', 'version': 1},
        'properties': {'preserves-vector-representation': True, 'template-rendering-intent': 'original'}
    }, indent=2) + '\n')
