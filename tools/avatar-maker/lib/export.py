"""Export for the live renderer: blender -b --factory-startup -P lib/export.py -- 07 [08 ...] | props
Writes live/Assets/NN-name.bear (low mesh, node map, baked texture, spec) and live/Assets/props.bear. Format: live/README.md."""
import sys, os, glob, json, struct, zlib, math, importlib.util, time
R = os.path.dirname(os.path.dirname(os.path.abspath(__file__))); sys.path[:0] = [R+'/lib', R+'/bears']
import bpy, numpy as np, geo, mats, anim, bear, stage, player, propmesh, schemes
from mathutils import Vector
from mathutils.bvhtree import BVHTree
OUT = R+'/live/Assets'; os.makedirs(OUT, exist_ok=True); ROLES = schemes.ROLES; RI = {r: i for i, r in enumerate(ROLES)}; NR = len(ROLES)
NODES = ['world', 'body', 'head', 'earR', 'earL', 'arm1R', 'arm2R', 'arm1L', 'arm2L', 'footR', 'footL', 'muzzle', 'tongue']+[a+x for x in 'RL' for a in ('eye', 'ball', 'lidU', 'lidD', 'lashU', 'lashD', 'glint', 'brow', 'cheek', 'arch', 'arcb')]+['sway0', 'sway1']; NI = {n: i for i, n in enumerate(NODES)}
MAT = dict(body=0, muzzle=1, mouth=2, eye=3, glint=4, lid=5, line=6, nose=7, tongue=8, cloth=9, gloss=10, blush=11, prop=12)
VT = np.dtype([('p', '<f4', 3), ('n', 'i1', 4), ('uv', '<u2', 2), ('b', 'u1', 4), ('r', 'u1', 4), ('f', '<f2', 2), ('fur', 'u1', 4)]); assert VT.itemsize == 36
SIG = {1: ['Dot'], 2: ['Mini'], 3: ['Question'], 4: ['Gear'], 5: ['Bulb'], 6: ['Cloud', 'flake'], 7: ['Magnifier'], 8: ['MugCtl', 'Steam'], 9: ['NoteCtl', 'PencilCtl'], 10: ['star', 'link']}
SWAY = {2: ['leaf'], 3: ['tail'], 7: ['leaf', 'leaf.001'], 10: ['cap', 'pom']}
SWAYC = {2: [[['h_pitch', 0, -.4], ['eL', 0, .5], ['eR', 1, .4]]], 3: [[['b_pitch', 0, -.8], ['h_pitch', 0, -.4], ['b_tilt', 1, 1.5], ['eL', 1, .3]]], 7: [[['eL', 1, -.6], ['h_pitch', 1, -.7]], [['eL', 1, .6], ['h_pitch', 1, .7]]], 10: [[['h_pitch', 0, -.15]], [['h_tilt', 1, -1.5], ['eR', 1, .8]]]}

# ---- welding aware geometry: cube spheres keep six separate charts so every face has clean texture coordinates
_cube, _vn, _make = geo.cube_sphere, geo.vert_normals, geo.make
def cube_open(n):
    a = np.tan(np.linspace(-math.pi/4, math.pi/4, n+1)); U, W = np.meshgrid(a, a, indexing='ij'); o = np.ones_like(U); V, F = [], []
    for k, ax in enumerate(((o, U, W), (-o, W, U), (W, o, U), (U, -o, W), (U, W, o), (W, U, -o))):
        P = np.stack(ax, -1).reshape(-1, 3); V.append(P/np.linalg.norm(P, axis=1)[:, None]); i, j = np.meshgrid(np.arange(n), np.arange(n), indexing='ij'); q = (i*(n+1)+j).ravel()+k*(n+1)**2; F.append(np.stack([q, q+n+1, q+n+2, q+1], 1))
    return np.concatenate(V), np.concatenate(F)
def weld_normals(V, F):
    V = np.asarray(V, float); F = np.asarray(F); n = np.cross(V[F[:, 2]]-V[F[:, 0]], V[F[:, 3 if F.shape[1] > 3 else 2]]-V[F[:, 1]]); N = np.zeros_like(V); [np.add.at(N, F[:, k], n) for k in range(F.shape[1])]
    _, inv = np.unique(np.round(V, 4), axis=0, return_inverse=True); inv = inv.reshape(-1); A = np.zeros((inv.max()+1, 3)); np.add.at(A, inv, N); N = A[inv]; return N/np.maximum(np.linalg.norm(N, axis=1)[:, None], 1e-12)
