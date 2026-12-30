"""Plays behaviors.json on the channels of anim.py: step targets, springs, layered waves and props. live/ mirrors this file line for line (Player.swift)."""
import json, math, os, bisect, numpy as np
R_ = os.path.dirname(os.path.dirname(os.path.abspath(__file__))); D = json.load(open(R_+'/behaviors/behaviors.json')); BY = {b['name']: b for b in D['behaviors']}; CH = [c['name'] for c in D['channels']]; IX = {c: i for i, c in enumerate(CH)}
DT = 1/240; SMOOTH = .028; FADE = .22; MOUTHS = [c for c in CH if c.startswith('m_')]; BREATH = [('b_sq', .012, 0), ('h_pitch', .8, -1), ('eL', 1.5, -1.6), ('eR', 1.5, -1.6)]
SCALED = {c for c in CH if c[:2] in ('b_', 'h_', 'br') or c in ('eL', 'eR', 'fL', 'fR', 'ch', 'wide')}   # what intensity stretches; paws and gaze keep their places
SKIP = {6: {'headphones'}, 10: {'headphones'}}   # already wearing something there
def lookup(name, num=None): name = D['aliases'].get(name, name); return D['signatures'].get(name, {}).get(str(num), name) if num else name

def keep_clear(S, T, hp, HR, bp, BR):
    """Push paw centres out of the head, muzzle, tummy and each other. T: {'R','L'} world positions, changed in place."""
    pr = S['arm']['paw']; f = (S.get('fur') or {}).get('len', 0)*.5; h, b, m = S['head'], S['body'], S['muzzle']; hc = np.array(S['hc'])-np.array(S['neck']); hp, bp = np.array(hp), np.array(bp)
    def out(P, c, r, p, a):
        q = P-c; d = (np.abs(q/(np.array(r)*a+pr*.8+f))**p).sum()**(1/p); return c+q/d if d < 1 else P
    for x in T:
        P = HR.T@(np.array(T[x])-hp)-hc; P = out(P, np.zeros(3), h['r'], h.get('p', 2.2), .97); P = out(P, np.array(m['c']), m['r'], 2., .95); P = BR.T@(HR@(P+hc)+hp-bp); P = out(P, np.array([0, 0, S['bz']]), b['r'], 2.2, .86); T[x] = BR@P+bp
    d = T['R']-T['L']; n = np.linalg.norm(d); w = 1.72*pr
    if n < w: k = d/max(n, 1e-6)*(w-n)/2; T['R'] = T['R']+k; T['L'] = T['L']-k

def points(B):
    """Named places on one bear: name -> (space, xyz) for its screen-right side. Spaces: body, head (from head centre), top, world, pawR."""
    S = B.S; e, m, h, b, a = S['eye'], S['muzzle'], S['head'], S['body'], S['arm']; pr = a['paw']; pt = S['pt']; c = pt['chest']; sh = S['sh']; bz = S['bz']; Q = {}
    for k in ('chin', 'ear', 'cheek', 'head'): Q[k] = ('head', pt[k])
    for k in ('gest', 'up', 'chest'): Q[k] = ('body', pt[k])
    fr = lambda x, z, o: (lambda q: q[0]+q[1]*o)(B.hsurf.front(x, z)); w = B.S['body']['r']; bf = lambda x, z: -w[1]*math.sqrt(max(.1, 1-(x/w[0])**2-(z/w[2])**2)); ly = -(max(h['r'][1], -m['c'][1]+m['r'][1])+.21); ex = e['x']
    Q.update(rest=('body', S['rest']['paw']), eye=('head', fr(ex, e['z'], pr*.75)), brow=('head', fr(ex*.9, e['z']+e['r'][2]+.2, pr*.75)), mouth=('head', (.02, m['c'][1]-m['r'][1]-pr*.62, m['c'][2]-.38*m['r'][2])), belly=('body', (.2, bf(.2, -.05)-pr*.6, bz-.05)), hip=('body', (w[0]+.1, -.18, bz-.02)),
             front=('body', (sh[0]*.55, -w[1]-.85, sh[2]+.1)), side=('body', (sh[0]+a['len']*.62, -.12, sh[2]-a['len']*.62)), lap=('body', (.34, -w[1]-.3, bz-.24)), keys=('body', (.22, -w[1]-.38, bz+.02)), book=('body', (.4, -w[1]-.42, bz+.06)), lens=('head', (ex+.306, ly, e['z']-.605)), lens2=('head', (-ex+.306, ly, e['z']-.605)),
             mug=('body', (.36, c[1]-.1, c[2]-.18)), mug2=('body', (.24, c[1]-.16, c[2]-.16)), spoon=('body', (.42, c[1]-.26, c[2]+.38)), clock=('body', (pt['gest'][0]-.02, -.78, pt['gest'][2]+.02)), envelope=('body', (.3, -w[1]-.5, bz+.28)), umbrella=('body', (sh[0]+.42, -.78, sh[2]-.05)), hold=('body', c),
             top=('top', (0, 0, 0)), world=('world', (0, 0, 0)), none=('none', (0, 0, 0)), pawR=('pawR', (0, 0, 0)), nose=('head', (0, m['c'][1]-m['r'][1]-.02, m['c'][2]+S['nose']['z'])), headc=('head', (0, -.05, 0)), lenspos=('head', (0, ly+.04, e['z'])), mugpos=('body', (-.06, c[1]-.16, c[2]-.12)), steam=('body', (.42, c[1]-.3, c[2]+.05)))
    for s, g in (('R', 1), ('L', -1)): f = fr(ex, e['z'], e['r'][1]*.6+e.get('out', 0)); E = np.array(S['earb'+s])-np.array(S['hc']); Q['eye'+s] = ('head', (g*f[0], f[1], f[2])); Q['ear'+s] = ('head', E+np.array([g*.05, 0, S['ear']['r'][2]*.8])); Q['earcup'+s] = ('head', (g*(h['r'][0]+.03), -.05, 0))
    return {k: (s, [round(float(x), 5) for x in v]) for k, (s, v) in Q.items()}

