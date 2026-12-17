#!/usr/bin/env python3
"""Rebuild committed exports: uv run --with cairosvg --with pillow generate-assets.py."""
from pathlib import Path
import json
import math
import cairosvg

ROOT = Path(__file__).resolve().parent
APP_ICON = ROOT.parent / 'Sources/SoftmaxApp/Resources/Assets.xcassets/AppIcon.appiconset'
STATES = ['idle', 'listening', 'thinking', 'speaking', 'offline', 'update', 'error']

def save(name, value):
    p = ROOT / name
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(value + '\n')

def svg(body, w=1024, h=None):
    return f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h or w}" viewBox="0 0 {w} {h or w}">{body}</svg>'

def png(source, target, width, height=None):
    p = ROOT / target
    p.parent.mkdir(parents=True, exist_ok=True)
    cairosvg.svg2png(bytestring=source.encode(), write_to=str(p), output_width=width, output_height=height or width)

def face(state='idle', color='#87EFBC', frame=0):
    eye_height = 80 if state != 'thinking' else 26
    mouth = 40 + (frame % 3) * 12 if state == 'speaking' else 16
    return f'<g id="head"><rect x="212" y="212" width="600" height="600" rx="260" fill="{color}"/></g><g id="eyes" fill="#101917"><rect x="360" y="390" width="58" height="{eye_height}" rx="29"/><rect x="606" y="390" width="58" height="{eye_height}" rx="29"/></g><g id="mouth"><rect x="428" y="570" width="168" height="{mouth}" rx="{mouth/2}" fill="#101917"/></g>'

# Exact visually verified 0..100 crest paths and sampled colors supplied by the
# owner. Keep one geometry for color and template exports; Face is unrelated.
TOP_BAND = 'M 47 6 C 49 3, 53 3, 56 7 L 72 24 C 75 27, 74 33, 69 40 C 62 49, 51 52, 39 48 C 28 44, 18 45, 11 53 C 8 56, 6 54, 8 49 C 14 35, 31 17, 47 6 Z'
MID_BAND = 'M 80 31 C 82 28, 85 31, 84 37 C 82 52, 74 67, 61 74 C 48 80, 35 76, 23 74 C 15 72, 9 75, 5 79 C 2 82, 2 76, 4 70 C 9 57, 21 51, 35 55 C 48 59, 61 57, 70 46 C 75 40, 78 35, 80 31 Z'
BOT_BAND = 'M 89 45 C 91 42, 94 46, 95 54 C 97 65, 98 76, 97 84 C 95 92, 87 96, 75 96 L 25 96 C 11 96, 4 92, 3 85 C 2 80, 7 77, 15 78 C 27 79, 41 85, 57 82 C 73 79, 84 65, 89 45 Z'
BANDS = [(TOP_BAND, '#BBCCF3'), (MID_BAND, '#859EBE'), (BOT_BAND, '#0F285B')]

def crest(monochrome=False):
    return ''.join(f'<path d="{path}" fill="{"#000" if monochrome else color}"/>'
                   for path, color in BANDS)

save('SoftmaxMark.svg', svg(crest(), 100))

master = svg(
    '<rect x="56" y="56" width="912" height="912" rx="206" fill="#FFFFFF"/>'
    '<g transform="translate(152 162) scale(7.2)">'
    + crest() + '</g>')
save('AppIcon.svg', master)
entries = []
for size in [16, 32, 128, 256, 512]:
    for scale in [1, 2]:
        filename = f'icon-{size}@{scale}x.png'
        png(master, APP_ICON / filename, size * scale)
        entries.append({'idiom':'mac', 'size':f'{size}x{size}', 'scale':f'{scale}x', 'filename':filename})
save(APP_ICON / 'Contents.json', json.dumps({'images':entries,'info':{'author':'xcode','version':1}}, indent=2))

# NSImage.isTemplate = true; black fill only, transparent background.
def menu(state, frame=0):
    # Keep the complete crest fixed across states. Its real negative-space
    # channels remain transparent (never white knockouts in a template image).
    scale = '.14' if state in ['offline', 'error', 'update'] else '.15'
    body = f'<g transform="translate(1.5 1.5) scale({scale})">' + crest(True) + '</g>'
    if state in ['listening', 'speaking']:
        # Two quiet side-wave poses; shared frames retain the 4-frame cadence.
        reach = .5 + (frame % 2) * .6
        x = 16.8 if state == 'speaking' else 1.1
        direction = 1 if state == 'speaking' else -1
        body += (f'<path d="M{x} 6.5q{direction*reach} 2.5 0 5" fill="none" '
                 'stroke="#000" stroke-width=".8" stroke-linecap="round"/>')
    elif state == 'thinking':
        body += '<circle cx="15.8" cy="3" r=".9"/>'
    elif state == 'offline':
        body += '<path d="M15.4 15.8l1.6-1.6" fill="none" stroke="#000" stroke-width="1" stroke-linecap="round"/>'
    elif state == 'error':
        body += '<path d="M16.2 12.7v1.7" stroke="#000" stroke-width="1" stroke-linecap="round"/><circle cx="16.2" cy="16" r=".55"/>'
    elif state == 'update':
        body += '<circle cx="15.8" cy="3" r="1.4"/>'
    return body

# Only the canonical 18 pt @1x vector is emitted: scripts/compile-design.py renders
# every native PDF (an 18 pt page) from it; other sizes/scales were never consumed.
import shutil
shutil.rmtree(ROOT / 'MenuBar', ignore_errors=True)

def menu_svg(state, frame=0):
    return svg(f'<g fill="#000" transform="scale(1.0)">{menu(state, frame)}</g>', 18)

