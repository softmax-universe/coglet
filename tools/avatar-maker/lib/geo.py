"""Mesh building: every body part is plain numpy geometry turned into one Blender mesh."""
import bpy, numpy as np, math
from mathutils import Vector
from mathutils.bvhtree import BVHTree

RECOLOR = {}   # filled by schemes.py: accessory colour -> scheme colour, '*' -> what to do with every other named colour
def lin(h):
    if not isinstance(h, str): return np.array(h if len(h) > 4 else h[:3], float)   # long vectors are role weights, used by export.py
    if RECOLOR: h = RECOLOR[h] if h in RECOLOR else RECOLOR['*'](h) if RECOLOR.get('*') else h
    h = h.lstrip('#'); c = np.array([int(h[i:i+2], 16)/255 for i in (0, 2, 4)])
    return np.where(c <= .04045, c/12.92, ((c+.055)/1.055)**2.4)

def sstep(a, b, x):
    t = np.clip((x-a)/(b-a), 0, 1); return t*t*(3-2*t)

def cube_sphere(n):
    """Evenly spaced quad sphere, unit radius."""
    a = np.tan(np.linspace(-math.pi/4, math.pi/4, n+1)); V, F = [], []
    U, W = np.meshgrid(a, a, indexing='ij'); o = np.ones_like(U); off = 0
    for ax in ((o, U, W), (-o, W, U), (W, o, U), (U, -o, W), (U, W, o), (W, U, -o)):
        P = np.stack(ax, -1).reshape(-1, 3); V.append(P/np.linalg.norm(P, axis=1)[:, None])
        i, j = np.meshgrid(np.arange(n), np.arange(n), indexing='ij'); q = (i*(n+1)+j).ravel()+off
        F.append(np.stack([q, q+n+1, q+n+2, q+1], 1)); off += (n+1)**2
    V = np.concatenate(V); F = np.concatenate(F)
    _, idx, inv = np.unique(np.round(V, 6), axis=0, return_index=True, return_inverse=True)
    return V[idx], inv.reshape(-1)[F]

def face_normals(V, F):
    n = np.cross(V[F[:, 2]]-V[F[:, 0]], V[F[:, 3]]-V[F[:, 1]])
    return n/np.maximum(np.linalg.norm(n, axis=1)[:, None], 1e-12)

def vert_normals(V, F):
    n = np.cross(V[F[:, 2]]-V[F[:, 0]], V[F[:, 3]]-V[F[:, 1]]); N = np.zeros_like(V)
    for k in range(4): np.add.at(N, F[:, k], n)
    return N/np.maximum(np.linalg.norm(N, axis=1)[:, None], 1e-12)

def sellip(n, r, p=2.0, warp=None):
    """Superellipsoid with radii r and squareness p; warp(V_unit)->V_unit reshapes it."""
    D, F = cube_sphere(n)
    P = np.atleast_1d(p); p3 = float(P[0])
    D = D/((np.abs(D)**p3).sum(1)**(1/p3))[:, None]
    if warp: D = warp(D.copy())
    return D*np.array(r, float), F

def noise3(P, scale, seed=0):
    """Cheap smooth noise from summed random sines, about -1..1."""
    rng = np.random.default_rng(seed); s = 0
    for _ in range(9):
        k = rng.normal(size=3)*scale; s = s+np.sin(P@k+rng.uniform(0, 6.28))
    return s/4.2

# ---------- knitted and ribbed relief, computed as real displacement
def knit_h(row, ang, n):
    """Stockinette stitch height. row: running row coordinate, ang 0..1 around, n stitches around."""
    t = row-np.floor(row); s = (ang*n) % 1.0
    def leg(c, lean):
        d = (s-(c+lean*(t-.5)))/.235
        return np.sqrt(np.clip(1-d*d, 0, 1))
    h = np.maximum(leg(.26, -.2), leg(.74, .2))
    return h*(.62+.38*np.sin(math.pi*np.clip(t, 0, 1))**.7)