class Track:
    """One behaviour compiled for one bear: channel -> (times, values), paws resolved to channels."""
    def __init__(s, d, pts, k=1.):
        s.d = d; s.L = d['length']; s.loop = d['loop']; s.k = k; s.c = {}
        for c, v in d.get('keys', {}).items(): r = D['channels'][IX[c]]['rest']; g = k if c in SCALED else min(1, k) if c.startswith(('m_', 'hap')) else 1; s.c[IX[c]] = ([q[0] for q in v], [r+(q[1]-r)*g for q in v])
        for x, v in d.get('arms', {}).items():
            for t, pt, dx, dy, dz, *pal in v:
                sp, o = pts[pt]; h = sp == 'head'; vals = {f'a{x}'+('hx' if h else 'x'): o[0]+dx, f'a{x}'+('hy' if h else 'y'): o[1]+dy, f'a{x}'+('hz' if h else 'z'): o[2]+dz, f'a{x}w': float(h), f'p{x}x': pal[0], f'p{x}y': pal[1], f'p{x}z': pal[2]}
                for c, w in vals.items(): T, V = s.c.setdefault(IX[c], ([], [])); T.append(t); V.append(w)
    def at(s, i, t):
        T, V = s.c[i]; j = bisect.bisect_right(T, t+1e-9)-1
        return V[j] if j >= 0 else V[-1] if s.loop else None
    def extra(s, t, add):
        for c, amp, hz, t0, t1, ph in s.d.get('waves', []):
            e = 1. if t0 is None else max(0, min(1, (t-t0)/.25))*max(0, min(1, (t1-t)/.25)); e = e*e*(3-2*e); add[IX[c]] += amp*s.k*e*math.sin(2*math.pi*hz*(t-(t0 or 0))+ph)
        for b in s.d.get('blinks', []):
            u = t-b
            if 0 < u < .3: v = u/.08 if u < .08 else 1 if u < .14 else (.3-u)/.16; add[IX['blink']] += v; add[IX['brLz']] -= .12*v; add[IX['brRz']] -= .12*v