FRAME_COUNT = 4
animation = {'frameDurationMs':160, 'reduceMotion':'use static state icon', 'states':{}}
for state in STATES:
    save(f'MenuBar/{state}-18@1x.svg', menu_svg(state))
    if state in ['listening','speaking']:
        # Repeated frames (listening alternates, speaking cycles mod 3) share one file;
        # animations.json keeps FRAME_COUNT entries so playback order is unchanged.
        canonical, paths = {}, []
        for frame in range(FRAME_COUNT):
            source = menu_svg(state, frame)
            if source not in canonical:
                canonical[source] = f'MenuBar/animated/{state}-{frame}-18@1x.svg'
                save(canonical[source], source)
            paths.append(canonical[source])
        animation['states'][state] = paths
save('MenuBar/animations.json',json.dumps(animation,indent=2))

# listening reuses idle and sleeping reuses thinking (byte-identical poses), so only the
# five distinct layered poses are committed; consumers resolve FACE_ALIASES.
shutil.rmtree(ROOT / 'Face', ignore_errors=True)
for state in ['idle','thinking','speaking','happy','concerned']:
    rendered = face(state)
    if state == 'happy':
        rendered += '<path id="expression" d="M420 600q92 90 184 0" fill="none" stroke="#101917" stroke-width="20" stroke-linecap="round"/>'
    elif state == 'concerned':
        rendered += '<path id="expression" d="m350 340 80 30m164 0 80-30" fill="none" stroke="#101917" stroke-width="18" stroke-linecap="round"/>'
    save(f'Face/{state}.svg',svg(rendered))
save('Face/motion.json',json.dumps({'status':'presentation-only; expression protocol is not specified', 'layers':['head','eyes','mouth','expression'], 'channels':{'blink':{'range':[0,1],'durationMs':120,'idleIntervalMs':[3800,6200]},'gazeX':{'range':[-18,18],'unit':'master SVG units'},'gazeY':{'range':[-12,12],'unit':'master SVG units'},'mouthOpen':{'range':[0,1],'height':[16,88],'smoothingMs':70},'listenScale':{'range':[1,1.025],'periodMs':1100},'expressionBlend':{'range':[0,1],'durationMs':180}},'reduceMotion':{'listenScale':1,'blink':0,'expressionBlend':'instant','mouthOpen':'static speaking pose'},'ownership':'surface presentation interpolates; coglet chooses semantic expression after ADR'},indent=2))

for name, body in {
    'welcome': '<rect x="100" y="80" width="440" height="250" rx="20" fill="none" stroke="#64766E" stroke-width="6"/><path d="M260 370h120m-60-40v40" stroke="#64766E" stroke-width="6"/><g transform="translate(185 50) scale(.26)">'+face()+'</g>',
    'permissions':'<rect x="130" y="80" width="380" height="250" rx="25" fill="none" stroke="#64766E" stroke-width="6"/><rect x="284" y="115" width="72" height="130" rx="36" fill="#87EFBC"/><path d="M260 205v10a60 60 0 0 0 120 0v-10m-60 70v35m-35 0h70" fill="none" stroke="#64766E" stroke-width="8"/>',
    'hub':'<rect x="80" y="130" width="160" height="140" rx="20" fill="#87EFBC"/><rect x="400" y="130" width="160" height="140" rx="20" fill="none" stroke="#64766E" stroke-width="6"/><path d="M260 200h120m-20-20 20 20-20 20" fill="none" stroke="#64766E" stroke-width="6"/>'
}.items():
    save(f'Onboarding/{name}.svg',svg(body,640,400))
dmg = svg('<rect width="660" height="440" fill="#F4F7F5"/><text x="50" y="64" font-family="sans-serif" font-size="26" fill="#101917">Softmax for Mac</text><text x="50" y="98" font-family="sans-serif" font-size="15" fill="#43574C">Drag Softmax to Applications.</text><path d="M280 230h100m-18-18 18 18-18 18" fill="none" stroke="#43574C" stroke-width="3"/><text x="50" y="395" font-family="sans-serif" font-size="13" fill="#43574C">Open Softmax from Applications to finish setup.</text>',660,440)
save('DMG/background.svg',dmg)
for scale in [1,2]:
    png(dmg,f'DMG/background@{scale}x.png',660*scale,440*scale)

tokens = json.loads((ROOT/'DesignTokens.json').read_text())
save('DesignTokens.json',json.dumps(tokens,indent=2))
# Swift artifact intentionally generated from the exact JSON; validation compares bytes.
def swift_tokens(t):
    lines=['// Generated by generate-assets.py. Do not edit.', 'import SwiftUI', '', 'enum SoftmaxDesignTokens {']
    for group in ['font','radius','motion']:
        for name,value in t[group].items():
            if isinstance(value,(float,int)):
                lines.append(f'    static let {group}{name[0].upper()+name[1:]}: CGFloat = {value}')
    lines.append('    static let spacing: [CGFloat] = ['+', '.join(map(str,t['space']))+']')
    for theme,colors in t['color'].items():
        lines.append(f'    enum {theme.title()} {{')
        for name,value in colors.items():
            rgb=[int(value[i:i+2],16)/255 for i in [1,3,5]]
            lines.append(f'        static let {name} = Color(.sRGB, red: {rgb[0]:.9f}, green: {rgb[1]:.9f}, blue: {rgb[2]:.9f}, opacity: 1)')
        lines.append('    }')
    return '\n'.join(lines+['}'])+'\n'
save('DesignTokens.swift',swift_tokens(tokens).rstrip())
print('Generated iconset, menu vectors (18 pt @1x, deduplicated frames), Face layers, onboarding, DMG, tokens.')
