"""Builds one bear from a spec dictionary: armature, body parts with shape keys, fibres, then bakes the performance."""
import bpy, math, numpy as np
from mathutils import Matrix, Vector, Quaternion, Euler
import geo, mats, anim, player
from geo import lin, sstep
D2R = math.pi/180

def unit(v): v = np.array(v, float); return v/max(np.linalg.norm(v), 1e-9)

def resolve(S):
    """Fill derived dimensions and handy gesture points."""
    b, h = S['body'], S['head']; bz = b['r'][2]*.94; top = bz+b['r'][2]*.9
    S['bz'] = bz; S['neck'] = np.array([0, b.get('neck_y', -.04), top-.12]); S['hc'] = S['neck']+np.array([0, h.get('y', -.06), h['r'][2]*h.get('sit', .8)])
    a = S['arm']; S['sh'] = np.array([b['r'][0]*a.get('sx', .74), a.get('sy', -.08), bz+b['r'][2]*a.get('sz', .5)])
    m = S['muzzle']; pr = a['paw']; hc = S['hc']
    S['top'] = hc[2]+h['r'][2]
    rest = S.setdefault('rest', {}); rest.setdefault('paw', (b['r'][0]*1.0+.02, -b['r'][1]*.62, bz-.12))
    P = {'chin': (.2, m['c'][1]-m['r'][1]*.25, m['c'][2]-m['r'][2]-pr*.62), 'ear': (h['r'][0]*1.0+.02, -.3, h['r'][2]*.35), 'cheek': (h['r'][0]*.66, -h['r'][1]*.8-pr*.5, -h['r'][2]*.42),
         'gest': (S['sh'][0]+a['len']*.62, -.62, S['sh'][2]+.1), 'up': (S['sh'][0]+a['len']*.8, -.35, S['sh'][2]+a['len']*.62), 'chest': (0, -b['r'][1]-pr*.75, bz+b['r'][2]*.35), 'head': (h['r'][0]*.96, -.66, h['r'][2]*.34)}
    P.update(S.get('pt', {})); S['pt'] = P
    return S