class Player:
    def __init__(s, pts, num, base='idle', breath=None):
        s.pts, s.num = pts, num; C = D['channels']; s.rest = np.array([c['rest'] for c in C], float); s.K = np.array([(c['damp']/(math.pi*c['hz']), 1/(2*math.pi*c['hz'])**2, c['antic']*c['damp']/(2*math.pi*c['hz'])) for c in C])
        for x in 'RL':
            for k, o in (('', pts['rest'][1]), ('h', pts['chin'][1])): [s.rest.__setitem__(IX[f'a{x}{k}{q}'], o[i]) for i, q in enumerate('xyz')]
            [s.rest.__setitem__(IX[f'p{x}{q}'], (0, -.2, -1)[i]) for i, q in enumerate('xyz')]
        s.y = s.rest.copy(); s.yd = np.zeros(len(C)); s.s1 = s.rest.copy(); s.s2 = s.rest.copy(); s.T = 0.; s.breath = breath or D['breath']; s.lv = []; s.over = None; s.vis = {}; s.talk = 0.; s.level = None; s.base = None; s.set_base(base)
    def _start(s, name, k=1.): d = BY[lookup(name, s.num)]; q = dict(tr=Track(d, s.pts, k), t=0., w=0., on=True, name=d['name']); s.lv.append(q); return q
    def set_base(s, name, k=1.):
        d = BY[lookup(name, s.num)]
        if s.base: s.base['on'] = False
        s.seq = (d, 0, k) if 'steps' in d else None; s.base = s._start(d['steps'][0][0] if s.seq else name, k); s.seqt = 0.
    def play(s, name, k=1.):
        if s.over: s.over['on'] = False
        s.over = s._start(name, k)
    def step(s):
        dt = DT; s.T += dt
        if s.seq:
            s.seqt += dt; d, i, k = s.seq
            if s.seqt >= d['steps'][i][1]-1e-9: i = (i+1) % len(d['steps']); s.seqt = 0.; s.seq = (d, i, k); s.base['on'] = False; s.base = s._start(d['steps'][i][0], k)
        for q in s.lv: q['t'] += dt; q['w'] = min(1, q['w']+dt/FADE) if q['on'] else q['w']-dt/FADE
        s.lv = [q for q in s.lv if q['w'] > 0]
        for q in s.lv:
            if q['tr'].loop and q['t'] >= q['tr'].L-1e-9: q['t'] -= q['tr'].L
        o = s.over
        if o and o['t'] >= o['tr'].L-1e-9: o['on'] = False; s.over = None
        X = s.rest.copy(); add = np.zeros(len(X)); want = {}
        for q in (s.base, s.over):
            if not q: continue
            for i in q['tr'].c:
                v = q['tr'].at(i, q['t'])
                if v is not None: X[i] = v
            for nm, a, b in q['tr'].d.get('props', []): want[nm] = want.get(nm, False) or (a <= q['t'] and (b is None or q['t'] < b))
        for q in s.lv: w = q['w']; w = w*w*(3-2*w); a = np.zeros(len(X)); q['tr'].extra(q['t'], a); add += a*w
        for c, amp, ph in BREATH: add[IX[c]] += amp*math.sin(2*math.pi*s.breath*s.T+ph)
        # voice on top of whatever the face is doing
        sp = next((q for q in (s.over, s.base) if q and q['tr'].d.get('speech')), None); lvl = s.level; on = lvl is not None or sp is not None; t = sp['t'] if sp else s.T; TR = D['speech']; m, a = TR['track'][int(t/TR['slot']+1e-6) % len(TR['track'])]
        if lvl is not None: a = lvl*(.55+.45*a)
        s.talk += ((1. if on else 0.)-s.talk)*min(1, dt*12)
        if s.talk > .001:
            for c in MOUTHS: i = IX[c]; X[i] = X[i]*(1-s.talk*(.65 if c == 'm_grin' else 1))+s.talk*(a if c == 'm_'+m else 0)
            v = s.talk*(1 if lvl is None else min(1, lvl*1.6)); add[IX['h_pitch']] += 2.2*v*math.sin(2*math.pi*13/7.8*t); add[IX['b_sq']] += .008*v*math.sin(2*math.pi*13/7.8*t+1); br = .22*v*math.sin(2*math.pi*5/7.8*t); add[IX['brLz']] += br; add[IX['brRz']] += br
        k = min(1, dt/SMOOTH); s.s1 += (X-s.s1)*k; o2 = s.s2.copy(); s.s2 += (s.s1-s.s2)*k; xd = (s.s2-o2)/dt
        s.y += dt*s.yd; s.yd += dt*(s.s2+s.K[:, 2]*xd-s.y-s.K[:, 0]*s.yd)/s.K[:, 1]; s.out = s.y+add
        for nm in set(want)|set(s.vis):
            v = s.vis.setdefault(nm, [0., 0., 0.]); g = 1. if want.get(nm) else 0.; f, z = (3.0, .5) if g else (4.5, 1.); v[0] += dt*v[1]; v[1] += dt*(g-v[0]-z/(math.pi*f)*v[1])*(2*math.pi*f)**2
            v[2] = v[2]+dt if (g or v[0] > .02) else 0.
    def props(s): return {k: (max(0., v[0]), v[2]) for k, v in s.vis.items() if v[0] > .004 and k not in SKIP.get(s.num, ())}

