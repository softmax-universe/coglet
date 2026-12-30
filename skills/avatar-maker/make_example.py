#!/usr/bin/env python3
"""Make an editable pack from bundled assets, without model/service calls."""
import argparse
import json
from pathlib import Path
import shutil
from validate import ROLES, bear, validate

REPO = Path(__file__).resolve().parents[2]
ASSETS = REPO / 'apps/softmax-mac/BearKit/Assets'


def example(destination):
    destination = Path(destination)
    destination.mkdir(parents=True, exist_ok=False)
    names = ['01-biscuit', '04-pebble', '07-bramble']
    avatars = []
    for name in names:
        aid = name[3:]
        shutil.copyfile(ASSETS / (name + '.bear'), destination / (aid + '.bear'))
        avatars.append({'id': aid, 'file': aid + '.bear', 'profile': 'bearkit-1'})
    original = bear(destination / 'biscuit.bear')['palette']
    colors = dict(original, main='#557e90', light='#eef4e8', outfit='#c77750', bg='#e0eee8')
    fits = {a['id']: {'offset': [0, -0.06, 0], 'scale': [1, 1, 1]} for a in avatars}
    # Rigid accessories, deliberately not a deformable shirt or replacement baked clothing.
    outfits = [
        {'id': 'neckerchief', 'point': 'chest', 'role': 'outfit',
         'vertices': [[-0.32, 0, 0.12], [0.32, 0, 0.12], [0, -0.04, -0.35]],
         'triangles': [[0, 1, 2]], 'fits': fits},
        {'id': 'pocket', 'point': 'chest', 'role': 'trim',
         'vertices': [[-0.18, 0, -0.08], [0.18, 0, -0.08], [0.16, -0.02, -0.38], [-0.16, -0.02, -0.38]],
         'triangles': [[0, 1, 2], [0, 2, 3]], 'fits': fits},
    ]
    m = {'version': 1, 'id': 'coastal', 'avatars': avatars,
         'styles': [], 'colors': [{'id': 'sea-glass', 'roles': colors}],
         'behaviors': [{'id': 'gentle-nod', 'length': 2, 'loop': False,
                        'keys': {'h_pitch': [[0, 0], [0.5, 8], [1, -3], [2, 0]]}}],
         'outfits': outfits, 'choice': {'avatar': 'biscuit', 'style': 'original',
                                      'colors': 'sea-glass', 'behavior': 'gentle-nod', 'outfit': 'neckerchief'}}
    (destination / 'pack.json').write_text(json.dumps(m, indent=2) + '\n')
    validate(destination)
    return m


def fit_sheet(root, output):
    """Six attachment diagrams; deliberately not a native renderer screenshot."""
    m = validate(root)
    svg = ['<svg xmlns="http://www.w3.org/2000/svg" width="900" height="680" viewBox="0 0 900 680">',
           '<rect width="900" height="680" fill="#e0eee8"/>',
           '<text x="20" y="24">Attachment fit diagrams — rest pose, not renderer qualification</text>']
    for row, o in enumerate(m['outfits']):
        for col, a in enumerate(m['avatars']):
            h = bear(Path(root) / a['file'])
            x, y = 150 + col * 300, 315 + row * 320
            def ellipse(cx, cz, rx, rz):
                return f'<ellipse cx="{x+cx*65}" cy="{y-cz*65}" rx="{rx*65}" ry="{rz*65}" fill="#b99068" stroke="#60452f"/>'
            r = h['rig']
            svg.append(ellipse(0, r['bz'], r['bodyR'][0], r['bodyR'][2]))
            svg.append(ellipse(r['hc'][0], r['hc'][2], r['headR'][0], r['headR'][2]))
            for ear in ('earR', 'earL'):
                svg.append(ellipse(r[ear][0], r[ear][2], 0.2, 0.2))
            fit = o['fits'][a['id']]
            point = h['points'][o['point']][1]
            for tri in o['triangles']:
                pts = []
                for i in tri:
                    v = o['vertices'][i]
                    p = [point[k] + fit['offset'][k] + v[k]*fit['scale'][k] for k in range(3)]
                    pts.append(f'{x+p[0]*65},{y-p[2]*65}')
                svg.append(f'<polygon points="{" ".join(pts)}" fill="#c77750" stroke="#733e30"/>')
            svg.append(f'<text x="{x-95}" y="{y+24}">{a["id"]}: {o["id"]}</text>')
    svg.append('</svg>')
    Path(output).write_text('\n'.join(svg) + '\n')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('destination', type=Path)
    parser.add_argument('--fit-sheet', type=Path)
    args = parser.parse_args()
    example(args.destination)
    if args.fit_sheet:
        fit_sheet(args.destination, args.fit_sheet)
    print('Created a new color scheme, behavior and two fitted accessories; no network or model cost.')
