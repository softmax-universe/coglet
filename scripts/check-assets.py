#!/usr/bin/env python3
"""Dependency-free asset contract checks, including every PNG size and SVG alpha source."""
import json
import struct
import sys
import xml.etree.ElementTree as ET
import zlib
from pathlib import Path

ROOT = Path(sys.argv[1]) if len(sys.argv)>1 else Path(__file__).resolve().parents[1]/'apps/softmax-mac/Design'
APP_ICON = ROOT.parent / 'Sources/SoftmaxApp/Resources/Assets.xcassets/AppIcon.appiconset'
checks=0

def require(ok, message):
    global checks
    assert ok, message
    checks+=1

def png_size(path):
    data=path.read_bytes()
    require(data[:8]==b'\x89PNG\r\n\x1a\n',f'{path}: PNG signature')
    offset=8
    chunks=[]
    while offset<len(data):
        size=struct.unpack('>I',data[offset:offset+4])[0]
        kind=data[offset+4:offset+8]
        chunk=data[offset+8:offset+8+size]
        crc=struct.unpack('>I',data[offset+8+size:offset+12+size])[0]
        require(zlib.crc32(kind+chunk)&0xffffffff==crc,f'{path}: CRC')
        chunks.append(kind)
        offset+=size+12
    require(chunks[0]==b'IHDR' and chunks[-1]==b'IEND' and b'IDAT' in chunks,f'{path}: complete PNG')
    return struct.unpack('>II',data[16:24])

try:
    manifest=json.loads((APP_ICON/'Contents.json').read_text())
    expected={(f'{s}x{s}',f'{scale}x') for s in [16,32,128,256,512] for scale in [1,2]}
    images=manifest['images']
    require(len(images)==10,'Exactly ten macOS icon slots')
    require({(x['size'],x['scale']) for x in images}==expected,'Every required macOS icon size and scale')
    require(len({x['filename'] for x in images})==10,'Unique icon files')
    for image in images:
        require(image['idiom']=='mac','mac idiom')
        pixels=int(image['size'].split('x')[0])*int(image['scale'][0])
        require(png_size(APP_ICON/image['filename'])==(pixels,pixels),f'{image}: pixel size')
    master=ET.parse(ROOT/'AppIcon.svg').getroot()
    require(master.attrib['viewBox']=='0 0 1024 1024','1024 master SVG')
    def check_menu_svg(p):
        svg=ET.parse(p).getroot()
        require(svg.attrib['width']=='18' and svg.attrib['height']=='18',f'{p}: correct size')
        require(svg.attrib['viewBox']=='0 0 18 18',f'{p}: viewBox')
        for node in svg.iter():
            for key in ['fill','stroke']:
                require(node.attrib.get(key,'#000') in ['#000','none'],f'{p}: monochrome only')
            require('href' not in node.attrib and 'style' not in node.attrib,f'{p}: no remote assets or inline styles')
    states=['idle','listening','thinking','speaking','offline','update','error']
    # Only the canonical 18 pt @1x vector is committed; compile-design.py renders the PDFs from it.
    require({p.name for p in (ROOT/'MenuBar').glob('*.svg')}=={f'{s}-18@1x.svg' for s in states},'exactly seven canonical static templates')
    for state in states:
        check_menu_svg(ROOT/f'MenuBar/{state}-18@1x.svg')
    animation=json.loads((ROOT/'MenuBar/animations.json').read_text())
    require(animation['frameDurationMs']==160,'Animation timing')
    referenced=set()
    for state in ['listening','speaking']:
        frames=animation['states'][state]
        require(len(frames)==4,f'{state}: four frames')
        for path in frames:
            require(path.endswith('-18@1x.svg'),f'{path}: canonical 18 pt @1x frame only')
            check_menu_svg(ROOT/path)
            referenced.add(path)
        require(len({(ROOT/path).read_bytes() for path in frames})>1,f'{state}: frames change')
    on_disk={p.relative_to(ROOT).as_posix() for p in (ROOT/'MenuBar/animated').glob('*.svg')}
    require(on_disk==referenced,'every animation SVG is referenced and none are orphaned')
    require(len({(ROOT/path).read_bytes() for path in referenced})==len(referenced),'animation frames are deduplicated')
    for scale in [1,2]:
        require(png_size(ROOT/f'DMG/background@{scale}x.png')==(660*scale,440*scale),'DMG dimensions')
    for name in ['welcome','permissions','hub']:
        ET.parse(ROOT/f'Onboarding/{name}.svg');checks+=1
    # listening/sleeping are byte-identical to idle/thinking and are not committed separately.
    require({p.name for p in (ROOT/'Face').glob('*.svg')}=={f'{s}.svg' for s in ['idle','thinking','speaking','happy','concerned']},'five distinct Face poses')
    for state in ['idle','thinking','speaking','happy','concerned']:
        ids={n.attrib.get('id') for n in ET.parse(ROOT/f'Face/{state}.svg').iter()}
        require({'head','eyes','mouth'}<=ids,f'{state}: layered Face')
    tokens=json.loads((ROOT/'DesignTokens.json').read_text())
    swift=(ROOT/'DesignTokens.swift').read_text()
    for group in ['font','radius','motion']:
        for name,value in tokens[group].items():
            if isinstance(value,(float,int)):
                require(f'static let {group}{name[0].upper()+name[1:]}: CGFloat = {value}\n' in swift,f'Swift token {group}.{name}')
    require('['+', '.join(map(str,tokens['space']))+']' in swift,'Swift spacing')
    for theme,colors in tokens['color'].items():
        for name,value in colors.items():
            rgb=[int(value[i:i+2],16)/255 for i in [1,3,5]]
            line=f'static let {name} = Color(.sRGB, red: {rgb[0]:.9f}, green: {rgb[1]:.9f}, blue: {rgb[2]:.9f}, opacity: 1)'
            require(line in swift,f'Swift color {theme}.{name}')
    def lum(c):
        values=[int(c[i:i+2],16)/255 for i in [1,3,5]]
        return sum(w*(v/12.92 if v<=.04045 else ((v+.055)/1.055)**2.4) for w,v in zip([.2126,.7152,.0722],values))
    for theme,c in tokens['color'].items():
        # The same brand tint is used in both standard and increased-contrast
        # modes (including links and the explicit selection/focus outline).
        for fg,bg in [('ink','surface'),('ink','background'),('muted','surface'),('muted','background'),('accentInk','accent'),('accent','surface'),('accent','background'),('danger','surface'),('danger','background')]:
            a,b=sorted([lum(c[fg]),lum(c[bg])]);ratio=(b+.05)/(a+.05)
            require(ratio>=4.5,f'{theme} {fg}/{bg} contrast {ratio:.2f}')
            print(f'contrast {theme} {fg}/{bg}: {ratio:.2f}:1')
    print(f'PASS: {checks} asset contract checks; ten icon slots; 7 static templates; {len(referenced)} unique animation SVGs.')
except (AssertionError, OSError, ValueError, KeyError, ET.ParseError, struct.error) as e:
    print(f'FAIL: {e}',file=sys.stderr)
    sys.exit(1)
