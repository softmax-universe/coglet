import numpy as np, math, mats, geo
from anim import *
import props as P
SPEC = dict(num=2, name='Mochi', personality='A squishy little daydreamer who melts when happy and puddles when puzzled.', material='Powder-soft strawberry mochi with subsurface glow, sakura leaf',
    thinking='Puddles down with cheeks in both paws while three mini mochi orbit his head', live='Subsurface can become a warm wrap-light ramp; squash is already plain bone scale. Easiest of the ten to run live.',
    kind='mochi', bg='#bfe0b4', col=dict(main='#f8b9c6', light='#fff1ec', inner='#f58fa6', pad='#f58fa6', belly='#fff1ec', muzzle='#ffe3e2'), tempo=.85,
    head=dict(r=(1.16, .94, .8), p=2.35, cheek=.1, cheekz=.4, taper=.12, sit=.74), body=dict(r=(.9, .74, .66), pear=.12, p=2.4, patch=(.62, .74, -.15)),
    ear=dict(a=47, r=(.25, .16, .24), rise=.35, splay=30, dish=.4), muzzle=dict(c=(0, -.875, -.22), r=(.31, .22, .215)), mouth=dict(w=.62, cz=-.45, sm=.5, lobe=.1, th=.06, phil=False), nose=dict(z=.12, r=(.085, .055, .055), col='#8a3f4d', rough=.35),
    visemes=dict(open=dict(w=.6, lo=.66), O=dict(w=.42, up=.2, lo=.45), wide=dict(w=.85, lo=.35), grin=dict(w=.95, lo=.62), oo=dict(w=.28, up=.14, lo=.2), tiny=dict(w=.3, up=.05, lo=.14), side=dict(w=.42, x=.28), flat=dict(w=.6)),
    eye=dict(x=.5, z=-.06, r=(.105, .07, .135), sink=-.05, iris='#4a1f2a', slide=.55, lash='#5e2233', flat=.85, lasht=.15), brow=dict(w=.085, h=.026, gap=.13, col='#d2748b', out=.0, ang=4), blush=dict(x=.74, z=-.24, r=.17, col='#f77f98', out=.02),
    arm=dict(len=.8, r=.2, paw=.215, sz=.42), foot=dict(c=(.5, -.62, .22), r=(.25, .24, .24), p=2.2), mouthcol='#8c2a46', tongue_s=.8, light=.92)
def extras(b):
    g = mats.pbr('Leaf', '#6fa35a', rough=.55); a = np.linspace(0, 1, 26); w = .19*np.sin(math.pi*a**.8); o = np.concatenate([np.stack([a*.52, w], 1), np.stack([a*.52, -w], 1)[::-1][1:-1]])
    p, n = b.hsurf.out((.12, -.2, 1)); k = P.null(b, 'leaf', b.H, p+np.array([-.02, 0, .0])); V, F = geo.extrude(o[::-1], .03, .012, 3)
    for sg, rz, sc in ((1, .3, 1), (-1, 2.75, .8)):
        W = V.copy()*sc; W[:, 1], W[:, 2] = -W[:, 2].copy(), W[:, 1].copy()+.5*W[:, 0]*(1.0-W[:, 0]*1.7); ob = geo.make('Leaf', W, F, g, parent=k); ob.rotation_euler = (.75, 0, rz)
    cs = [mats.pbr('M'+c, c, rough=.5, sss=.6, sssr=(1, .5, .4), ssss=.1) for c in ('#ffffff', '#ff9db2', '#8cbf6a')]; ds = [P.ball(f'Mini{i}', (.19, .19, .16), cs[i]) for i in range(3)]; hc = b.S['hc']
    def go(f, t, g):
        for i, d in enumerate(ds):
            s = P.pop(t, 4.1+i*.12, 6.75+i*.05); a = -(t-4)*2*math.pi*.52+i*2*math.pi/3; r = 1.5; q = 1+.12*math.sin(t*9+i*2)
            P.key(d, f, (r*math.cos(a), -.05-r*.8*math.sin(a)*1.0, hc[2]+.62-.3*math.sin(a)*-1*-.6+.07*math.sin(t*7+i)-.12), None, (s/q**.5, s/q**.5, s*q))
        P.key(k, f, None, (math.radians(-g('h_pitch')*.4+g('eL')*.5), math.radians(g('eR')*.4), 0))
    P.tick(b, go)
SPEC['extras'] = extras; SPEC['headroom'] = .55; SPEC['minw'] = 3.5
def perform(p):
    idle(p, 1); listen(p, -1); wind(p, -1); c = p.spec['pt']['cheek']
    p.key(4.05, b_sq=.8, b_pitch=6, h_sq=.9, h_tilt=-11, h_pitch=-3, eL=-14, eR=-14, wide=1.08, ch=.9, brLz=.9, brRz=.3, brLa=-14, brRa=-14); p.mouth(4.1, tiny=.9)
    for s in 'LR': p.arm(4.0, s, head=(c[0]*1.0, c[1], c[2]-.12), palm=(-.6, .7, .4))
    p.key(4.15, gx=-.8, gy=.8); p.key(4.95, gx=.8, gy=.8); p.key(5.0, h_tilt=11, h_yaw=6); p.key(5.8, gx=-.6, gy=.9); p.key(5.85, h_tilt=-9, h_yaw=-6); p.blink(4.9); p.blink(5.78); p.mouth(5.0, side=.9); p.mouth(5.8, tiny=.8)
    p.wave('b_sq', 4.5, 6.7, .025, 1.1); aha(p); p.key(6.72, h_sq=1); talk(p, 'open', 'L', 1); delight(p, 'hug', -1)