def relief(kind, V, F, size=.1, depth=.03, axis='z', center=None):
    """Displace along normals. axis is the pole of the wrap: z for head/body, x for arms."""
    N = vert_normals(V, F); c = V.mean(0) if center is None else np.array(center, float); P = V-c
    if axis == 'z': a, b, h = P[:, 0], -P[:, 1], P[:, 2]
    elif axis == 'x': a, b, h = P[:, 2], -P[:, 1], P[:, 0]
    else: a, b, h = P[:, 0], P[:, 2], -P[:, 1]
    ang = (np.arctan2(a, b)/(2*math.pi)) % 1.0; rad = np.hypot(a, b); R = rad.max()
    if axis == 'x': run = h
    else: run = np.arctan2(h, rad)*(R+np.abs(h).max())/2
    row = run/size
    # stitches around stay whole numbers; halve toward the poles so they never pinch
    rr = np.zeros_like(rad); k = np.floor(row).astype(int); k -= k.min()
    s = np.bincount(k, rad); m = np.bincount(k); rr = (s/np.maximum(m, 1))[k]
    base = max(8, int(round(2*math.pi*R/size/8))*8)
    lvl = np.clip(np.floor(np.log2(np.maximum(R/np.maximum(rr, 1e-3), 1))+.35), 0, 3)
    n = base/2**lvl
    if kind == 'knit': H = knit_h(row, ang, n)
    else: H = np.abs(np.cos(math.pi*ang*n))**.55
    return V+N*(H*depth)[:, None]

def make(name, V, F, mat=None, col=None, parent=None, loc=None, mats=None, fmat=None, smooth=True, weights=None, keys=None):
    me = bpy.data.meshes.new(name); V = np.asarray(V, float)
    F = F.tolist() if isinstance(F, np.ndarray) else F
    me.from_pydata(V.tolist(), [], F); ob = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(ob)
    if smooth: me.polygons.foreach_set('use_smooth', [True]*len(me.polygons))
    for m in (mats or ([mat] if mat else [])): me.materials.append(m)
    if fmat is not None: me.polygons.foreach_set('material_index', np.asarray(fmat, int))
    if col is not None:
        col = np.broadcast_to(np.asarray(col, float), (len(V), 3))
        at = me.color_attributes.new('Col', 'FLOAT_COLOR', 'POINT')
        at.data.foreach_set('color', np.concatenate([col, np.ones((len(V), 1))], 1).ravel())
    if weights:
        for g, w in weights.items():
            vg = ob.vertex_groups.new(name=g); q = np.round(w*40).astype(int)
            for lv in np.unique(q):
                if lv > 0: vg.add(np.nonzero(q == lv)[0].tolist(), lv/40, 'REPLACE')
    if keys:
        ob.shape_key_add(name='Basis')
        for k, KV in keys.items():
            sk = ob.shape_key_add(name=k); sk.data.foreach_set('co', np.asarray(KV, float).ravel()); sk.value = 0
    if parent: ob.parent = parent
    if loc is not None: ob.location = loc
    me.update(); return ob

def tube(pts, r, n=12, closed=False, caps=True):
    """Round tube along points; r is a number or one radius per point. Ends are rounded."""
    P = np.asarray(pts, float); m = len(P); r = np.broadcast_to(np.asarray(r, float), (m,)).copy()
    if closed: T = np.roll(P, -1, 0)-np.roll(P, 1, 0)
    else: T = np.gradient(P, axis=0)
    T /= np.maximum(np.linalg.norm(T, axis=1)[:, None], 1e-9)
    if caps and not closed:
        P2, r2, T2 = [], [], []
        for a in (90, 70, 45, 20): P2.append(P[0]-T[0]*r[0]*math.sin(math.radians(a))); r2.append(r[0]*max(math.cos(math.radians(a)), .02)); T2.append(T[0])
        P2 += list(P); r2 += list(r); T2 += list(T)
        for a in (20, 45, 70, 90): P2.append(P[-1]+T[-1]*r[-1]*math.sin(math.radians(a))); r2.append(r[-1]*max(math.cos(math.radians(a)), .02)); T2.append(T[-1])
        P, r, T = np.array(P2), np.array(r2), np.array(T2); m = len(P)
    ref = np.array([0, 0, 1.]) if abs(T[0][2]) < .9 else np.array([1., 0, 0]); V = []
    u = np.cross(T[0], ref); u /= np.linalg.norm(u)
    for i in range(m):
        u = u-T[i]*(u@T[i]); u /= max(np.linalg.norm(u), 1e-9); w = np.cross(T[i], u)
        for j in range(n):
            a = 2*math.pi*j/n; V.append(P[i]+r[i]*(math.cos(a)*u+math.sin(a)*w))
    F = []
    for i in range(m if closed else m-1):
        for j in range(n):
            a, b = i*n+j, i*n+(j+1) % n; c, d = ((i+1) % m)*n+(j+1) % n, ((i+1) % m)*n+j; F.append((a, b, c, d))
    return np.array(V), np.array(F)