def octa(n): n = n/np.maximum(np.abs(n).sum(1), 1e-9)[:, None]; e = n[:, :2].copy(); m = n[:, 2] < 0; e[m] = (1-np.abs(n[m][:, 1::-1]))*np.where(n[m][:, :2] >= 0, 1, -1); return e
class Rec(bear.Bear):
    """High resolution pass: records surfaces instead of making objects."""
    def rel(s): pass
    def eyes(s): pass
    brows = muzzle = cheeks = eyes
    def fuzz(s, name, V, F, col, parent, seed, share=1., mask=None, length=1., **k):
        f = s.S.get('fur')
        if f: bpy.data.objects.new(name+'_fibre', None); s.rec[name]['fur'] = length*(np.ones(len(V)) if mask is None else np.clip(mask(V), 0, 1))
def spec(num): f = glob.glob(f'{R}/bears/b{num}_*.py')[0]; sp = importlib.util.spec_from_file_location('spec'+num, f); m = importlib.util.module_from_spec(sp); sp.loader.exec_module(m); return m.SPEC, os.path.basename(f)[4:-3]
def onehot(r): v = np.zeros(NR); v[RI[r]] = 1; return v
def roled(S): S = dict(S); S['col'] = {**{k: onehot(k) for k in schemes.BODY}, **{k: onehot('outfit') for k in schemes.OUTFIT if k in S['col']}}; S['blush'] = {**S['blush'], 'col': onehot('blush')} if S.get('blush') else None; S.pop('extras', None); return S

def bake(S0, T):
    """-> per part: weights, normals, fur mask on the texel grid; charts are 6 squares (or one grid for arms)."""
    S = roled(S0); S['res'] = dict(body=T['body']-1, head=T['head']-1, ear=T['ear']-1, foot=T['foot']-1, arm=T['arm']); geo.cube_sphere, geo.vert_normals = cube_open, weld_normals; rec = {}
    def make(name, V, F, mat=None, col=None, parent=None, loc=None, **k): rec[name] = dict(V=np.asarray(V), F=np.asarray(F), col=col); e = bpy.data.objects.new(name, None); return e
    geo.make = make; stage.reset(); B = Rec(S); B.rec = rec; B.skin = lambda *a, **k: None; B.build(); geo.make = _make
    for q in rec.values(): q['N'] = weld_normals(q['V'], q['F'])
    st = S.get('stitch', (.105, .034))[1]
    return rec
