"""Colour schemes, independent of the bear. schemes/schemes.json maps colour ROLES to colours and never names a bear.
A bear says which role each of its accessories plays (TRIMS, by the accessory's own colour). resolve() is mirrored in live/ (Palette.swift)."""
import json, os, numpy as np
import geo, mats
R = os.path.dirname(os.path.dirname(os.path.abspath(__file__))); DATA = json.load(open(R+'/schemes/schemes.json')); ROLES = DATA['roles']; SCHEMES = {s['name']: s for s in DATA['schemes']}
BODY = ('main', 'light', 'inner', 'pad', 'belly', 'muzzle', 'ear', 'arm', 'foot'); OUTFIT = ('dark', 'pants', 'denim')   # what the ten specs call their second body colour
TRIMS = {1: {'#e2574c': 'trim'}, 2: {'#6fa35a': 'trim'}, 3: {'#f0b23e': 'trim', '#fff0cf': 'trim2'}, 4: {}, 5: {'#ffd23f': 'trim'}, 6: {'#e8604f': 'trim', '#f2705d': 'trim'}, 7: {'#fff0dc': 'stitch', '#6d9a4c': 'trim'}, 8: {},
         9: {'#3f6396': 'outfit', '#f2b632': 'trim', '#f0b75a': 'stitch', '#4d7a8c': 'trim2'}, 10: {'#3c3f94': 'trim', '#f6c95a': 'trim2', '#fff7ea': 'light'}}
UNDER_EYE = {4: 'outfit'}   # eyes that do not sit on the main colour
def hx(c): return tuple(int(c[i:i+2], 16) for i in (1, 3, 5))
def tohex(v): return '#%02x%02x%02x' % tuple(int(max(0, min(255, round(x)))) for x in v)
def lum(c): r, g, b = hx(c); return (.2126*r+.7152*g+.0722*b)/255
def grey(c): return tohex([lum(c)*255]*3)
def mix(a, b, k): return tohex([x*(1-k)+y*k for x, y in zip(hx(a), hx(b))])

def original(S):
    """The bear's own colours as a full role palette."""
    c = S['col']; o = next((c[k] for k in OUTFIT if k in c), c['main']); t = {r: h for h, r in reversed(list(TRIMS[S['num']].items()))}; e = S['eye']; line = S.get('line', S.get('mouthcol', '#6b2230'))
    P = {k: c.get(k, c['main']) for k in BODY}; P['belly'] = c.get('belly', c['light']); P['muzzle'] = c.get('muzzle', c['light'])
    lid = e.get('lid') or tohex(np.array(hx(c['main']))*(.9 if S.get('fur') else 1))
    P.update(outfit=o, trim=t.get('trim', c['inner']), trim2=t.get('trim2', c['light']), stitch=t.get('stitch', c['light']), nose=S['nose'].get('col', '#2b1a17'), brow=S['brow']['col'], lid=lid, lash=e.get('lash', '#2a1a16'), iris=e.get('iris', '#3a2014'),
             white=e.get('white', '#fbf7f0'), blush=(S.get('blush') or {}).get('col', c['inner']), mouth=S.get('mouthcol', '#6b2230'), tongue=S.get('tongue', '#e8808a'), bg=S['bg']); return P
def resolve(S, name):
    """-> palette by role, iris ring size, pupil size, mono flag."""
    q = SCHEMES[name]; ri, rp = S['eye'].get('ri', 2.0), S['eye'].get('rp', .8)
    if 'colors' not in q: return original(S), ri, rp, False
    P = dict(q['colors']); [P.setdefault(k, P['main']) for k in ('ear', 'arm', 'foot')]; P.setdefault('white', '#ffffff'); P.setdefault('tongue', '#e8808a'); u = P[UNDER_EYE.get(S['num'], 'main')]; dark = lum(u) < .42
    P['lid'] = mix(u, '#ffffff', .03) if dark else mix(u, '#000000', .06); P['lash'] = mix(u, P['light'], .8) if dark else mix(P['nose'], '#000000', .3)
    if dark: ri = min(ri, 1.06); rp = min(rp, .74)
    return P, ri, rp, bool(q.get('mono'))
def apply(S, name):
    S['arcs'] = True
    if name == 'original': return S
    P, ri, rp, mono = resolve(S, name); L = {k: geo.lin(v) for k, v in P.items()}; S['col'] = {**{k: L[k] for k in BODY}, **{k: L['outfit'] for k in OUTFIT if k in S['col']}}
    S['bg'] = P['bg']; S['mouthcol'] = L['mouth']; S['line'] = L['stitch'] if lum(P['muzzle']) < .4 else L['mouth']; S['tongue'] = L['tongue']; S['nose'] = {**S['nose'], 'col': L['nose']}; S['brow'] = {**S['brow'], 'col': L['brow']}
    S['eye'] = {**S['eye'], 'ri': ri, 'rp': rp, **{k: L[k] for k in ('lid', 'lash', 'iris', 'white')}}
    if S.get('blush'): S['blush'] = {**S['blush'], 'col': L['blush']}
    d = lum(P['main']); S['fglow'] = min(S.get('fglow', 0), .1*d)
    geo.RECOLOR.update({h: P[r] for h, r in TRIMS[S['num']].items()}); geo.RECOLOR['*'] = grey if mono else None
    m = hx(P['main']); mats.SSSR = tuple(.25+.6*x/max(m) for x in m) if d > .3 else None; mats.SSSK = 1 if d > .3 else .15
    return S
