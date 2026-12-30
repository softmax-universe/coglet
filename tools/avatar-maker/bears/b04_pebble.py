import numpy as np, math, mats, geo
from anim import *
from geo import sstep
import props as P
def hcol(U, C):
    m = np.zeros(len(U))
    for sg in (1, -1): x, z = U[:, 0]-sg*.41, U[:, 2]-.02; a = sg*.5; u, w = x*math.cos(a)+z*math.sin(a), -x*math.sin(a)+z*math.cos(a); m = np.maximum(m, 1-sstep(.95, 1.03, np.hypot(u/.225, w/.32)))
    m = (m*(U[:, 1] < 0))[:, None]; return C['light']*(1-m)+C['dark']*m
def bcol(U, C): m = sstep(.24, .27, U[:, 2]+.12*np.abs(U[:, 0])-.02)[:, None]; return C['light']*(1-m)+C['dark']*m
SPEC = dict(num=4, name='Pebble', personality='A handmade tinkerer panda: curious, careful and quietly funny.', material='Hand-rolled modelling clay with dents and thumb marks',
    thinking='Arms folded in thought as clay gears turn beside his head', live='Surface dents bake to one normal map. Gears are three rigid props.',
    kind='clay', bg='#f3c866', col=dict(main='#f7ead6', light='#f7ead6', dark='#45577d', inner='#e58d74', pad='#e58d74', ear='#45577d', arm='#45577d', foot='#45577d', muzzle='#fffdf8'), head_col=hcol, body_col=bcol,
    head=dict(r=(1.05, .9, .86), p=2.45, cheek=.08, cheekz=.4), body=dict(r=(.8, .68, .76), pear=.16, p=2.4),
    ear=dict(a=45, r=(.29, .19, .28), rise=.45, splay=36, dish=.55), muzzle=dict(c=(0, -.76, -.27), r=(.38, .29, .265)), mouth=dict(w=.68, cz=-.38, sm=.3, lobe=.0, th=.065, philr=.018), nose=dict(z=.09, r=(.12, .08, .075), col='#2c3350', rough=.45, coat=.1),
    eye=dict(x=.4, z=.07, r=(.135, .09, .15), sink=.02, iris='#6a3b1e', ri=1.02, rp=.74, slide=.12, roll=.42, lid='#45577d', lash='#fff3dc', glints=((-.3, .36, .2), (.28, -.3, .1))), brow=dict(w=.12, h=.04, gap=.2, col='#45577d', out=.0), blush=dict(x=.72, z=-.3, r=.14, col='#f0947c', out=.015),
    arm=dict(len=.92, r=.215, paw=.24), foot=dict(c=(.52, -.6, .28), r=(.29, .28, .31), p=2.4), mouthcol='#7a2f35')
def extras(b):
    ms = [mats.pbr('G'+c, c, rough=.55, sss=.2, ssss=.05  ) for c in ('#e2674f', '#4fa39a', '#fff3dc')]; z = b.S['top']; G = []
    for i, (T, r, x, dz) in enumerate(((9, .4, .72, .28), (7, .31, 1.33, .02), (6, .22, .2, .52))):
        k = P.null(b, f'Gear{i}'); P.slab('GearBody', geo.gear(T, r, .24), .17, ms[i % 3 if i < 2 else 2], k, bevel=.04); P.ball('Hub', (r*.36, .13, r*.36), ms[2] if i < 2 else ms[0], k); G.append((k, T, x, dz))
    def go(f, t, g):
        a = max(0, t-4.1)*1.5; a += .18*math.sin(max(0, t-4.1)*2*math.pi*1.5)*(t > 4.1)*(t < 6.8)   # a ticking, not constant, turn
        for i, (k, T, x, dz) in enumerate(G): P.key(k, f, (x, -.25, z+dz), (0, [a, -a*9/7+.24, -a*9/6+.3][i], -.12), P.pop(t, 4.05+i*.13, 6.75+i*.05))
    P.tick(b, go)
SPEC['extras'] = extras; SPEC['headroom'] = .95; SPEC['minw'] = 3.9
def perform(p):
    idle(p, 1); listen(p, 1); ponder(p, -1, 'L', 13, 1); c = p.spec['pt']['chest']; p.arm(4.0, 'R', body=(-.3, c[1]+.02, c[2]-.18), palm=(-.2, 1, 0)); p.arm(6.7, 'R', body=p.spec['rest']['paw'], palm=(0, -.2, -1))
    p.key(5.4, h_pitch=2); p.key(5.7, h_pitch=-6); aha(p); talk(p, 'alt', 'R', 1); delight(p, 'wiggle', 1)