LAY = dict(head=(0, 0, 3), ear=(780, 0, 2), foot=(780, 280, 2), body=(0, 524, 3), arm=(596, 590, 1))
def atlas(rec, T, W, low, S):
    A = np.zeros((W, W, 4), np.uint8); A[..., 0:2] = 128; info = {}; q = W/1024
    for part, name in (('head', 'Head'), ('body', 'Body'), ('ear', 'EarR'), ('foot', 'FootR'), ('arm', 'ArmR')):
        r = rec[name]; w = r['col']; tot = w.sum(0); o = np.argsort(-tot); a = int(o[0]); b = int(o[1]) if tot[o[1]] > 1e-3 else a
        if tot[o[2]] > .02*tot.sum(): print('WARNING third role', name, ROLES[o[2]])
        NB = r['N']
        if part == 'arm':   # arms turn right round, so their normals are stored relative to the direction away from the arm's axis
            y, z = r['V'][:, 1]-r['V'][0, 1], r['V'][:, 2]-r['V'][0, 2]; l = np.maximum(np.hypot(y, z), 1e-6); y, z = y/l, z/l; NB = np.stack([NB[:, 0], -(NB[:, 1]*y+NB[:, 2]*z), -(NB[:, 2]*y-NB[:, 1]*z)], 1)
        k = w[:, b]/np.maximum(w[:, a]+w[:, b], 1e-6) if b != a else np.zeros(len(w)); e = octa(NB[:, [0, 2, 1]]*np.array([1, 1, -1])); fur = r.get('fur'); h = np.ones(len(w))
        if fur is not None:
            h = fur; bl = S.get('blush')
            if part == 'head' and bl and not bl.get('paint'): h = h*geo.sstep(.75, 1.25, np.hypot(np.abs(r['V'][:, 0])-bl['x'], (r['V'][:, 2]-bl['z'])/.78)/bl['r'])   # no strands through the cheeks
        elif name+'_low' in low: d = ((r['V']-low[name+'_low'])*r['N']).sum(1); h = np.clip((d-d.min())/max(np.ptp(d), 1e-6), 0, 1)
        px = np.stack([(e[:, 0]*.5+.5)*255, (e[:, 1]*.5+.5)*255, k*255, h*255], 1).round().clip(0, 255).astype(np.uint8); x0, y0, nc = LAY[part]; x0, y0 = int(x0*q)+2, int(y0*q)+2; rc = []
        t = T[part] if part == 'arm' else (T[part], T[part]); n = 1 if part == 'arm' else 6
        for c in range(n):
            g = px[c*t[0]*t[1]:(c+1)*t[0]*t[1]].reshape(t[0], t[1], 4); 
            if part == 'arm': g = np.concatenate([g, g[:, :1]], 1)   # close the ring
            H, Wd = g.shape[:2]; x = x0+(c % nc)*(Wd+4); y = y0+(c//nc)*(H+4); assert x+Wd+2 <= W and y+H+2 <= W, (part, x+Wd, y+H, W); A[y-2:y+H+2, x-2:x+Wd+2] = np.pad(g, ((2, 2), (2, 2), (0, 0)), 'edge'); rc.append((x, y, Wd, H))
        info[part] = dict(roles=(a, b), charts=rc, k=k)
    return A, info
def chart_uv(rc, i, j, n, W):   # i along V (rows), j along U
    x, y, w, h = rc; return np.stack([(x+.5+j/n[1]*(w-1))/W, (y+.5+i/n[0]*(h-1))/W], -1)

class Mesh:
    def __init__(s): s.v, s.i, s.base = [], {}, 0; s.marks = {}
    def add(s, group, P, N, F, node, mat, role=(0, 0), k=0., uv=None, tex=0, furuv=None, fur=0., node2=None, w=None, ao=None, extra=0):
        n = len(P); q = np.zeros(n, VT); q['p'] = P; q['n'][:, :3] = np.clip(np.round(N*127), -127, 127); q['n'][:, 3] = np.clip(np.round((np.ones(n) if ao is None else ao)*127), 0, 127); q['uv'] = 0 if uv is None else np.clip(np.round(uv*65535), 0, 65535); q['b'][:, 0] = node; q['b'][:, 1] = node if node2 is None else node2; q['b'][:, 2] = 0 if w is None else np.round(w*255); q['b'][:, 3] = mat
        q['r'][:, 0], q['r'][:, 1] = role; q['r'][:, 2] = np.round(np.broadcast_to(k, (n,))*255); q['r'][:, 3] = tex; q['f'] = 0 if furuv is None else furuv; q['fur'][:, 0] = np.round(np.clip(fur, 0, 1)*255); q['fur'][:, 1] = extra; tri = []
        for f in (F.tolist() if isinstance(F, np.ndarray) else F):
            for j in range(1, len(f)-1): tri.append((f[0], f[j], f[j+1]))
        tri = np.array(tri, np.uint32).reshape(-1, 3); a, b, c = P[tri[:, 0]], P[tri[:, 1]], P[tri[:, 2]]; tri = tri[np.linalg.norm(np.cross(b-a, c-a), axis=1) > 1e-10]; s.v.append(q); s.i.setdefault(group, []).append(tri+s.base); off = s.base; s.base += n; return off
def write(path, js, blobs):
    raw = b''; js['blobs'] = {}
    for k, b in blobs.items(): raw += b'\0'*(-len(raw) % 16); js['blobs'][k] = [len(raw), len(b)]; raw += b
    c = zlib.compressobj(9, zlib.DEFLATED, -15); z = c.compress(raw)+c.flush(); j = json.dumps(js, separators=(',', ':')).encode(); open(path, 'wb').write(b'BEA1'+struct.pack('<III', len(j), len(z), len(raw))+j+z); return os.path.getsize(path)
def rl(x): return [round(float(v), 5) for v in np.asarray(x).ravel()]

def export(num):
    t0 = time.time(); S0, nm = spec(num); n = S0['num']; K = S0['kind']; fur = S0.get('fur'); q = .5 if fur else 1.; W = int(1024*q); T = dict(head=int(252*q), body=int(188*q), ear=int(88*q), foot=int(92*q), arm=(int(256*q), int(192*q)))
    rec = bake(dict(S0), T); low = {}
    if K in ('knit', 'cord', 'clay'):   # smooth twin of the high surface, to measure groove depth
        S1 = dict(S0); keep = bear.Bear.surface; bear.Bear.surface = lambda s, V, F, *a, **k: V; r2 = bake(S1, T); bear.Bear.surface = keep; low = {k+'_low': v['V'] for k, v in r2.items()}
    A, info = atlas(rec, T, W, low, S0)
    # low pass, real objects
    LR = dict(head=22, body=20, ear=12, foot=12, arm=(37, 22), smooth=True); S = dict(S0); S['res'] = LR; S['arcs'] = True; geo.RECOLOR.clear(); geo.cube_sphere, geo.vert_normals = cube_open, weld_normals; hexes = {}; pb0 = mats.pbr
    def pbr(name, color=None, **k): m = pb0(name, color, **k); hexes[m.name] = (color if isinstance(color, str) else None, k.get('rough', .5), k.get('coat', 0)); return m
    mats.pbr = pbr; sc = stage.reset(); S['fur'] = None; sf = dict(S0.get('fur') or {}); B = bear.Bear(S); B.S['lidfix'] = 1; B.build(); mats.pbr = pb0; geo.cube_sphere, geo.vert_normals = _cube, _vn; bpy.context.view_layer.update(); B.S['fur'] = fur; pts = player.points(B)
    sig = SIG[n]; sway = SWAY.get(n, []); M = Mesh(); trims = schemes.TRIMS[n]; tl = [(r, geo.lin(h)) for h, r in trims.items()]; fl = fur['len'] if fur else 0; dens = 1.0
    def chain(o): r = []; [r.append(o)]; 
    def anc(o):
        r = []
        while o: r.append(o); o = o.parent
        return r
    MS = []
    for o in bpy.data.objects:
        if o.type != 'MESH' or o.name.endswith('_fibre') or '_fibre.' in o.name: continue
        ch = anc(o); names = [x.name for x in ch]
        if any(any(x.startswith(p) for p in sig) for x in names): continue
        MS.append((o, ch, names))
    EY = {'Eyeball': ('ball', 'eye', 'white'), 'LidU': ('lidU', 'lid', 'lid'), 'LidD': ('lidD', 'lid', 'lid'), 'LashU': ('lashU', 'line', 'lash'), 'LashD': ('lashD', 'line', 'lash'), 'Glint0': ('glint', 'glint', 'white'), 'Glint1': ('glint', 'glint', 'white'), 'Brow': ('brow', 'line', 'brow'), 'Arch': ('arch', 'line', 'lash'), 'Arcb': ('arcb', 'line', 'lash')}
    parts = []; blushi = 0; eyeV, eyeF = _cube(14)
    for o, ch, names in MS:
        me = o.data; P = np.zeros(len(me.vertices)*3); me.vertices.foreach_get('co', P); P = P.reshape(-1, 3); F = [list(p.vertices) for p in me.polygons]; nme = o.name.split('.')[0]; W4 = np.array(o.matrix_world); PW = P@W4[:3, :3].T+W4[:3, 3]
        if nme in ('EarL', 'FootL'): RO = bpy.data.objects[nme[:-1]+'R']; Q = np.zeros(len(RO.data.vertices)*3); RO.data.vertices.foreach_get('co', Q); WR = np.array(RO.matrix_world); PW = (Q.reshape(-1, 3)@WR[:3, :3].T+WR[:3, 3])*np.array([-1, 1, 1]); F = [list(p.vertices) for p in RO.data.polygons]; F = [f[::-1] for f in F]   # exact mirror, so both sides share one texture
        if nme in ('Body', 'Head', 'EarR', 'EarL', 'FootR', 'FootL', 'ArmR', 'ArmL'):
            part = nme[:4].lower().rstrip('rl') if nme[:3] in ('Ear', 'Arm') else nme[:4].lower(); part = {'ea': 'ear', 'a': 'arm', 'foot': 'foot', 'body': 'body', 'head': 'head', 'ear': 'ear', 'arm': 'arm', 'earr': 'ear', 'earl': 'ear', 'armr': 'arm', 'arml': 'arm'}.get(part, part); I = info[part]; left = nme.endswith('L') and part in ('ear', 'foot', 'arm'); FA = np.array(F); N = weld_normals(PW, FA)
            if part == 'arm':
                nx, na = LR['arm']; i, j = np.meshgrid(np.arange(nx), np.arange(na+1), indexing='ij'); G = PW.reshape(nx, na, 3); G = np.concatenate([G, G[:, :1]], 1); PW = G.reshape(-1, 3); NN = N.reshape(nx, na, 3); N = np.concatenate([NN, NN[:, :1]], 1).reshape(-1, 3); uv = chart_uv(I['charts'][0], i, j, (nx-1, na), W).reshape(-1, 2); a = (i*(na+1)+j)[:-1, :-1].ravel(); F = np.stack([a, a+1, a+na+2, a+na+1], 1)
                # the low arm grid is spaced like the high one, so row index is a clean texture coordinate
                if (np.cross(PW[F[:, 2]]-PW[F[:, 0]], PW[F[:, 3]]-PW[F[:, 1]])*N[F].mean(1)).sum() < 0: F = F[:, ::-1]
                L = S['arm']['len']; arc = np.concatenate([[0], np.cumsum(np.linalg.norm(np.diff(PW.reshape(nx, na+1, 3)[:, 0], axis=0), axis=1))]); fuv = np.stack([np.repeat(arc, na+1), np.tile(np.linspace(0, 2*math.pi*S['arm']['r']*1.05, na+1), nx)], 1); x = np.abs(PW[:, 0]-S['sh'][0]*(-1 if left else 1)); w = geo.sstep(L*.5-.2, L*.5+.2, x); nd = (NI['arm1'+nme[3]], NI['arm2'+nme[3]], w)
            else:
                m = LR[part]; i, j = np.meshgrid(np.arange(m+1), np.arange(m+1), indexing='ij'); uv = np.concatenate([chart_uv(I['charts'][c], i, j, (m, m), W).reshape(-1, 2) for c in range(6)]); F = FA; g = np.stack([i.ravel()/m, j.ravel()/m], 1); rad = {'head': np.mean(S['head']['r']), 'body': np.mean(S['body']['r']), 'ear': S['ear']['r'][0], 'foot': np.mean(S['foot']['r'])}[part]; fuv = np.concatenate([g*rad*1.5+c*.37 for c in range(6)]); nd = (NI[{'ear': 'ear'+nme[-1], 'foot': 'foot'+nme[-1]}.get(part, part)], None, None)
            M.marks.setdefault('fur', []); o0 = M.base; parts.append((nme, PW, N, F)); M.add('fur' if fur else 'base', PW, N, F, nd[0], MAT['body'], I['roles'], 0, uv, 2 if left else 1, fuv, 1 if fur else 0, nd[1], nd[2], extra={'head': 1, 'body': 0, 'ear': 2, 'foot': 3, 'arm': 4}[part])
            if fur:
                if part == 'arm': rows, cols, off0 = LR['arm'][0], LR['arm'][1]+1, [0]
                else: rows = cols = LR[part]+1; off0 = [c*rows*cols for c in range(6)]
                ii, jj = np.meshgrid(np.arange(0, rows-1, 2), np.arange(0, cols-1, 2), indexing='ij'); a = (ii*cols+jj).ravel(); q = np.concatenate([np.stack([a, a+2*cols, a+2*cols+2, a+2], 1)+c for c in off0]); nn = np.cross(PW[q[:, 2]]-PW[q[:, 0]], PW[q[:, 3]]-PW[q[:, 1]]); flip = (nn*N[q].mean(1)).sum(1) < 0; q[flip] = q[flip][:, ::-1]
                M.i.setdefault('shell', []).append(np.concatenate([q[:, [0, 1, 2]], q[:, [0, 2, 3]]]).astype(np.uint32)+o0)
            continue
        if nme == 'Muzzle':
            na = 72; nr = len(P)//na; pick = np.array([[r*na+c for c in range(0, na, 2)] for r in range(nr)]); m = na//2; ix = pick.ravel(); FM = [(r*m+c, (r+1)*m+c, (r+1)*m+(c+1) % m, r*m+(c+1) % m) for r in range(nr-1) for c in range(m)]; FF = np.array([(i*na+j, (i+1)*na+j, (i+1)*na+(j+1) % na, i*na+(j+1) % na) for i in range(nr-1) for j in range(na)]); c0 = W4[:3, 3]; N0 = geo.vert_normals(P, FF)
            fz = fur and S0.get('muzzle_fur', .4) and K != 'boucle'; ny = S['nose']; mr = np.array(S['muzzle']['r']); Q = P[ix]; qd = np.hypot(Q[:, 0]/mr[0]/(S['mouth'].get('w', .62)+.12), (Q[:, 2]/mr[2]-S['mouth'].get('cz', -.32))/.45); mk = np.minimum(geo.sstep(ny['r'][0]*.9, ny['r'][0]*1.6, np.hypot(Q[:, 0], Q[:, 2]-ny['z'])), .35+.65*geo.sstep(.7, 1.3, qd))*(np.repeat(np.arange(nr), m) >= 8)*(S0.get('muzzle_fur', .4) if fz else 0)
            off = M.base; inside = [f for f in range(len(FM)) if f//m < 4]; outer = [f for f in range(len(FM)) if f//m >= 4]
            # vertices of the lip are shared, so the inside gets its own copy
            ins = np.arange(5*m); o1 = M.add('fur' if fz else 'base', Q+c0, N0[ix], [FM[f] for f in outer], NI['muzzle'], MAT['muzzle'], (RI['muzzle'],)*2, 0, None, 0, Q[:, [0, 2]], mk, extra=5); o2 = M.add('base', (Q+c0)[ins], N0[ix][ins], [FM[f] for f in inside], NI['muzzle'], MAT['mouth'], (RI['mouth'],)*2)
            D = []; 
            for k in B.keyset: kd = np.zeros(len(P)*3); me.shape_keys.key_blocks[k].data.foreach_get('co', kd); kd = kd.reshape(-1, 3); nd = geo.vert_normals(kd, FF); dp = (kd-P)[ix]; dn = (nd-N0)[ix]; D.append(np.concatenate([np.concatenate([dp, dn], 1), np.concatenate([dp, dn], 1)[ins]]))
            D = np.stack(D, 1); morph = np.zeros((len(D), len(B.keyset), 8), '<f2'); morph[..., :3] = D[..., :3]; morph[..., 4:7] = D[..., 3:]; M.morph = (o1, len(D), morph); (M.i.setdefault('shell', []).append(M.i['fur'][-1]) if fz else 0); parts.append(('Muzzle', Q+c0, N0[ix], np.array(FM))); continue
        ek = next((k for k in EY if nme.startswith(k)), None)
        if ek:
            x = nme[len(ek)] if ek not in ('Glint0', 'Glint1') else nme[-1]; nd, mt, ro = EY[ek]; X = P
            if ek.startswith('Glint'): Mb = np.array(o.matrix_basis); X = P@Mb[:3, :3].T+Mb[:3, 3]
            if ek in ('Arch', 'Arcb'): X = P
            if ek == 'Eyeball': X, F = eyeV, eyeF
            N = weld_normals(X, np.array(F)); M.add('eye' if ek == 'Eyeball' else 'base', X, N, F, NI[nd+x], MAT[mt], (RI[ro],)*2); continue
        if nme == 'Tongue': M.add('base', P, weld_normals(P, np.array(F)), F, NI['tongue'], MAT['tongue'], (RI['tongue'],)*2); continue
        if nme == 'Blush': M.add('base', P, weld_normals(P, np.array(F)), F, NI['cheek'+'RL'[blushi]], MAT['blush'], (RI['blush'],)*2); blushi += 1; continue
        if nme in ('Nose', 'Philtrum'): M.add('base', PW, normals(PW, F), F, NI['muzzle'], MAT['nose' if nme == 'Nose' else 'line'], (RI['nose' if nme == 'Nose' else 'mouth'],)*2); continue
        # accessories
        mname = me.materials[0].name; h, ro, coat = hexes.get(mname, (None, .8, 0)); node = None; X = PW
        for si, sn in enumerate(sway):
            if sn in names: node = NI[f'sway{si}'] if node is None else node
        if node is None: node = NI['body'] if 'body_ctrl' in names else NI['head']
        role, k = (0, 0), 0.
        if h: r = trims.get(h); role = (RI[r],)*2 if r else (RI['light'],)*2; (print('unmapped', nme, h) if not r else 0)
        else:
            C = np.zeros(len(me.vertices)*4); me.color_attributes['Col'].data.foreach_get('color', C); C = C.reshape(-1, 4)[:, :3]; d = np.stack([((C-c)**2).sum(1) for _, c in tl], 1); b = d.argmin(1); rs = sorted(set(b.tolist())); role = (RI[tl[rs[0]][0]], RI[tl[rs[-1]][0]]); k = (b == rs[-1])*1. if len(rs) > 1 else 0.
        puff = nme == 'Puff' and fur; M.add('fur' if puff else 'base', X, normals(X, F), F, node, MAT['gloss' if ro < .5 else 'cloth'], role, k, None, 0, X[:, [1, 2]]*1.0, .5 if puff else 0, extra=6)
    V = np.concatenate(M.v); idx = []; groups = {}
    for g in ('base', 'eye', 'fur', 'shell'): a = np.concatenate(M.i[g]).ravel() if g in M.i else np.zeros(0, np.uint32); groups[g] = [sum(map(len, idx)), len(a)]; idx.append(a)
    core = np.concatenate(idx[:3])
    # soft crevice shading, baked per vertex inside the head group and inside the body group
    def ao(sel, others):
        tr = np.concatenate([o for o in others]); bv = BVHTree.FromPolygons(V['p'].tolist(), tr.tolist()); rng = np.random.default_rng(1); D = rng.normal(size=(24, 3)); D /= np.linalg.norm(D, axis=1)[:, None]
        for i in sel:
            p = V['p'][i]; nn = V['n'][i, :3]/127.; hit = 0
            for d in D:
                d = d+nn*1.02; d /= np.linalg.norm(d)+1e-9; h = bv.ray_cast(Vector(p+nn*.02), Vector(d), .45); hit += (1-h[3]/.45) if h[0] is not None else 0
            V['n'][i, 3] = int(127*max(.25, 1-hit/len(D)*1.15))
    allt = core.reshape(-1, 3); nb = V['b'][:, 0]; hg = np.isin(nb, [NI['head'], NI['muzzle'], NI['earR'], NI['earL'], NI['sway0'], NI['sway1']] if n != 3 else [NI['head'], NI['muzzle'], NI['earR'], NI['earL']]); bg = np.isin(nb, [NI['body']]+([NI['sway0']] if n == 3 else []))
    for g in (hg, bg): ao(np.nonzero(g)[0], [allt[(g & (V['b'][:, 3] < 2))[allt].all(1)]])
    e, m, b_ = S['eye'], S['muzzle'], S['brow']; hs = B.hsurf; gs = [-1.6, -1.2, -.8, -.4, 0, .4, .8, 1.2, 1.6]; mv = e.get('slide', .3)
    tab = [[rl(np.concatenate(hs.front(sg*e['x']+gx*mv*e['r'][0], e['z']+gy*mv*e['r'][2]))) for gy in gs for gx in gs] for sg in (1, -1)]
    bz = np.linspace(-1.6, 1.8, 12); bt = [[rl(np.concatenate(hs.front(sg*b_.get('x', e['x']*1.02), e['z']+e['r'][2]+b_['gap']+z*b_.get('amp', .11)))) for z in bz] for sg in (1, -1)]
    ob = bpy.data.objects; sw = []
    for si, sn in enumerate(sway): o = ob[sn]; sw.append(dict(pivot=rl(o.matrix_world.translation), rot=rl(o.matrix_world.to_quaternion()), parent='body' if any(x.name == 'body_ctrl' for x in anc(o)) else ('sway0' if si == 1 and n == 10 else 'head'), drive=SWAYC[n][si]))
    ar = dict(len=S['arm']['len'], paw=S['arm']['paw'], sh=rl(S['sh'])); lash = [rl(ob['LashUR'].location)]
    js = dict(version=1, num=n, name=S0['name'], personality=S0['personality'], kind=K, roles=ROLES, nodes=NODES, verts=len(V), index=groups, tex=W, morph=dict(first=M.morph[0], count=M.morph[1], keys=B.keyset),
              palette=schemes.original(S0), underEye=schemes.UNDER_EYE.get(n, 'main'), points={k: [s, v] for k, (s, v) in pts.items()}, sway=sw, skipProps=sorted(player.SKIP.get(n, [])),
              rig=dict(neck=rl(S['neck']), hc=rl(S['hc']), top=float(S['top']), bz=float(S['bz']), earR=rl(S['earbR']), earL=rl(S['earbL']), swing=S['ear'].get('swing', .8), foot=rl((S['foot']['c'][0], S['foot']['c'][1]+S['foot']['r'][1]*.6, S['foot']['c'][2])), arm=ar, headR=rl(S['head']['r']), headP=S['head'].get('p', 2.2), bodyR=rl(S['body']['r']), muzzleC=rl(m['c']), muzzleR=rl(m['r']), fur=fl, footR=rl(S['foot']['r']), footC=rl(S['foot']['c'])),
              eye=dict(x=e['x'], z=e['z'], r=rl(e['r']), sink=e.get('sink', .1), out=e.get('out', 0), flat=e.get('flat', .8), slide=mv, roll=e.get('roll', .45), ri=e.get('ri', 2.0), rp=e.get('rp', .8), grid=gs, front=tab), brow=dict(h=b_['h'], ang=b_.get('ang', 8), out=b_.get('out', 0), z0=-1.6, z1=1.8, front=bt),
              arcs={k+x: rl(ob['Arc'+k+x].location) for k in 'hb' for x in 'RL'}, mouth=dict(depth=float(B.mdepth), tz=float(B.tz)), cheeks=[dict(at=rl(l), n=rl(nn), rot=rl(o.rotation_euler)) for o, l, nn in B.chk],
              camera=dict(headroom=S0.get('headroom', .72), minw=S0.get('minw', 3.6)), look=dict(bgk=S0.get('bgk', .72), ambient=S0.get('ambient', .6), light=S0.get('light', 1), rim=S0.get('rim', '#fff4ea'), fill=S0.get('fill', '#e6ecff')), fur={k: v for k, v in (fur or {}).items()})
    # texture: planes with left deltas pack far better than interleaved pixels
    pl = b''.join(np.diff(A[..., c].astype(np.int16), axis=1, prepend=0).astype(np.uint8).tobytes() for c in range(4)); vb = V.tobytes(); path = f'{OUT}/{num}-{nm}.bear'
    size = write(path, js, dict(vertices=vb, indices=np.concatenate(idx).astype('<u4').tobytes(), morph=M.morph[2].tobytes(), texture=pl)); print('EXPORTED', num, nm, 'verts', len(V), 'tris', len(allt), {k: v[1]//3 for k, v in groups.items()}, 'KB', size//1024, 'sec', round(time.time()-t0, 1), flush=True)
def normals(V, F):
    V = np.asarray(V, float); N = np.zeros_like(V)
    for f in F: n = np.cross(V[f[2 % len(f)]]-V[f[0]], V[f[3 % len(f)] if len(f) > 3 else f[2]]-V[f[1]]) if len(f) > 3 else np.cross(V[f[1]]-V[f[0]], V[f[2]]-V[f[0]]); N[f] += n
    return N/np.maximum(np.linalg.norm(N, axis=1)[:, None], 1e-12)
def export_props():
    M = Mesh(); MS = propmesh.build(); pal = []; meshes = {}
    for name, ps in MS.items():
        st = sum(len(x) for x in M.i.get('p', []))*3
        for V, F, h, em, ro in ps:
            if h not in pal: pal.append(h)
            M.add('p', V, normals(V, F), F, 0, MAT['prop'], (pal.index(h),)*2, 0, furuv=np.tile([em, ro], (len(V), 1)))
        meshes[name] = [st, sum(len(x) for x in M.i.get('p', []))*3-st]
    V = np.concatenate(M.v); I = np.concatenate(M.i['p']).ravel(); size = write(OUT+'/props.bear', dict(version=1, palette=pal, meshes=meshes, verts=len(V)), dict(vertices=V.tobytes(), indices=I.astype('<u4').tobytes())); print('PROPS', len(meshes), 'meshes', len(V), 'verts', len(I)//3, 'tris', len(pal), 'colours', 'KB', size//1024)
for a in sys.argv[sys.argv.index('--')+1:]: export_props() if a == 'props' else export(a)