def record(pts, num, name, fps=24, tail=.7, k=1.):
    """Channel arrays per frame for one clip. Loops are recorded on a settled lap; one-shots start and end in neutral idle."""
    name = lookup(name, num); d = BY[name]; sub = round(240/fps); L = d['length']; frames = []
    if d['loop']:
        hz = max(1, round(.3*L))/L; p = Player(pts, num, name, hz); p.set_base(name, k) if k != 1 else None; warm = round(L*240); [p.step() for _ in range(warm if L >= 6 else 2*warm if L >= 3 else 4*warm)]; n = round(L*fps)
    else:
        n = round((L+tail)*fps); BY['_still'] = dict(name='_still', length=8, loop=True, group='', keys={}); p = Player(pts, num, '_still', max(1, round(.3*n/fps))/(n/fps)); [p.step() for _ in range(2*n*sub)]; p.play(name, k)
    for i in range(n):
        frames.append((p.out.copy(), p.props())); [p.step() for _ in range(sub)]
    A = np.array([f[0] for f in frames]); return {**{c: A[:, i] for c, i in IX.items()}, 't': np.arange(n)/fps}, [f[1] for f in frames]

# ---------------------------------------------------------------- prop motion
def back(x, c=2.2): x = min(1, max(0, x)); return 1+(c+1)*(x-1)**3+c*(x-1)**2
def node_pose(nd, tau, vis, get, pt, eyex, fit):
    """-> location, euler degrees, scale(3) of a node in its anchor's space. vis scales the first node of a chain only."""
    top = nd.get('up') is None; at = nd['at']; P = [at[0]+(0 if nd.get('centre') else pt[0]), at[1]+pt[1], at[2]+pt[2]]; R = list(nd.get('rot', (0, 0, 0))); s = nd.get('scl', 1.); q = dict(x=0., y=0., z=0., rx=0., ry=0., rz=0., s=0.); sx = 1.
    tt = tau
    if nd.get('tick'): u = tau*1.5; f = u-math.floor(u); tt = (math.floor(u)+min(1, f*2.2)**2*(3-2*min(1, f*2.2)))/1.5   # a ticking, not constant, turn
    for g, a, hz, ph in nd.get('osc', []): q[g] += a*math.sin(2*math.pi*hz*tau+ph)
    for g, c, k in nd.get('chan', []): q[g] += get(c)*(eyex if k == 'eyex' else k)
    if 'spin' in nd: R = [R[i]+360*nd['spin'][i]*tt for i in range(3)]
    if 'orbit' in nd: a, b, hz, ph, lift, *front = nd['orbit']; w = -2*math.pi*(hz*tau+ph); P[0] += a*math.cos(w); P[1] += -b*math.sin(w)*(1 if not front or front[0] == 0 else .3); P[2] += lift*math.sin(w)*(-1 if not front or front[0] == 0 else 0)+(front[0]*math.sin(w) if front else 0)
    if 'flow' in nd:
        f = nd['flow']; u = (tau/f['per']+f['ph']) % 1; e = u if 'arc' not in f else 1-(1-u)**2; P = [P[i]+f['to'][i]*e for i in range(3)]; P[0] += f['sway'][0]*math.sin(2*math.pi*f['sway'][1]*u)
        if 'arc' in f: P[2] += f['arc']*4*u*(1-u)*(1 if u < .5 else 1)-1.6*max(0, u-.5)
        s *= (f['grow'][0]+(f['grow'][1]-f['grow'][0])*u)*min(1, u*7)*min(1, (1-u)*5)
    if 'keys' in nd:
        K = nd['keys']; u = (tau+K.get('ph', 0)) % K['per']; v = 0.
        for (a, x), (b, y) in zip(K['s'], K['s'][1:]):
            if a <= u <= b: v = x+(y-x)*(u-a)/max(b-a, 1e-6)
        if K.get('axis') == 'x': sx = max(v, .001)
        else: s *= v
    if top: s *= vis
    if 'pop' in nd: s *= back((tau-nd['pop'])/.32)
    s = max(1e-4, s*(1+q['s'])); S = [s*sx*nd.get('len', 1.), s, s]
    if nd['pt'] == 'headc': S = [s*(fit[0]+.1), s, s*(fit[2]+.14)]
    if sx <= .0011: S = [1e-4]*3
    return [P[0]+q['x'], P[1]+q['y'], P[2]+q['z']], [R[0]+q['rx'], R[1]+q['ry'], R[2]+q['rz']], S