def extrude(outline, depth, bevel=.03, steps=4):
    """Solid from a 2D outline in XZ, rounded edges, facing -Y."""
    O = np.asarray(outline, float); n = len(O)
    if (O[:, 0]*np.roll(O[:, 1], -1)-np.roll(O[:, 0], -1)*O[:, 1]).sum() < 0: O = O[::-1]   # counter-clockwise
    d = np.roll(O, -1, 0)-np.roll(O, 1, 0); nn = np.stack([d[:, 1], -d[:, 0]], 1); nn /= np.linalg.norm(nn, axis=1)[:, None]
    R = []
    for s in (-1, 1):
        for k in range(steps+1):
            a = (k if s < 0 else steps-k)/steps*math.pi/2
            q = O+nn*bevel*(math.sin(a)-1); R.append(np.stack([q[:, 0], np.full(n, s*(depth/2-bevel+bevel*math.cos(a))), q[:, 1]], 1))
    V = np.concatenate(R); F = []
    for i in range(len(R)-1):
        for j in range(n): F.append((i*n+j, i*n+(j+1) % n, (i+1)*n+(j+1) % n, (i+1)*n+j))
    m = len(V); V = np.concatenate([V, R[0], R[-1]])   # caps get their own vertices so they shade flat
    F = [f[::-1] for f in F]; V = np.concatenate([V, [R[0].mean(0)], [R[-1].mean(0)]]); F += [(m+2*n, m+j, m+(j+1) % n) for j in range(n)]+[(m+2*n+1, m+n+(j+1) % n, m+n+j) for j in range(n)]
    return V, F

def star(n=5, r=1, inner=.55, soft=6):
    a = np.linspace(0, 2*math.pi, n*2*soft, endpoint=False)+math.pi/2
    k = (np.cos(n*(a-math.pi/2))+1)/2; rr = inner*r+(1-inner)*r*k**1.25
    return np.stack([np.cos(a)*rr, np.sin(a)*rr], 1)

def gear(teeth=8, r=1, h=.22):
    a = np.linspace(0, 2*math.pi, teeth*16, endpoint=False)
    k = 1/(1+np.exp(-7*np.cos(teeth*a))); rr = r*(1-h)+r*h*k
    return np.stack([np.cos(a)*rr, np.sin(a)*rr], 1)

class Surf:
    """Raycast helper so features sit exactly on a surface."""
    def __init__(s, V, F): s.b = BVHTree.FromPolygons(np.asarray(V).tolist(), F.tolist() if isinstance(F, np.ndarray) else F)
    def front(s, x, z):
        h = s.b.ray_cast(Vector((x, -9, z)), Vector((0, 1, 0)))
        if h[0] is None: h = s.b.find_nearest(Vector((x, -.5, z)))
        n = h[1] if h[1].y < 0 else -h[1]; return np.array(h[0]), np.array(n)
    def out(s, d, o=(0, 0, 0)):
        d = Vector(d).normalized(); h = s.b.ray_cast(Vector(o)+d*9, -d); return np.array(h[0]), np.array(d)

