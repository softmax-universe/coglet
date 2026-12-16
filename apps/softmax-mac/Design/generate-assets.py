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

# App identity uses the same indigo/lavender endpoints as the native UI. Keep
# presentation-only Face poses unchanged; they are not the application icon.
tokens = json.loads((ROOT / 'DesignTokens.json').read_text())
light, dark = tokens['color']['light'], tokens['color']['dark']
master = svg(
    '<defs><linearGradient id="brand" x1="0" y1="0" x2="1" y2="1">'
    f'<stop stop-color="{light["accent"]}"/>'
    f'<stop offset="1" stop-color="{dark["accent"]}"/>'
    '</linearGradient></defs>'
    f'<rect x="56" y="56" width="912" height="912" rx="206" fill="{dark["background"]}"/>'
    + face(color='url(#brand)').replace('#101917', dark['background']))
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
    body = '<rect x="3" y="4" width="12" height="10" rx="5" fill="none" stroke="#000" stroke-width="1.5"/>'
    if state == 'listening':
        body += ''.join(f'<rect x="{6+j*2.5}" y="{7-(j+frame)%2}" width="1" height="{4+2*((j+frame)%2)}" rx=".5"/>' for j in range(3))
    elif state == 'speaking':
        body += f'<rect x="6" y="7" width="1.5" height="2" rx=".75"/><rect x="10.5" y="7" width="1.5" height="2" rx=".75"/><rect x="7" y="10.5" width="4" height="{1+frame%3*.6}" rx=".5"/>'
    elif state == 'thinking':
        body += '<circle cx="6" cy="9" r=".8"/><circle cx="9" cy="9" r=".8"/><circle cx="12" cy="9" r=".8"/>'
    else:
        # Preserve the idle mark (outline + eyes) even when disconnected/errored.
        # Indicators live outside the face, with transparent space between them
        # and the outline; template images must not use a white knockout.
        body += '<rect x="6" y="7" width="1.5" height="3" rx=".75"/><rect x="10.5" y="7" width="1.5" height="3" rx=".75"/>'
        if state == 'offline':
            body += '<circle cx="16" cy="15.5" r="1.5" fill="none" stroke="#000" stroke-width="1"/>'
        elif state == 'error':
            body += '<path d="M16 12.5v2" stroke="#000" stroke-width="1.25" stroke-linecap="round"/><circle cx="16" cy="16.25" r=".65"/>'
        elif state == 'update':
            body += '<circle cx="15" cy="3" r="2.5"/>'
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
