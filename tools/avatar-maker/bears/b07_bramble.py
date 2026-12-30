import numpy as np, math, mats, geo
from anim import *
import props as P
def hw(D): z = D[:, 2]; f = 1-.2*np.clip(z+.1, 0, 1); D[:, 0] *= f; D[:, 1] *= f; return D
def ew(V): V[:, 0] *= 1-.22*np.clip(V[:, 2], -1, 1); return V
SPEC = dict(num=7, name='Bramble', personality='A nosy little detective who loves a mystery.', material='Hand-stitched wool felt with fuzz, cream seams and a leaf sprout',
    thinking='Hunts for the answer through a magnifying glass that makes one eye enormous', live='Drop the fuzz fibres and keep the felt normal map. The big eye is a bone scale, not real refraction.',
    kind='felt', fglow=.08, bg='#f5dc9a', col=dict(main='#bd5585', light='#fff0e2', inner='#f3a7a8', pad='#f3a7a8', belly='#e58fa5', muzzle='#fff0e2'), fur=dict(n=42000, len=.045, rad=.0028, bend=1.6, tone=.08, gain=1.35), muzzle_fur=.8,
    head=dict(r=(1.02, .88, .92), p=2.15, cheek=.12, cheekz=.45, sit=.8, warp=hw), body=dict(r=(.7, .62, .82), pear=.3),
    ear=dict(a=40, r=(.34, .15, .35), rise=.55, splay=30, fur=1, swing=1.1, dish=.6), muzzle=dict(c=(0, -.73, -.32), r=(.36, .3, .27)), mouth=dict(w=.5, cz=-.4, sm=.2, lobe=.08, th=.042), nose=dict(z=.12, r=(.12, .085, .08), col='#4b2140', rough=.8, coat=0),
    eye=dict(x=.36, z=.02, r=(.13, .095, .15), out=.015, sink=.0, iris='#46203c', slide=.38, lash='#35122c', lid='#a5406f'), brow=dict(w=.12, h=.034, gap=.12, col='#6d2850', out=.03), blush=dict(x=.62, z=-.26, r=.13, col='#ec7f8f', out=.02),
    arm=dict(len=.98, r=.185, paw=.225), foot=dict(c=(.46, -.6, .28), r=(.26, .28, .31)), mouthcol='#5e2440')
def extras(b):
    th = mats.pbr('Thread', '#fff0dc', rough=.7)
    def stitches(surf, par, ps, out=.02):
        for x, z, a in ps: p, n = surf.front(x, z); d = np.array([math.cos(a), 0, math.sin(a)])*.045; P.tube('Stitch', [surf.front(x-d[0], z-d[2])[0]+n*out, p+n*(out+.012), surf.front(x+d[0], z+d[2])[0]+n*out], .012, th, par, n=8)
    r = b.S['head']['r']; stitches(b.hsurf, b.H, [(0, .24+i*.1, .5 if i % 2 else -.5) for i in range(6)]); stitches(b.bsurf, b.B, [(0, .42-i*.115, 0) for i in range(8)])
    g = mats.pbr('Sprout', '#6d9a4c', rough=.9, sheen=.4); p, _ = b.hsurf.out((0, -.05, 1)); k = P.null(b, 'sprout', b.H, p-np.array([0, 0, .03])); P.tube('Stem', [(0, 0, 0), (.01, 0, .12), (.0, 0, .22)], .026, g, k); LV = []
    a = np.linspace(0, 1, 24); w = .105*np.sin(math.pi*a**.75); o = np.concatenate([np.stack([a*.34, w], 1), np.stack([a*.34, -w], 1)[::-1][1:-1]])[::-1]
    for sg in (1, -1):
        q = P.null(b, 'leaf', k, (0, 0, .2)); V, F = geo.extrude(o, .045, .02, 3); W = V.copy(); W[:, 2] = V[:, 2]+.35*V[:, 0]; W[:, 1] = V[:, 1]-V[:, 0]*.15; W[:, 0] = V[:, 0]*sg; geo.make('Leaf', W, F if sg > 0 else [tuple(f)[::-1] for f in F], g, parent=q); LV.append((q, sg))
    fr = mats.pbr('Brass', '#e9a83a', rough=.3, metal=.55); wd = mats.pbr('Handle', '#7a4a2c', rough=.45, coat=.4); e = b.S['eye']; M = P.null(b, 'Magnifier', b.H); a = np.linspace(0, 2*math.pi, 48, endpoint=False); R = .32; P.tube('Rim', np.stack([R*np.cos(a), 0*a, R*np.sin(a)], 1), .042, fr, M, closed=True, n=14); a2 = np.linspace(2.0, 2.9, 16); P.tube('LensShine', np.stack([R*.8*np.cos(a2), 0*a2-.02, R*.8*np.sin(a2)], 1), .016*np.sin(np.linspace(.2, 2.94, 16)), mats.pbr('Shine', '#ffffff', emit=1, emitc='#ffffff'), M); d = np.array([.45, 0, -.89]); P.tube('Neck', [d*(R+.02), d*(R+.12)], .035, fr, M); P.tube('Grip', [d*(R+.12), d*(R+.46)], .062, wd, M); b.S['mdir'] = d
    def go(f, t, g):
        u = g('x_look'); x = e['x']*u; s = P.pop(t, 3.98, 6.86, .3, .16); P.key(M, f, (x, -1.2, e['z']-.45*(1-P.ease(t, 4, 4.3))), (0, .1*math.sin(t*3), 0), s)
        for q, sg in LV: P.key(q, f, None, (0, math.radians(sg*(-g('eL')*.6-g('h_pitch')*.7)), 0))
    P.tick(b, go)
SPEC['extras'] = extras; SPEC['headroom'] = .8
def perform(p):
    idle(p, 0); listen(p, -1, cup=True); wind(p, 1); e = p.spec['eye']; hx, hz = .45*.68, -.89*.68
    p.key(4.0, b_pitch=8, b_sq=1.02, h_fwd=.1, h_tilt=9, h_pitch=2, h_yaw=0, eL=14, eR=-6, brLz=-.3, brRz=1, brLa=-18, ch=.2, lidL=.35); p.mouth(4.1, side=1)
    p.key(0, x_look=1, xmagR=0, xmagL=0); p.key(4.02, xmagR=.72); p.arm(3.95, 'R', head=(e['x']+hx, -1.24, e['z']+hz), palm=(-.6, .8, .3))
    p.key(4.4, gx=-.7, gy=-.2, h_yaw=-9); p.key(5.0, gx=.7, gy=.1, h_yaw=9, h_tilt=5); p.key(5.35, gx=0, gy=0)
    p.key(5.4, x_look=-1, xmagR=0, xmagL=.72, h_tilt=-9, h_yaw=0, lidL=0, lidR=.35, brLz=1, brRz=-.3, brLa=0, brRa=-18); p.arm(5.38, 'R', head=(-e['x']+hx, -1.24, e['z']+hz), palm=(-.6, .8, .3)); p.mouth(5.4, tiny=.9)
    p.key(5.75, gx=-.7, gy=.1, h_yaw=-8); p.key(6.25, gx=.6, gy=-.2, h_yaw=8); p.blink(5.33); p.key(6.7, xmagL=0, lidR=0, x_look=1, h_fwd=0); p.arm(6.72, 'R', body=p.spec['rest']['paw'], palm=(0, -.2, -1)); aha(p, 6.74); talk(p, 'alt', 'L', 0); delight(p, 'cheer', 1)