# ---------- fibres: tiny triangles carry each hair, so hair follows bones and shape keys without flicker
def fibre_nodes(kind, mat, bend=.5):
    ng = bpy.data.node_groups.new('Fibres_'+kind, 'GeometryNodeTree')
    ng.interface.new_socket('Geometry', in_out='INPUT', socket_type='NodeSocketGeometry')
    ng.interface.new_socket('Geometry', in_out='OUTPUT', socket_type='NodeSocketGeometry')
    N, L = ng.nodes, ng.links
    def nd(t, **k):
        x = N.new(t)
        for a, b in k.items(): setattr(x, a, b)
        return x
    def named(nm, typ): x = nd('GeometryNodeInputNamedAttribute', data_type=typ); x.inputs['Name'].default_value = nm; return x.outputs[0]
    gi, go = nd('NodeGroupInput'), nd('NodeGroupOutput')
    idx, pos = nd('GeometryNodeInputIndex'), nd('GeometryNodeInputPosition')
    ev = []
    for k in (0, 1):
        cf = nd('GeometryNodeCornersOfFace'); L.new(idx.outputs[0], cf.inputs['Face Index']); cf.inputs['Sort Index'].default_value = k
        vc = nd('GeometryNodeVertexOfCorner'); L.new(cf.outputs['Corner Index'], vc.inputs[0])
        fi = nd('GeometryNodeFieldAtIndex', data_type='FLOAT_VECTOR', domain='POINT'); L.new(vc.outputs[0], fi.inputs['Index']); L.new(pos.outputs[0], fi.inputs['Value']); ev.append(fi.outputs[0])
    sub = nd('ShaderNodeVectorMath', operation='SUBTRACT'); L.new(ev[1], sub.inputs[0]); L.new(ev[0], sub.inputs[1])
    g = gi.outputs[0]
    for nm, src in (('fn', nd('GeometryNodeInputNormal').outputs[0]), ('ft', sub.outputs[0])):
        st = nd('GeometryNodeStoreNamedAttribute', data_type='FLOAT_VECTOR', domain='FACE'); st.inputs['Name'].default_value = nm
        L.new(g, st.inputs['Geometry']); L.new(src, st.inputs['Value']); g = st.outputs[0]
    mp = nd('GeometryNodeMeshToPoints', mode='FACES'); L.new(g, mp.inputs[0])
    ax = nd('FunctionNodeAxesToRotation', primary_axis='Z', secondary_axis='X')
    L.new(named('fn', 'FLOAT_VECTOR'), ax.inputs[0]); L.new(named('ft', 'FLOAT_VECTOR'), ax.inputs[1])
    if kind == 'curl':
        c = nd('GeometryNodeCurveSpiral'); c.inputs['Resolution'].default_value = 7; c.inputs['Rotations'].default_value = 1.6
        c.inputs['Start Radius'].default_value = .55; c.inputs['End Radius'].default_value = .28; c.inputs['Height'].default_value = .9
    else:
        c = nd('GeometryNodeCurveQuadraticBezier'); c.inputs['Resolution'].default_value = 3
        c.inputs['Start'].default_value = (0, 0, 0); c.inputs['Middle'].default_value = (.05, 0, .62); c.inputs['End'].default_value = (1, 0, 1)
    ins = nd('GeometryNodeInstanceOnPoints'); L.new(mp.outputs[0], ins.inputs['Points']); L.new(c.outputs[0], ins.inputs['Instance'])
    L.new(ax.outputs[0], ins.inputs['Rotation']); L.new(named('scl', 'FLOAT_VECTOR'), ins.inputs['Scale'])
    rz = nd('GeometryNodeRealizeInstances'); L.new(ins.outputs[0], rz.inputs[0])
    sp = nd('GeometryNodeSplineParameter'); mr = nd('ShaderNodeMapRange')
    mr.inputs['To Min'].default_value = 1; mr.inputs['To Max'].default_value = .85 if kind == 'curl' else .25; L.new(sp.outputs['Factor'], mr.inputs['Value'])
    mul = nd('ShaderNodeMath', operation='MULTIPLY'); L.new(named('rad', 'FLOAT'), mul.inputs[0]); L.new(mr.outputs[0], mul.inputs[1])
    sr = nd('GeometryNodeSetCurveRadius'); L.new(rz.outputs[0], sr.inputs['Curve']); L.new(mul.outputs[0], sr.inputs['Radius'])
    sm = nd('GeometryNodeSetMaterial'); sm.inputs['Material'].default_value = mat
    # Cycles 5.3 skips node-generated curves here, so strands become thin three-sided mesh tubes
    pr = nd('GeometryNodeCurvePrimitiveCircle'); pr.inputs['Resolution'].default_value = 3; pr.inputs['Radius'].default_value = 1.0
    cm = nd('GeometryNodeCurveToMesh'); L.new(rz.outputs[0], cm.inputs['Curve']); L.new(pr.outputs[0], cm.inputs['Profile Curve'])
    if 'Scale' in cm.inputs: L.new(mul.outputs[0], cm.inputs['Scale'])
    else: L.new(sr.outputs[0], cm.inputs['Curve'])
    L.new(cm.outputs[0], sm.inputs['Geometry']); L.new(sm.outputs[0], go.inputs[0]); return ng