class Bear:
    def __init__(s, S):
        s.S = resolve(S); s.sc = bpy.context.scene; s.rigup()

    # ------------------------------------------------------------ armature
    def rigup(s):
        S = s.S; ar = bpy.data.armatures.new('Rig'); s.rig = bpy.data.objects.new('Rig', ar); s.sc.collection.objects.link(s.rig)
        bpy.context.view_layer.objects.active = s.rig; bpy.ops.object.mode_set(mode='EDIT'); E = ar.edit_bones
        def bone(n, h, t, par=None, z=None):
            b = E.new(n); b.head, b.tail = Vector(h), Vector(t); b.use_connect = False
            if par: b.parent = E[par]
            b.align_roll(Vector(z or (0, -1, 0))); return b
        up = np.array([0, 0, .4]); bone('root', (0, 0, 0), up); bone('body', (0, 0, 0), (0, 0, S['neck'][2]), 'root'); bone('head', S['neck'], S['neck']+up*1.5, 'body')
        L = S['arm']['len']; s.L1, s.L2 = L*.5, L*.5
        for x, sg in (('R', 1), ('L', -1)):
            e = S['ear']; a = e['a']*D2R; d = unit((math.sin(a)*sg, e.get('back', .0), math.cos(a)))
            base = S['hc']+s.head_edge(d)*e.get('in', .93); S['earb'+x] = base; bone('ear'+x, base, base+up*.6, 'head')
            sh = S['sh']*np.array([sg, 1, 1]); bone('arm1'+x, sh, sh+np.array([sg*s.L1, 0, 0]), 'body'); bone('arm2'+x, sh+np.array([sg*s.L1, 0, 0]), sh+np.array([sg*L, 0, 0]), 'arm1'+x)
            fx = S['foot']; bone('foot'+x, (fx['c'][0]*sg, fx['c'][1]+fx['r'][1]*.6, fx['c'][2]), np.array((fx['c'][0]*sg, fx['c'][1]+fx['r'][1]*.6, fx['c'][2]))+up*.5, 'root')
        for b in E:
            if b.name not in ('root', 'body'): b.inherit_scale = 'NONE'
        bpy.ops.object.mode_set(mode='OBJECT')
        for pb in s.rig.pose.bones: pb.rotation_mode = 'QUATERNION'

    def head_mesh(s, n):
        h = s.S['head']
        def warp(D):
            z = D[:, 2].copy(); f = 1+h.get('cheek', .06)*np.exp(-((z+h.get('cheekz', .35))/.38)**2)-h.get('taper', .05)*np.clip(z, 0, 1)**2
            D[:, 0] *= f; D[:, 1] *= 1+.35*(f-1); D[:, 2] = np.where(z < 0, z*h.get('chin', .93), z); return h['warp'](D) if 'warp' in h else D
        return geo.sellip(n, h['r'], h.get('p', 2.2), warp)
    def head_edge(s, d):
        if not hasattr(s, 'hsurf'): s.hV, s.hF = s.head_mesh(40); s.hsurf = geo.Surf(s.hV, s.hF)
        return s.hsurf.out(d)[0]

    def hang(s, name, bone, at):
        """Empty at a world position, parented to a bone in rest pose, axes aligned to the world."""
        e = bpy.data.objects.new(name, None); e.empty_display_size = .1; s.sc.collection.objects.link(e); e.parent = s.rig; e.parent_type = 'BONE'; e.parent_bone = bone
        bpy.context.view_layer.update(); e.matrix_world = Matrix.Translation(Vector(at)); return e

    # ------------------------------------------------------------ parts
    def build(s):
        S = s.S; s.rig.data.pose_position = 'REST'; K = S['kind']; s.mat = mats.body(K); s.fmat = mats.fibre(sheen=S.get('fsheen', .25), glow=S.get('fglow', 0)); f = S.get('fur')
        s.ng = geo.fibre_nodes('curl' if K == 'boucle' else 'hair', s.fmat) if f else None
        s.H = s.hang('head_ctrl', 'head', S['hc']); s.B = s.hang('body_ctrl', 'body', (0, 0, S['bz'])); s.G = s.hang('ground_ctrl', 'root', (0, 0, 0)); C = {k: lin(v) for k, v in S['col'].items()}; s.C = C
        s.res = S.get('res', {}); s.fine = s.res.get('body') or {'knit': 210, 'cord': 200, 'clay': 90}.get(K, 56)
        # body
        b = S['body']; r = np.array(b['r'])
        def bw(D):
            z = D[:, 2]; f = 1-b.get('pear', .22)*sstep(-.2, 1, z); D[:, 0] *= f; D[:, 1] *= f; D[:, 2] = np.where(z < 0, z*.94, z); return D
        V, F = geo.sellip(s.fine, r, b.get('p', 2.25), bw); U = V/r; V0 = V.copy(); V = s.surface(V, F)
        col = S['body_col'](U, C) if 'body_col' in S else s.belly(U, C)
        s.bsurf = geo.Surf(V0, F); s.partb = (V0, F, col); s.body = geo.make('Body', V, F, s.mat, col, s.B); s.fuzz('Body', V0, F, col, s.B, 1, share=.75)
        # head
        V, F = s.head_mesh(s.res.get('head') or s.fine); U = V/np.array(S['head']['r']); V0 = V.copy(); V = s.surface(V, F)
        col = S['head_col'](U, C) if 'head_col' in S else np.broadcast_to(C['main'], (len(V), len(C['main']))).copy()
        bl = S.get('blush')
        if bl and bl.get('paint'):
            for sg in (1, -1): k = (1-sstep(.35, 1.1, np.hypot((V0[:, 0]-sg*bl['x'])/bl['r'], (V0[:, 2]-bl['z'])/(bl['r']*.8))))*(V0[:, 1] < 0)*bl.get('amt', .8); col = col*(1-k[:, None])+lin(bl['col'])*k[:, None]
        s.head = geo.make('Head', V, F, s.mat, col, s.H); s.fuzz('Head', V0, F, col, s.H, 2, mask=s.face_mask)
        s.eyes(); s.brows(); s.muzzle(); s.ears(); s.arms(); s.feet(); s.cheeks()
        for x in 'LR': setattr(s, 'paw'+x, s.hang('paw_'+x, 'arm2'+x, S['sh']*np.array([1 if x == 'R' else -1, 1, 1])+np.array([(1 if x == 'R' else -1)*S['arm']['len'], 0, 0])))
        if 'extras' in S: S['extras'](s)

    def belly(s, U, C):
        t = s.S['body'].get('patch', (.62, .72, -.12)); m = 1-sstep(.93, 1.03, np.hypot(U[:, 0]/t[0], (U[:, 2]-t[2])/t[1])); m = m*(U[:, 1] < 0)
        return C['main']*(1-m[:, None])+C.get('belly', C['light'])*m[:, None]

    def surface(s, V, F, axis='z', scale=1, center=None):
        K = s.S['kind']; st = s.S.get('stitch', (.105, .034))
        if s.res.get('smooth'): return V+geo.vert_normals(V, F)*(st[1]*.55) if K in ('knit', 'cord') else V
        if K in ('knit', 'cord'): return geo.relief(K, V, F, st[0]*scale, st[1]*scale, axis, center)
        if K == 'clay': return V+geo.vert_normals(V, F)*(geo.noise3(V, 4.2, 3)*.011+geo.noise3(V, 9, 5)*.005)[:, None]
        return V

    def fuzz(s, name, V, F, col, parent, seed, share=1., mask=None, length=1., weights=None, keys=None, loc=None, comb=None):
        f = s.S.get('fur')
        if not f: return
        down = lambda P: np.stack([P[:, 0]*.5, -.2+0*P[:, 0], -np.ones(len(P))], 1)*f.get('comb', 0)
        geo.fibres(name+'_fibre', V, F, (lambda c: c*np.minimum(f.get('gain', 1.7), .93/np.maximum(c.max(1), 1e-3))[:, None])(np.broadcast_to(col, V.shape)), s.ng, int(f['n']*share), f['len']*length, f['rad'], f.get('bend', .5), int(f.get('clump', 0)*share), comb or down, mask, seed, parent, loc, weights, keys, tone=f.get('tone', .1)).modifiers.new('Fibres', 'NODES').node_group = s.ng

    def eye_xz(s): e = s.S['eye']; return e['x'], e['z']
    def face_mask(s, P):
        S = s.S; e = S['eye']; m = S['muzzle']; o = np.ones(len(P)); fr = P[:, 1] < 0
        for sg in (1, -1):
            d = np.hypot((P[:, 0]-sg*e['x'])/(e['r'][0]*1.02), (P[:, 2]-e['z'])/(e['r'][2]*1.02)); o = np.where(fr, np.minimum(o, sstep(.95, 1.9, d)), o)
        d = np.sqrt((((P-np.array(m['c']))/np.array(m['r']))**2).sum(1)); return np.minimum(o, sstep(.95, 1.35, d))

    def eyes(s):
        S = s.S; e = S['eye']; r = np.array(e['r']); C = s.C; s.eye = {}; f = S.get('fur') or {'len': 0}; s.eoff = e.get('out', 0)
        V, F = geo.cube_sphere(40); ang = np.arccos(np.clip(-V[:, 1], -1, 1)); iris, pup = lin(e.get('iris', '#3a2014')), lin('#0a0706'); w = lin(e.get('white', '#fbf7f0'))
        ri, rp = e.get('ri', 2.0), e.get('rp', .8); glow = np.clip(.55-V[:, 2]*1.1, .25, 1.6)[:, None]; ic = np.clip(iris*glow, 0, 1)
        k = sstep(rp-.12, rp+.1, ang)[:, None]; c = pup*(1-k)+ic*k; k = sstep(ri-.1, ri-.02, ang)[:, None]; c = c*(1-k*.75); k = sstep(ri-.02, ri+.03, ang)[:, None]; c = c*(1-k)+w*k
        me = mats.pbr('Eye', rough=.12, coat=1, coatr=.03, spec=.6); glint = mats.pbr('Glint', '#ffffff', emit=1.6, emitc='#ffffff'); lidc = lin(e['lid']) if 'lid' in e else C['main']*(.8 if S.get('fur') else 1)
        lid = mats.pbr('Lid', rough=.35 if S['kind'] == 'vinyl' else .8, sheen=0 if S['kind'] == 'vinyl' else .2); lash = mats.pbr('Lash', e.get('lash', '#2a1a16'), rough=.6)
        for x, sg in (('R', 1), ('L', -1)):
            k = bpy.data.objects.new('eye_'+x, None); k.empty_display_size = .1; s.sc.collection.objects.link(k); k.parent = s.H; k.rotation_mode = 'XYZ'
            ball = geo.make('Eyeball'+x, V, F, me, c, k); s.eye[x] = d = {'k': k, 'ball': ball}
            for nm, up in (('U', 1), ('D', -1)):
                n, m2 = 40, 16; LV = []; LF = []
                for i in range(m2+1):
                    a = i/m2*math.pi/2
                    for j in range(n): q = 2*math.pi*j/n; LV.append((math.sin(a)*math.cos(q), math.sin(a)*math.sin(q), up*math.cos(a)))
                for i in range(m2):
                    for j in range(n): t = (i*n+j, i*n+(j+1) % n, (i+1)*n+(j+1) % n, (i+1)*n+j); LF.append(t if up < 0 else t[::-1])
                lo = geo.make('Lid'+nm+x, np.array(LV)*1.07, np.array(LF), lid, lidc*(1 if up > 0 else .97), k); d[nm] = lo
                q = np.linspace(math.pi*1.04, math.pi*1.96, 30); th = e.get('lasht', .125)*np.sin(np.linspace(.25, math.pi-.25, 30))**.6
                TV, TF = geo.tube(np.stack([np.cos(q)*1.075, np.sin(q)*1.075, 0*q], 1), th); d['lash'+nm] = geo.make('Lash'+nm+x, TV, TF, lash, parent=lo)
            for i, (gx, gz, gr) in enumerate(e.get('glints', ((-.36, .4, .2), (.3, -.36, .1)))):
                gy = -math.sqrt(max(1-gx*gx-gz*gz, .05)); GV, GF = geo.cube_sphere(8); gl = geo.make(f'Glint{i}{x}', GV*np.array([1, .25, 1])*gr, GF, glint, parent=k, loc=(gx*.97, gy*.97, gz*.97)); gl.rotation_euler = (math.asin(gz)*-1, 0, math.asin(gx)); d[f'g{i}'] = gl
        if S.get('arcs'): s.closed_arcs(lash)
        s.place_eyes(0, 0, 1, None)
    def closed_arcs(s, mat):
        """Closed eyes as one bold curve lying on the fur: h = happy (arch), b = blink or asleep (cup). Not used by the ten original loops."""
        e = s.S['eye']; r = e['r']; q = np.linspace(-1, 1, 17); th = e.get('arct', max(.024, r[0]*.2))*(1-.45*np.abs(q)**3)
        for x, sg in (('R', 1), ('L', -1)):
            for nm, zs in (('h', .62*(1-q*q)-.12), ('b', -.42*(1-q*q)+.05)):
                P = np.array([(lambda h: h[0]+h[1]*(s.eoff*.6+.012))(s.hsurf.front(sg*e['x']+a*r[0]*1.12, e['z']+z*r[2]*1.1)) for a, z in zip(q, zs)]); c = P.mean(0); V, F = geo.tube(P-c, th, 10); s.eye[x]['arc'+nm] = geo.make('Arc'+nm+x, V, F, mat, parent=s.H, loc=c)
    def shut_eyes(s, x, bl, hp, frame):
        """Swap the eye for its arc over the last part of the closing move."""
        d = s.eye[x]; c = float(sstep(.7, .93, max(bl, hp))); k = d['k']; n = s.hsurf.front(*[(1 if x == 'R' else -1)*s.S['eye']['x'], s.S['eye']['z']])[1]; k.location = k.location-Vector(n)*c*(s.S['eye']['r'][1]*.5+.09+s.eoff); k.scale.y *= 1-.8*c; k.keyframe_insert('location', frame=frame); k.keyframe_insert('scale', frame=frame)
        for nm, w in (('h', c*(hp >= bl)), ('b', c*(hp < bl))): o = d['arc'+nm]; w = float(max(.001, w)); o.scale = (.5+.5*w if w > .01 else .001, w, w); o.keyframe_insert('scale', frame=frame)
    def place_eyes(s, gx, gy, wide, frame, shut={}, mag={}):
        e = s.S['eye']; r = e['r']
        for x, sg in (('R', 1), ('L', -1)):
            d = s.eye[x]; mv = e.get('slide', .3); X, Z = sg*e['x']+(gx-sg*.9*getattr(s, 'xeye', 0))*mv*r[0], e['z']+gy*mv*r[2]; p, n = s.hsurf.front(X, Z); q = e.get('sink', .1)
            k = d['k']; k.location = p-n*r[1]*q+n*(s.eoff+.035*shut.get(x, 0)); k.rotation_euler = (math.asin(np.clip(n[2], -1, 1))*-.75, 0, math.atan2(n[0], -n[1])*.75); w = 1+(wide-1); mg = 1+mag.get(x, 0); fl = 1-e.get('flat', .8)*shut.get(x, 0); k.scale = (r[0]*(1+(w-1)*.6)*mg, r[1]*fl*(1+(mg-1)*.4), r[2]*w*mg)
            d['ball'].rotation_euler = (-gy*e.get('roll', .45), 0, gx*e.get('roll', .45))
            if frame is not None:
                for c in ('location', 'rotation_euler', 'scale'): k.keyframe_insert(c, frame=frame)
                d['ball'].keyframe_insert('rotation_euler', frame=frame)

    def brows(s):
        b = s.S['brow']; w, h = b['w'], b['h']; x = np.linspace(-1, 1, 15); m = mats.pbr('Brow', b['col'], rough=.8, sheen=.4) ; s.brow = {}
        for k in 'RL':
            V, F = geo.tube(np.stack([x*w, 0*x, (1-x*x)*b.get('arch', .35)*w], 1), h*(1-.45*np.abs(x)**2.2), 14); V[:, 1] *= .6; s.brow[k] = geo.make('Brow'+k, V, F, m, parent=s.H)
    def place_brow(s, k, z, a, frame):
        b = s.S['brow']; e = s.S['eye']; sg = 1 if k == 'R' else -1; o = s.brow[k]
        p, n = s.hsurf.front(sg*b.get('x', e['x']*1.02), e['z']+e['r'][2]+b['gap']+z*b.get('amp', .11)); o.location = p+n*(b['h']*.25+b.get('out', 0))
        o.rotation_mode = 'XYZ'; o.rotation_euler = (math.asin(np.clip(n[2], -1, 1))*-.8, sg*(b.get('ang', 8)-a)*D2R, math.atan2(n[0], -n[1])*.8)
        o.keyframe_insert('location', frame=frame); o.keyframe_insert('rotation_euler', frame=frame)

    # ------------------------------------------------------------ muzzle with a real mouth opening, all shape keys
    def mouth_outline(s, q):
        m = dict(w=.62, cz=-.32, sm=.16, up=0, lo=0, lobe=.0, x=0, th=.05, lift=0); m.update(s.S['mouth']); base = dict(m); m.update(q)
        ph = np.linspace(0, 2*math.pi, 72, endpoint=False); c = np.cos(ph); sn = np.sin(ph); pr = np.abs(sn)**.85; big = min(1, (m['lo']+m['up'])*2.2)
        zc = m['cz']+m['sm']*c*c; lob = m['lobe']*np.cos(2*math.pi*c)*(1-c*c*.4); up = zc+lob*(1-big*.4)+m['up']*pr+m['th']*np.abs(sn)**.35; lo = zc+lob*(1-big)-m['lo']*pr-m['th']*np.abs(sn)**.35
        return np.stack([m['x']+m['w']*c+m['lift']*0, np.where(sn >= 0, up, lo)+m['lift']*c], 1), (m['x'], m['cz'])
    def muzzle_verts(s, q):
        S = s.S; m = S['muzzle']; O, ce = s.mouth_outline(q); ph = np.linspace(0, 2*math.pi, 72, endpoint=False); circ = np.stack([np.cos(ph), np.sin(ph)], 1); R = []
        cen = np.array([ce[0], O[:, 1].mean()]); D = s.mdepth
        def onto(p, dy=0, rad=1.):
            rho = np.linalg.norm(p, axis=1); k = np.where(rho > 1e-6, np.sin(rho)/np.maximum(rho, 1e-6), 1); v = np.stack([p[:, 0]*k, -np.cos(rho), p[:, 1]*k], 1)
            pw = m.get('p', 2.0); v = v/((np.abs(v)**pw).sum(1)**(1/pw))[:, None]; return v*np.array(m['r'])*rad+np.array([0, dy, 0])
        for sh, dy in ((.02, 1), (.45, .97), (.75, .75), (.9, .45), (.985, .16)): R.append(onto(cen+(O-cen)*sh, dy*D))
        n = 30
        for i in range(n+1):
            t = i/n; e = t*t*.35+t*.65; lip = .035*math.exp(-((t-.04)/.03)**2); R.append(onto(O*(1-e)+circ*2.7*e, 0, 1+lip if i else 1))
        return np.concatenate(R)
    def muzzle(s):
        S = s.S; m = S['muzzle']; Mc = np.array(m['c']); C = s.C; s.M = bpy.data.objects.new('muzzle_ctrl', None); s.M.empty_display_size = .1; s.sc.collection.objects.link(s.M); s.M.parent = s.H; s.M.location = Mc
        zc = S['mouth'].get('cz', -.32)*m['r'][2]; hp = s.hsurf.front(0, Mc[2]+zc-.1*m['r'][2])[0]; front = -math.sqrt(max(1-(zc/m['r'][2])**2, .1))*m['r'][1]; s.mdepth = max(.05, min(.82*(hp[1]-Mc[1]-front-(S.get('stitch', (0, .034))[1]*1.3 if S['kind'] in ('knit', 'cord') else 0)), m['r'][1]*.9))
        Q = {'open': dict(w=.5, up=.06, lo=.54, sm=.1), 'O': dict(w=.3, up=.15, lo=.4, sm=.0), 'wide': dict(w=.66, up=.03, lo=.32, sm=.18), 'grin': dict(w=.66, up=.0, lo=.46, sm=.26), 'flat': dict(w=.44, sm=-.02, lobe=0),
             'side': dict(w=.3, x=.24, sm=-.06, lobe=.0, lift=.05), 'oo': dict(w=.19, up=.1, lo=.17, sm=0, lobe=0), 'tiny': dict(w=.2, up=.03, lo=.07, sm=.05, lobe=0)}
        for k, v in S.get('visemes', {}).items(): Q[k] = {**Q[k], **v}
        V = s.muzzle_verts({}); keys = {k: s.muzzle_verts(q) for k, q in Q.items()}; n = 72; nr = len(V)//n; F, fm = [], []
        for i in range(nr-1):
            for j in range(n): F.append((i*n+j, (i+1)*n+j, (i+1)*n+(j+1) % n, i*n+(j+1) % n)); fm.append(1 if i < 4 else 0)
        F = np.array(F); inn = mats.pbr('MouthInside', S.get('mouthcol', '#6b2230'), rough=.6)
        def rel(X):
            if S['kind'] == 'clay': return X+geo.vert_normals(X, F)*(geo.noise3(X+3, 5, 8)*.006)[:, None]
            return X
        col = np.broadcast_to(C.get('muzzle', C['light']), V.shape).copy()
        if 'muzzle_mat' in S: mm = mats.body(S['muzzle_mat'])
        else: mm = mats.body('felt') if S['kind'] in ('knit', 'cord', 'boucle', 'plush', 'cloud') else s.mat
        s.muz = geo.make('Muzzle', rel(V), F, None, col, s.M, mats=[mm, inn], fmat=fm, keys={k: rel(v) for k, v in keys.items()})
        fz = S.get('fur')
        if fz and S.get('muzzle_fur', .4) and S['kind'] != 'boucle':
            i0 = 8*n; G = F[F.min(1) >= i0]-i0; V2 = V[i0:]; ny = S['nose']
            def mk(P):
                o = sstep(ny['r'][0]*.9, ny['r'][0]*1.6, np.hypot(P[:, 0], P[:, 2]-ny['z']-0)); q = P/np.array(m['r']); d = np.hypot(q[:, 0]/(S['mouth'].get('w', .62)+.12), (q[:, 2]-S['mouth'].get('cz', -.32))/.45); return np.where(P[:, 1] < m['r'][1]*.7, np.minimum(o, .35+.65*sstep(.7, 1.3, d)), 0)
            s.fuzz('Muzzle', V2, G, col[i0:], s.M, 5, share=.22, mask=mk, length=S.get('muzzle_fur', .4), keys={k: v[i0:] for k, v in keys.items()})
        s.msurf = geo.Surf(V, F[4*n:]); s.keyset = list(Q)
        # tongue, nose, philtrum
        ts = S.get('tongue_s', 1); TV, TF = geo.sellip(14, (.3*m['r'][0]*ts, .3*s.mdepth+.02, .2*m['r'][2]*ts)); s.tongue = geo.make('Tongue', TV, TF, mats.pbr('Tongue', S.get('tongue', '#e8808a'), rough=.4, sss=.3, ssss=.05), parent=s.M); s.tz = zc
        s.tongue.location = (0, front+s.mdepth*.62, zc-.2*m['r'][2])
        ny = S['nose']; P, nn = s.msurf.front(0, ny['z']); nr = np.array(ny['r'])
        def nw(D): D[:, 0] *= 1+ny.get('tri', .3)*D[:, 2]; return D
        NV, NF = geo.sellip(24, nr, ny.get('p', 2.5), nw); s.nose = geo.make('Nose', NV, NF, mats.pbr('Nose', ny.get('col', '#2b1a17'), rough=ny.get('rough', .22), coat=ny.get('coat', .8), coatr=.12, bump=ny.get('bump')), parent=s.M, loc=P-nn*nr[1]*.15); s.nose.rotation_euler = (math.asin(np.clip(nn[2], -1, 1))*-.7, 0, 0)
        ol, _ = s.mouth_outline({}); ztop = math.sin(ol[18, 1])*m['r'][2]-.01; zz = np.linspace(ny['z']-nr[2]*.6, ztop, 9); PP = np.array([s.msurf.front(0, z)[0] for z in zz])+np.array([0, -.004, 0])
        if S['mouth'].get('phil', True): PV, PF = geo.tube(PP, S['mouth'].get('philr', .015), 8); s.phil = geo.make('Philtrum', PV, PF, mats.pbr('Philtrum', S.get('line', S.get('mouthcol', '#6b2230')), rough=.7), parent=s.M)

    def cheeks(s):
        c = s.S.get('blush'); s.chk = []
        if not c or c.get('paint'): return
        m = mats.pbr('Blush', c['col'], rough=.8, sheen=.3, sss=.1, ssss=.05)
        for sg in (1, -1):
            p, n = s.hsurf.front(sg*c['x'], c['z']); V, F = geo.sellip(16, (c['r'], c['r']*.3, c['r']*.78)); o = geo.make('Blush', V, F, m, parent=s.H, loc=p+n*(c.get('out', 0)-c['r']*.12)); o.rotation_euler = (math.asin(n[2])*-1, 0, math.atan2(n[0], -n[1])); s.chk.append((o, o.location.copy(), Vector(n)))

    def ears(s):
        S = s.S; e = S['ear']; C = s.C; r = np.array(e['r']); n = s.res.get('ear') or {'knit': 80, 'cord': 80}.get(S['kind'], 40)
        for x, sg in (('R', 1), ('L', -1)):
            V, F = geo.sellip(n, (1, 1, 1), e.get('p', 2.1)); q = np.hypot(V[:, 0], V[:, 2]+.05); fr = V[:, 1] < 0
            dish = np.where(fr, 1-e.get('dish', .75)*np.exp(-(q/.62)**4), 1); inn = (1-sstep(.6, .68, q))*fr; V0 = V.copy(); V[:, 1] *= dish
            if 'warp' in e: V = e['warp'](V)
            V = V*r+np.array([0, 0, r[2]*e.get('rise', .62)]); V0 = V.copy(); V = s.surface(V, F, 'y', .8) if S['kind'] in ('knit', 'cord', 'clay') else V
            R = np.array((Matrix.Rotation(sg*e.get('splay', e['a']*.8)*D2R, 3, 'Y') @ Matrix.Rotation(sg*e.get('turn', 0)*D2R, 3, 'Z')))
            V = V@R.T; V0 = V0@R.T; col = C['main']*(1-inn[:, None])+C['inner']*inn[:, None]
            if 'ear' in C: col = C['ear']*(1-inn[:, None])+C['inner']*inn[:, None]
            k = s.hang('ear_'+x, 'ear'+x, S['earb'+x]); geo.make('Ear'+x, V, F, s.mat, col, k)
            imap = inn; from_tree = None
            if S.get('fur'):
                from mathutils.kdtree import KDTree
                t = KDTree(len(V0)); [t.insert(v, i) for i, v in enumerate(V0)]; t.balance(); s.fuzz('Ear'+x, V0, F, col, k, 7+sg, share=.13, length=e.get('fur', .7), mask=lambda P: np.array([1-.75*imap[t.find(p)[1]] for p in P]), comb=lambda P: P*1.0)

    def arm_shape(s, sg):
        S = s.S; a = S['arm']; L, pr, ra, rw = a['len'], a['paw'], a['r'], a.get('wrist', a['r']*.86); dense = S['kind'] in ('knit', 'cord'); nx, na = s.res.get('arm') or ((260, 180) if dense else (70, 40))
        u = (1-np.cos(np.linspace(0, math.pi, nx)))/2; u = u*.5+np.linspace(0, 1, nx)*.5; x = -ra+u*(L+pr+ra)*.9999+1e-5; t = np.clip(x/L, 0, 1); rc = ra+(rw-ra)*t
        c1 = np.sqrt(np.clip(1-np.clip(-x/ra, 0, 1)**2, 0, 1))*rc*np.sqrt(np.clip(1-np.clip((x-L)/rw, 0, 1)**2, 0, 1)); c2 = np.sqrt(np.clip(pr**2-((x-L)*1.0)**2, 0, None)); R = (c1**5+c2**5)**.2+1e-4; R[0] = R[-1] = 1e-5
        q = np.linspace(0, 2*math.pi, na, endpoint=False); V = np.stack([np.repeat(x, na), -np.outer(R, np.cos(q)).ravel()*a.get('flat', .94), np.outer(R, np.sin(q)).ravel()], 1)
        i, j = np.meshgrid(np.arange(nx-1), np.arange(na), indexing='ij'); f = np.stack([i*na+j, i*na+(j+1) % na, (i+1)*na+(j+1) % na, (i+1)*na+j], -1).reshape(-1, 4)[:, ::-1]
        # make sure faces point outward
        fn = geo.face_normals(V, f); cc = V[f].mean(1); cc[:, 0] = 0
        if (fn*cc).sum() < 0: f = f[:, ::-1]
        return V, f
    def arms(s):
        S = s.S; a = S['arm']; L = a['len']; pr = a['paw']; C = s.C
        for x, sg in (('R', 1), ('L', -1)):
            V, F = s.arm_shape(sg); fr = V[:, 1] < 0; uv = (V-np.array([L, 0, 0]))/pr; uv /= np.maximum(np.linalg.norm(uv, axis=1)[:, None], 1e-6); rho = np.arccos(np.clip(-uv[:, 1], -1, 1)); k = rho/np.maximum(np.hypot(uv[:, 0], uv[:, 2]), 1e-6); pa, pb = uv[:, 0]*k, uv[:, 2]*k   # flatten the round paw so pads keep their shape
            pad = np.hypot((pa+.12)/.5, pb/.6); m = (1-sstep(.92, 1.04, pad))*(V[:, 0] > L-pr*.9)
            for tz in (-.62, 0, .62): m = np.maximum(m, 1-sstep(.85, 1.1, np.hypot(pa-(.82 if tz == 0 else .62), pb-tz)/.2))
            m = (m*fr*S.get('pads', 1))[:, None]; base = S['arm_col'](V/np.array([L, 1, 1]), C) if 'arm_col' in S else C.get('arm', C['main']); col = base*(1-m)+C['pad']*m; V0 = V.copy()
            V = s.surface(V, F, 'x', .85, (0, 0, 0)); wf = lambda P: sstep(L*.5-.2, L*.5+.2, np.abs(P[:, 0]))
            if sg < 0: V = V*np.array([-1, 1, 1]); V0 = V0*np.array([-1, 1, 1]); F = F[:, ::-1]
            sh = S['sh']*np.array([sg, 1, 1]); W = wf(V0); ob = geo.make('Arm'+x, V+sh, F, s.mat, col, weights={'arm1'+x: 1-W, 'arm2'+x: W}); s.skin(ob); md = (m[:, 0] > .3)
            if S.get('fur'):
                f = S['fur']; from mathutils.kdtree import KDTree
                t = KDTree(len(V0)); [t.insert(v+sh, i) for i, v in enumerate(V0)]; t.balance(); f2 = lambda P: np.array([.0 if md[t.find(p)[1]] else 1. for p in P])
                s.fuzz('Arm'+x, V0+sh, F, col, None, 11+sg, share=.24, length=.8, mask=f2, weights={'arm1'+x: lambda P: 1-wf(P-sh), 'arm2'+x: lambda P: wf(P-sh)}, comb=lambda P: np.tile([sg*.8, 0, 0], (len(P), 1))); s.skin(bpy.data.objects['Arm'+x+'_fibre'], first=True)
    def skin(s, ob, first=False):
        ob.parent = s.rig; md = ob.modifiers.new('Rig', 'ARMATURE'); md.object = s.rig; md.use_deform_preserve_volume = True
        if first: ob.modifiers.move(len(ob.modifiers)-1, 0)

    def feet(s):
        S = s.S; f = S['foot']; C = s.C; r = np.array(f['r'])
        for x, sg in (('R', 1), ('L', -1)):
            V, F = geo.sellip(s.res.get('foot') or {'knit': 110, 'cord': 110}.get(S['kind'], 40), (1, 1, 1), f.get('p', 2.3)); fr = V[:, 1] < -.2; m = 1-sstep(.92, 1.03, np.hypot(V[:, 0]/.5, (V[:, 2]+.2)/.42))
            for tx, tz in ((-.5, .34), (0, .54), (.5, .34)): m = np.maximum(m, 1-sstep(.85, 1.08, np.hypot(V[:, 0]-tx, V[:, 2]-tz)/.17))
            m = (m*fr*S.get('pads', 1))[:, None]; col = C.get('foot', C['main'])*(1-m)+C['pad']*m; V = V*r; V0 = V.copy(); V = s.surface(V, F, 'y', .85)
            R = np.array(Matrix.Rotation(sg*f.get('out', 14)*D2R, 3, 'Z') @ Matrix.Rotation(-f.get('tip', 14)*D2R, 3, 'X')); V = V@R.T; V0 = V0@R.T; k = s.hang('foot_'+x, 'foot'+x, (f['c'][0]*sg, f['c'][1], f['c'][2])); geo.make('Foot'+x, V, F, s.mat, col, k); mm = m[:, 0] > .3
            if S.get('fur'):
                from mathutils.kdtree import KDTree
                t = KDTree(len(V0)); [t.insert(v, i) for i, v in enumerate(V0)]; t.balance(); s.fuzz('Foot'+x, V0, F, col, k, 21+sg, share=.14, length=.75, mask=lambda P: np.array([0. if mm[t.find(p)[1]] else 1. for p in P]))

    # ------------------------------------------------------------ performance
    def rig_pose(s, R, i):
        S = s.S; pb = s.rig.pose.bones; g = lambda c: float(R[c][i]) if c in R else anim.DEF.get(c, 0)
        def q(y, p, t): return Quaternion((0, 1, 0), y*D2R) @ Quaternion((1, 0, 0), p*D2R) @ Quaternion((0, 0, 1), -t*D2R)
        b = pb['body']; sq = g('b_sq'); w = 1/math.sqrt(max(sq, .3)); b.rotation_quaternion = q(g('b_yaw'), g('b_pitch'), g('b_tilt')); b.scale = (w, sq, w); pb['root'].location = (g('b_x'), max(g('b_z'), -.02), 0)
        h = pb['head']; hs = g('h_sq'); w = 1/math.sqrt(max(hs, .3)); h.rotation_quaternion = q(g('h_yaw'), g('h_pitch'), g('h_tilt')); h.scale = (w, hs, w); h.location = (0, 0, g('h_fwd'))
        for x, sg in (('R', 1), ('L', -1)):
            e = g('e'+x); pb['ear'+x].rotation_quaternion = q(-sg*e*.25, -e*.35, -sg*e*S['ear'].get('swing', .8)); st = 1+e*.004; pb['ear'+x].scale = (1/st**.5, st, 1/st**.5)
            pb['foot'+x].rotation_quaternion = q(0, -g('f'+x), sg*g('f'+x)*.4)
        bpy.context.view_layer.update(); BM = b.matrix; HM = h.matrix; Br = BM.to_quaternion() @ b.bone.matrix_local.to_quaternion().inverted(); Hr = HM.to_quaternion() @ h.bone.matrix_local.to_quaternion().inverted(); b0 = BM.translation
        s.toppos = np.array(HM.translation)+np.array([0, 0, S['top']-S['neck'][2]]); Ts = {}
        for x, sg in (('R', 1), ('L', -1)):
            wt = min(1, max(0, g(f'a{x}w'))); P = b0+Br @ Vector((sg*g(f'a{x}x'), g(f'a{x}y'), g(f'a{x}z'))); H = HM.translation+Hr @ (Vector((sg*g(f'a{x}hx'), g(f'a{x}hy'), g(f'a{x}hz')))+Vector(S['hc']-S['neck']))
            T = P.lerp(H, wt); mid = math.sin(math.pi*min(max(wt, 0), 1)); T.y -= .14*mid   # swing round the tummy, not through it
            Ts[x] = T
        if S.get('arcs'): player.keep_clear(S, Ts, HM.translation, np.array(Hr.to_matrix()), b0, np.array(Br.to_matrix()))
        for x, sg in (('R', 1), ('L', -1)):
            T = Vector(Ts[x])
            A = BM @ (b.bone.matrix_local.inverted() @ Vector(S['sh']*np.array([sg, 1, 1]))); d = T-A; D = d.length; L1, L2 = s.L1, s.L2; st = max(1, D/(L1+L2)*1.001); L1 *= st; L2 *= st; u = d.normalized()
            pole = Br @ Vector((sg*.75, .1, -.75)); pole = (pole-u*pole.dot(u)).normalized(); c = (L1*L1+D*D-L2*L2)/(2*L1*D) if D > 1e-4 else 0; c = max(-1, min(1, c)); el = A+u*(L1*c)+pole*(L1*math.sqrt(max(0, 1-c*c)))
            pal = Br @ Vector((sg*g(f'p{x}x'), g(f'p{x}y'), g(f'p{x}z'))); 
            for nm, a, e in (('arm1', A, el), ('arm2', el, T)):
                Y = (e-a).normalized(); Z = (pal-Y*pal.dot(Y)); Z = Z.normalized() if Z.length > 1e-3 else pole; X = Y.cross(Z); k = 1/math.sqrt(st)
                pb[nm+x].matrix = Matrix(((X.x*k, Y.x*st, Z.x*k, a.x), (X.y*k, Y.y*st, Z.y*k, a.y), (X.z*k, Y.z*st, Z.z*k, a.z), (0, 0, 0, 1))); bpy.context.view_layer.update()

    def bake_rig(s, R, frames):
        s.rig.data.pose_position = 'POSE'; last = {}
        for i in frames:
            s.rig_pose(R, i % anim.N)
            for pb in s.rig.pose.bones:
                q = pb.rotation_quaternion
                if pb.name in last and last[pb.name].dot(q) < 0: pb.rotation_quaternion = -q
                last[pb.name] = pb.rotation_quaternion.copy()
                for c in ('location', 'rotation_quaternion', 'scale'): pb.keyframe_insert(c, frame=i)
    def bake_face(s, R, frames):
        S = s.S; g0 = lambda c, i: float(R[c][i % anim.N]) if c in R else anim.DEF.get(c, 0); kb = s.muz.data.shape_keys.key_blocks; fz = bpy.data.objects.get('Muzzle_fibre'); kf = fz.data.shape_keys.key_blocks if fz else None
        for i in frames:
            g = lambda c: g0(c, i); sh = {x: float(np.clip(max(g('blink'), g('hap')+g('hap'+x), g('lid')+g('lid'+x)-.3), 0, 1)) for x in 'LR'}; s.xeye = g('xeye'); s.place_eyes(g('gx'), g('gy'), g('wide'), i, sh, {x: max(0, g('xmag'+x)) for x in 'LR'})
            for x in 'LR':
                bl = np.clip(max(g('blink'), g('blink'+x)), 0, 1); hp = np.clip(g('hap')+g('hap'+x), 0, 1.05); lid = np.clip(g('lid')+g('lid'+x), 0, 1); hp_ = hp; bl = bl*(1-hp); lid = max(bl, lid*(1-hp)); u = -84+114*lid+48*hp_; d = -84+54*max(bl, lid*.35)+118*hp_
                e = s.eye[x]; e['U'].rotation_euler = (u*D2R, 0, 0); e['D'].rotation_euler = (-d*D2R*1, 0, 0); s.place_brow(x, g(f'br{x}z'), g(f'br{x}a'), i)
                e['D'].rotation_euler = (d*D2R*-1, 0, 0)
                for k in 'UD': e[k].keyframe_insert('rotation_euler', frame=i)
                if S.get('arcs'): s.shut_eyes(x, bl, hp, i)
                cl = float(np.clip(max(bl, hp, lid*1.5)*2.2, 0, 1)); q = .86+.14*cl   # lash line tucks inside the eye while it is open
                for k in 'UD': e['lash'+k].scale = (q,)*3; e['lash'+k].keyframe_insert('scale', frame=i)
                vis = max(0.001, 1-1.4*max(bl, hp, (lid-.5)*2 if lid > .5 else 0))
                for k in ('g0', 'g1'):
                    if k in e: e[k].scale = (vis,)*3; e[k].keyframe_insert('scale', frame=i)
            op = 0
            for m in s.keyset:
                v = float(np.clip(g('m_'+m), -.05, 1.1)); kb[m].value = v; kb[m].keyframe_insert('value', frame=i); op += v*{'open': 1, 'wide': .55, 'grin': 1, 'O': .55, 'oo': .1}.get(m, 0)
                if kf: kf[m].value = v; kf[m].keyframe_insert('value', frame=i)
            op = min(1, max(0, op)); s.tongue.scale = (max(.2, op),)*3; mr = S['muzzle']['r']; tz = s.tz-(.1+.2*op)*mr[2]; s.tongue.location = (0, -math.sqrt(max(.05, 1-(tz/mr[2])**2))*mr[1]+s.mdepth*.75+.02, tz); s.tongue.location += Vector((0, -.17, -.075))*g('blep'); s.tongue.scale = (max(s.tongue.scale.x, 1.0*g('blep')),)*3; s.tongue.keyframe_insert('scale', frame=i); s.tongue.keyframe_insert('location', frame=i)
            c = g('ch')
            for o, l, n in s.chk: o.location = l+Vector((0, 0, .05*(c-.25)))+n*.02*(c-.25); o.scale = (1+.18*(c-.25),)*3; o.keyframe_insert('location', frame=i); o.keyframe_insert('scale', frame=i)
            sq = 1+.08*op-.05*g('m_oo'); s.M.scale = (1+.05*c-.03*op, 1, sq*.99+.01); s.M.keyframe_insert('scale', frame=i)
            for fn in getattr(s, 'ticks', []): fn(i, i/anim.FPS, g)
