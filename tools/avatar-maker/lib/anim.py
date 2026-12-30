"""Performance library. Beats write (time, value) targets per channel; every channel then runs through a
second-order spring, which gives anticipation, overshoot and overlap. The timeline is solved twice round
so frame 240 equals frame 0. Angles in degrees. Side R is screen right, L is screen left."""
import math, numpy as np, random
FPS, N, SUB = 24, 240, 10
MOUTHS = ['open', 'O', 'wide', 'grin', 'flat', 'side', 'oo', 'tiny']
DEF = {'b_sq': 1, 'h_sq': 1, 'wide': 1}
#          frequency, damping, anticipation
FILT = [('b_', (2.3, .5, -.6)), ('h_', (2.7, .55, -.5)), ('e', (4.2, .3, .2)), ('g', (8, 1, 0)), ('lid', (13, .95, 0)), ('hap', (9, .8, 0)), ('wide', (6, .55, -.3)),
        ('br', (5.5, .6, 0)), ('ch', (3.6, .33, 0)), ('m_', (10, .85, 0)), ('a', (2.9, .62, -.25)), ('p', (3.2, .8, 0)), ('f', (3, .4, 0)), ('x', (4, .7, 0))]

class Perf:
    def __init__(s, spec): s.k = {}; s.add = []; s.spec = spec; s.rng = random.Random(spec['num'])
    def key(s, t, **kw):
        for c, v in kw.items(): s.k.setdefault(c, []).append((t, v))
    def both(s, t, **kw):
        for c, v in kw.items(): s.key(t, **{c+'L': v, c+'R': v})
    def mouth(s, t, **kw): s.key(t, **{'m_'+m: kw.get(m, 0) for m in MOUTHS})
    def arm(s, t, side, body=None, head=None, palm=None):
        """body: (out, y, z) in rest world space following the body; head: same but relative to head centre."""
        d = {}
        both = body is not None and head is not None
        if body is not None: d.update({f'a{side}x': body[0], f'a{side}y': body[1], f'a{side}z': body[2], f'a{side}w': 0})
        if head is not None: d.update({f'a{side}hx': head[0], f'a{side}hy': head[1], f'a{side}hz': head[2], f'a{side}w': 1})
        if both: d[f'a{side}w'] = 0
        if palm is not None: d.update({f'p{side}x': palm[0], f'p{side}y': palm[1], f'p{side}z': palm[2]})
        s.key(t, **d)
    def wave(s, ch, t0, t1, amp, hz, ph=0, fade=.25):
        """Eased oscillation layered on after the springs."""
        def fn(t):
            e = np.clip((t-t0)/fade, 0, 1)*np.clip((t1-t)/fade, 0, 1); e = e*e*(3-2*e); return amp*e*np.sin(2*math.pi*hz*(t-t0)+ph)
        s.add.append((ch, fn))
    def bump(s, ch, t0, amp, up=.08, down=.2):
        def fn(t):
            a = np.clip((t-t0)/up, 0, 1); b = np.clip((t0+up+down-t)/down, 0, 1); e = np.minimum(a, b); return amp*e*e*(3-2*e)
        s.add.append((ch, fn))
    def blink(s, t, hold=0):
        s.add.append(('blink', lambda T: np.interp(T, [t, t+.08, t+.14, t+.3+hold], [0, 1, 1, 0], 0, 0)))
        for x in 'LR': s.bump('br'+x+'z', t, -.12, .08, .2)
    def solve(s):
        chans = sorted(set(s.k) | set(c for c, _ in s.add)); M = N*SUB; dt = 1/(FPS*SUB); tt = np.arange(M)*dt; X = np.zeros((len(chans), M)); par = np.zeros((len(chans), 3))
        for i, c in enumerate(chans):
            ks = sorted(s.k.get(c, []), key=lambda k: k[0]); v = np.full(M, float(DEF.get(c, 0)))
            if ks:
                v[:] = ks[-1][1]
                for t, val in ks: v[int(round(t/dt)):] = val
            r = int(.09/dt); ker = np.hanning(r+2)[1:-1]; ker /= ker.sum(); v = np.convolve(np.concatenate([v[-r:], v, v[:r]]), ker, 'same')[r:-r]   # soften steps
            X[i] = v; f, z, a = next(p for q, p in FILT if c.startswith(q)) if any(c.startswith(q) for q, _ in FILT) else (4, .8, 0)
            f *= s.spec.get('tempo', 1) if c[0] in 'bha' and not c.startswith('br') else 1
            par[i] = z/(math.pi*f), 1/(2*math.pi*f)**2, a*z/(2*math.pi*f)
        y = X[:, 0].copy(); yd = np.zeros(len(chans)); out = np.zeros((len(chans), N))
        for lap in range(2):
            for j in range(M):
                if lap and j % SUB == 0: out[:, j//SUB] = y
                xd = (X[:, j]-X[:, j-1])/dt; y = y+dt*yd; yd = yd+dt*(X[:, j]+par[:, 2]*xd-y-par[:, 0]*yd)/par[:, 1]
        t = np.arange(N)/FPS; R = {c: out[i] for i, c in enumerate(chans)}
        for c, fn in s.add: R[c] = R[c]+fn(t)
        R['t'] = t; return R

# ------------------------------------------------------------ shared beats
def base(p):
    """Neutral pose at the top of every section that needs one, breathing, ear overlap."""
    r = p.spec['rest']; e = p.spec.get('energy', 1)
    for t in (0,):
        p.key(t, b_pitch=0, b_yaw=0, b_tilt=0, b_sq=1, b_z=0, b_x=0, h_pitch=0, h_yaw=0, h_tilt=r.get('tilt', 0), h_fwd=0, h_sq=1, gx=0, gy=0, wide=1, ch=.25, hap=0, lid=r.get('lid', 0), eL=0, eR=0, brLz=0, brRz=0, brLa=0, brRa=0, fL=0, fR=0)
        for s in 'LR': p.arm(t, s, body=r['paw'], head=p.spec['pt']['chin'], palm=(0, -.2, -1))
        p.mouth(t)
    p.wave('b_sq', -1, 11, .012, .3); p.wave('h_pitch', -1, 11, .8, .3, -1); p.wave('eL', -1, 11, 1.5, .3, -1.6); p.wave('eR', -1, 11, 1.5, .3, -1.6)

def idle(p, kind=0):
    p.blink(.42)
    if kind % 2 == 0:
        p.key(.75, gx=.8, gy=.15); p.key(.85, h_yaw=9, h_tilt=3); p.key(1.35, gx=-.55, gy=0); p.key(1.42, h_yaw=-5, h_tilt=-2); p.key(1.8, gx=0, h_yaw=0, h_tilt=0)
        p.key(1.0, eL=-26); p.key(1.1, eL=8); p.key(1.2, eL=-14); p.key(1.3, eL=0)
    else:
        p.key(.7, gx=-.8, gy=.3); p.key(.8, h_yaw=-10, h_tilt=-4); p.key(1.45, gx=.4, gy=-.1); p.key(1.5, h_yaw=4, h_tilt=2); p.key(1.85, gx=0, gy=0, h_yaw=0, h_tilt=0)
        p.key(.95, eR=-26); p.key(1.05, eR=8); p.key(1.15, eR=-14); p.key(1.25, eR=0)
    p.key(.8, fL=10); p.key(1.05, fL=-4); p.key(1.3, fL=0)

def listen(p, side=1, cup=None):
    p.key(1.98, b_sq=.95, h_pitch=5); p.key(2.12, b_pitch=11, h_pitch=-4, h_fwd=.12, h_tilt=9*side, h_yaw=5*side, b_sq=1.03, b_tilt=2*side, wide=1.14, eL=22, eR=22, brLz=.55, brRz=.55, ch=.35, gx=0, gy=0)
    p.mouth(2.15, tiny=.6); p.blink(2.75); p.key(2.9, h_pitch=3); p.key(3.08, h_pitch=-4); p.key(3.15, h_pitch=3); p.key(3.32, h_pitch=-3)
    p.key(3.0, h_tilt=6*side); p.mouth(3.0, grin=.25); p.mouth(3.45, tiny=.4)
    if cup:  # paw behind an ear
        s = 'R' if side > 0 else 'L'; p.arm(2.1, s, head=p.spec['pt']['ear'], palm=(-.6, -.8, 0)); p.key(2.3, **{'e'+s: 32}); p.arm(3.7, s, body=p.spec['rest']['paw'], palm=(0, -.2, -1))
    p.blink(3.72)

def wind(p, side=1):
    """Anticipation dip before the thinking pose, and release of the listening pose."""
    p.key(3.82, b_sq=.93, b_pitch=3, h_pitch=9, h_fwd=0, h_tilt=-6*side, h_yaw=0, eL=-8, eR=-8, wide=1, brLz=0, brRz=0)

def ponder(p, side=1, paw='R', tilt=15, look=1, brow=1, tap=True, up=8):
    """Classic paw-to-chin pose. side is the way the head tips; look is the first glance direction."""
    wind(p, side)
    p.key(4.05, b_sq=1.03, b_tilt=-5*side, b_pitch=-2, h_tilt=tilt*side, h_pitch=-up, h_yaw=8*look, eL=8, eR=-6, wide=1.04, ch=.15)
    hi, lo = ('L', 'R') if paw == 'R' else ('R', 'L')
    p.key(4.1, **{f'br{hi}z': 1.0*brow, f'br{lo}z': -.25*brow, f'br{hi}a': 10, f'br{lo}a': -16})
    p.arm(4.0, paw, head=p.spec['pt']['chin'], palm=(-.5, .5, .7)); p.mouth(4.1, side=1)
    p.key(4.15, gx=.85*look, gy=.9); p.blink(4.95); p.key(5.05, gx=-.8*look, gy=.85); p.key(5.1, h_yaw=-7*look, h_tilt=tilt*side*.8)
    p.key(5.75, gx=.1, gy=1); p.key(6.15, gx=.8*look, gy=.6, h_yaw=6*look, h_tilt=tilt*side*1.1); p.blink(6.1); p.mouth(5.4, flat=.6, side=.3); p.mouth(6.1, side=1)
    if tap: p.wave(f'a{paw}hz', 4.7, 6.6, -.05, 2.0)

def aha(p, t=6.72):
    p.key(t, b_sq=.95, h_tilt=0, h_pitch=6, h_yaw=0, b_tilt=0, gx=0, gy=0, brLz=.2, brRz=.2, brLa=0, brRa=0, eL=-6, eR=-6); p.mouth(t, tiny=.8); p.blink(t+.02)

SPEECH = [[('open', .9), ('wide', .6), ('O', 1), ('flat', .8), ('open', .6), ('oo', 1), ('wide', .9), ('grin', .5), ('open', 1), ('flat', .7), ('O', .7), ('wide', .5), ('open', .8), ('oo', .8), ('grin', .7)],
          [('O', .9), ('open', .7), ('flat', .8), ('wide', .9), ('open', 1), ('grin', .45), ('oo', 1), ('open', .75), ('wide', .7), ('flat', .9), ('O', 1), ('open', .55), ('wide', 1), ('tiny', .6), ('grin', .7)],
          [('wide', .7), ('oo', .9), ('open', 1), ('flat', .7), ('grin', .5), ('O', .8), ('open', .8), ('wide', .6), ('oo', .7), ('flat', .9), ('open', 1), ('O', .6), ('wide', .9), ('open', .5), ('grin', .7)]]

def talk(p, style='explain', paw='R', seed=0):
    r = p.spec['rest']['paw']; g = p.spec['pt']['gest']; o = 'L' if paw == 'R' else 'R'; d = 1 if paw == 'R' else -1
    p.key(6.95, b_sq=1.02, b_pitch=4, h_pitch=-3, eL=10, eR=10, wide=1.05, brLz=.4, brRz=.4, brLa=0, brRa=0, ch=.45, lid=0, hap=0, gx=0, gy=0)
    t = 7.0
    for i, (m, w) in enumerate(SPEECH[seed % 3]):
        p.mouth(t, **{m: w}); t += [.13, .11, .15, .1, .12, .14][(i+seed) % 6]
    for i, t in enumerate((7.15, 7.6, 8.05, 8.45)):
        a = 1 if i % 2 == 0 else -1; p.key(t, h_pitch=8, h_yaw=5*a*d, h_tilt=5*a, b_tilt=2*a); p.key(t+.18, h_pitch=-3)
        p.key(t, brLz=.7 if i != 2 else 0, brRz=.7 if i != 1 else 0); p.key(t+.02, b_sq=.985); p.key(t+.2, b_sq=1.02)
    p.blink(7.52); p.blink(8.38)
    up = (g[0], g[1], g[2]+.12); dn = (g[0]*.92, g[1], g[2]-.16)
    if style == 'explain':
        p.arm(7.0, o, body=r, palm=(0, -.2, -1))
        for i, t in enumerate((7.02, 7.45, 7.9, 8.3)): p.arm(t, paw, body=up if i % 2 == 0 else dn, palm=(-.2, -1, .5))
    elif style == 'open':
        for i, t in enumerate((7.02, 7.5, 7.95, 8.35)):
            for x in 'LR': p.arm(t+(.04 if x == o else 0), x, body=up if i % 2 == 0 else dn, palm=(0, -1, .6))
    elif style == 'alt':
        for i, t in enumerate((7.02, 7.42, 7.82, 8.22)):
            a, b = (paw, o) if i % 2 == 0 else (o, paw); p.arm(t, a, body=up, palm=(0, -1, .5)); p.arm(t+.03, b, body=(g[0]*.8, g[1], g[2]-.3), palm=(0, -.6, .3))
    elif style == 'heart':
        for i, t in enumerate((7.02, 7.5, 7.95, 8.35)):
            p.arm(t, paw, body=(.1, p.spec['pt']['chest'][1], p.spec['pt']['chest'][2]) if i % 2 == 0 else up, palm=(-.2, 1, 0) if i % 2 == 0 else (0, -1, .5)); p.arm(t, o, body=r, palm=(0, -.2, -1))

def delight(p, style='cheer', side=1):
    r = p.spec['rest']['paw']; g = p.spec['pt']['gest']
    p.key(8.78, b_sq=.88, b_pitch=5, h_pitch=8, h_yaw=0, h_tilt=0, b_tilt=0, eL=-14, eR=-14, wide=1.05, h_sq=.95); p.mouth(8.78, tiny=.8)
    p.key(8.97, b_sq=1.1 if style != 'hug' else 1.04, h_sq=1.05, b_pitch=-3, h_pitch=-8, hap=1, ch=1, eL=24, eR=24, brLz=1, brRz=1, fL=22, fR=22, b_z=.2 if style != 'hug' else .05); p.mouth(8.97, grin=1)
    if style == 'cheer':
        for x in 'LR': p.arm(8.95, x, body=p.spec['pt']['up'], palm=(0, -1, 0))
        p.key(9.15, b_z=0, h_tilt=8*side); p.key(9.35, h_tilt=-8*side)
    elif style == 'hug':
        for x in 'LR': p.arm(8.95, x, head=p.spec['pt']['cheek'], palm=(-.8, .6, 0))
        p.key(8.97, h_tilt=10*side); p.key(9.2, h_tilt=-10*side, b_tilt=-3*side); p.key(9.42, h_tilt=8*side, b_tilt=3*side)
    elif style == 'clap':
        c = p.spec['pt']['chest']
        for i, t in enumerate((8.95, 9.08, 9.21, 9.34, 9.46)):
            for x in 'LR': p.arm(t, x, body=(.13 if i % 2 else .5, c[1]-.1, c[2]+.1), palm=(-1, -.2, 0))
        p.key(9.15, b_z=0); p.key(9.3, b_z=.08); p.key(9.42, b_z=0)
    elif style == 'wiggle':
        for i, t in enumerate((8.97, 9.12, 9.27, 9.42)):
            a = side if i % 2 == 0 else -side; p.key(t, b_tilt=7*a, h_tilt=-9*a, b_z=.1 if i % 2 == 0 else 0)
            p.arm(t, 'R', body=(g[0], g[1], g[2]+.2*a), palm=(0, -1, 0)); p.arm(t, 'L', body=(g[0], g[1], g[2]-.2*a), palm=(0, -1, 0))
    p.key(9.5, b_sq=1, h_sq=1, b_pitch=0, h_pitch=0, h_tilt=p.spec['rest'].get('tilt', 0), b_tilt=0, b_z=0, h_yaw=0, eL=0, eR=0, brLz=0, brRz=0, wide=1, fL=0, fR=0)
    for x in 'LR': p.arm(9.5, x, body=r, palm=(0, -.2, -1))
    p.key(9.62, hap=0, ch=.25, lid=p.spec['rest'].get('lid', 0)); p.mouth(9.62)