def fibres(name, V, F, col, ng, count, length, radius, bend=.5, clump=0, comb=None, mask=None, seed=1, parent=None, loc=None, weights=None, keys=None, jitter=.35, tone=.12):
    """Scatter count fibres on a mesh. mask(P)->0..1 scales length (0 removes). comb(P)->direction."""
    rng = np.random.default_rng(seed); F = np.asarray(F)
    A = np.linalg.norm(np.cross(V[F[:, 2]]-V[F[:, 0]], V[F[:, 3]]-V[F[:, 1]]), axis=1); f = rng.choice(len(F), count, p=A/A.sum())
    u, v = rng.random(count), rng.random(count); W = np.stack([(1-u)*(1-v), u*(1-v), u*v, (1-u)*v], 1); Q = F[f]
    at = lambda X: (X[Q]*(W[..., None] if X.ndim > 1 else W)).sum(1)
    P = at(V); N = at(vert_normals(V, F)); N /= np.linalg.norm(N, axis=1)[:, None]
    m = np.ones(count) if mask is None else mask(P); keep = m > .04
    f, W, Q, P, N, m = f[keep], W[keep], Q[keep], P[keep], N[keep], m[keep]; n = len(P)
    T = rng.normal(size=(n, 3))*jitter
    if comb is not None: T += comb(P)
    b = np.full(n, bend)*rng.uniform(.6, 1.3, n)
    if clump:
        C = P[rng.choice(n, clump, replace=False)]; best = np.zeros(n, int)
        for i in range(0, n, 4000): best[i:i+4000] = np.argmin(((P[i:i+4000, None]-C[None])**2).sum(-1), 1)
        d = C[best]-P; dl = np.linalg.norm(d, axis=1); g = d*(1/np.maximum(length, 1e-3))+T*.35; T = g; b = np.clip(np.linalg.norm(g, axis=1), .1, 1.1)
        m = m*(1.1-.3*np.clip(dl/np.maximum(dl.max(), 1e-6), 0, 1))
    T -= N*(T*N).sum(1)[:, None]; T /= np.maximum(np.linalg.norm(T, axis=1)[:, None], 1e-9); B = np.cross(N, T); e = 1e-3
    TV = np.stack([P, P+T*e, P+B*e], 1).reshape(-1, 3); TF = np.arange(3*n).reshape(-1, 3)
    kk = None
    if keys: kk = {k: np.stack([(q := at(KV)), q+T*e, q+B*e], 1).reshape(-1, 3) for k, KV in keys.items()}
    ob = make(name, TV, TF, parent=parent, loc=loc, smooth=False, keys=kk, weights={g: np.repeat(w(P), 3) for g, w in weights.items()} if weights else None)
    ln = length*m*rng.uniform(.75, 1.15, n); me = ob.data
    a = me.attributes.new('scl', 'FLOAT_VECTOR', 'FACE'); S = np.stack([ln*b if ng.name.startswith('Fibres_h') else ln, ln, ln], 1); a.data.foreach_set('vector', S.ravel())
    a = me.attributes.new('rad', 'FLOAT', 'FACE'); a.data.foreach_set('value', radius*rng.uniform(.7, 1.2, n))
    C = np.broadcast_to(col, V.shape) ; C = at(np.array(C))*(1+rng.normal(0, tone, n))[:, None]
    a = me.attributes.new('Col', 'FLOAT_COLOR', 'FACE'); a.data.foreach_set('color', np.concatenate([np.clip(C, 0, 1), np.ones((n, 1))], 1).ravel())
    return ob
