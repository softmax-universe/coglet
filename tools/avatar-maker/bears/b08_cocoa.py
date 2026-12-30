import numpy as np, math, mats, geo
from anim import *
from geo import sstep
import props as P
def bcol(U, C): x, z = U[:, 0], U[:, 2]; a = 1-sstep(.95, 1.05, np.hypot(x/.62, (z-.34)/.42)); c = sstep(.95, 1.05, np.hypot(x/.52, (z-.56)/.42)); m = (a*c*(U[:, 1] < 0))[:, None]; return C['main']*(1-m)+C['light']*m
SPEC = dict(num=8, name='Cocoa', personality='A sleepy, comforting sun bear who makes everything feel like a rainy Sunday.', material='Curly boucle sherpa loops with a cream crescent',
    thinking='Stirs a mug of cocoa while steam puffs climb beside his head', live='Replace the curl loops with a normal map plus a bumpy silhouette mesh; steam becomes sprites.',
    kind='boucle', fglow=.05, bg='#f4c49a', col=dict(main='#80492c', light='#f6ddb6', inner='#d99a72', pad='#d99a72', muzzle='#f0cfa2'), body_col=bcol, tempo=.85, muzzle_mat='felt', fsheen=.4,
    fur=dict(n=9000, len=.075, rad=.019, tone=.07, gain=1.9, bend=.5), head=dict(r=(.98, .86, .86), p=2.05, cheek=.1, sit=.8), body=dict(r=(.86, .7, .8), pear=.16),
    ear=dict(a=56, r=(.38, .17, .36), rise=.35, splay=52, fur=1, swing=.7), muzzle=dict(c=(0, -.72, -.22), r=(.46, .32, .32)), mouth=dict(w=.42, cz=-.42, sm=.24, lobe=.0), nose=dict(z=.11, r=(.17, .09, .1), col='#2b1712', tri=.1),
    eye=dict(x=.36, z=.17, r=(.12, .09, .13), out=.05, sink=0, iris='#3a1d10', slide=.36, lid='#8a5334', lash='#1c0c07'), brow=dict(w=.13, h=.042, gap=.13, col='#e5bd8c', out=.09, ang=14), blush=dict(x=.64, z=-.14, r=.13, col='#d9785a', out=.075),
    arm=dict(len=.95, r=.225, paw=.25), foot=dict(c=(.54, -.62, .3), r=(.31, .3, .33)), rest=dict(lid=.2), mouthcol='#5a2320')
def extras(b):
    mg = mats.pbr('Mug', '#3d8fa3', rough=.25, coat=.8); co = mats.pbr('CocoaTop', '#5b2f1c', rough=.25, coat=.5); mm = mats.pbr('Marsh', '#fff6ec', rough=.7, sss=.4, ssss=.05); st = mats.pbr('Steam', '#fffaf2', rough=1, sss=.6, ssss=.15, emit=.12, emitc='#ffffff'); sp = mats.pbr('Spoon', '#f3d27c', rough=.25, metal=.7)
    c = b.S['pt']['chest']; M = P.null(b, 'MugCtl', b.B); n = 48; prof = [(.02, -.24), (.2, -.24), (.235, -.2), (.25, 0), (.255, .2), (.245, .225), (.225, .2), (.22, .12)]; V = np.array([(r*math.cos(2*math.pi*j/n), r*math.sin(2*math.pi*j/n), z) for r, z in prof for j in range(n)]); F = np.array([(i*n+j, i*n+(j+1) % n, (i+1)*n+(j+1) % n, (i+1)*n+j) for i in range(len(prof)-1) for j in range(n)]); geo.make('Mug', V, F, mg, parent=M)
    P.ball('Drink', (.225, .225, .02), co, M, (0, 0, .13)); a = np.linspace(-1.35, 1.35, 20); P.tube('MugHandle', np.stack([-.25-.13*np.cos(a), 0*a, .13*np.sin(a)], 1), .036, mg, M)
    hs = np.stack([16*np.sin(np.linspace(0, 6.283, 40, endpoint=False))**3, 13*np.cos(t := np.linspace(0, 6.283, 40, endpoint=False))-5*np.cos(2*t)-2*np.cos(3*t)-np.cos(4*t)], 1)*.0062; h = P.slab('Heart', hs[::-1], .03, mm, M, (.0, -.245, 0), .01)
    mk = [P.ball('Marsh', (.05, .05, .04), mm, M, (.08*math.cos(i*2.1), .08*math.sin(i*2.1), .155)) for i in range(3)]; S = P.null(b, 'SpoonCtl', M, (0, 0, .1)); P.tube('Spoon', [(0, 0, 0), (.16, -.03, .24), (.34, -.06, .5)], [.026, .024, .032], sp, S)
    pf = [P.ball(f'Steam{i}', .15, st) for i in range(9)]; z = b.S['top']; cz = c[2]-b.S['bz']-.12
    def go(f, t, g):
        s = P.pop(t, 3.98, 6.9, .3, .18); P.key(M, f, (-.06, c[1]-.16, cz+.02*math.sin(t*3)), (.12, .04*math.sin(t*6), 0), s*1.12); w = t*2*math.pi*1.25; P.key(S, f, (.07*math.cos(w), .07*math.sin(w), .1), (0, .12*math.cos(w), .12*math.sin(w)))
        for i, m in enumerate(mk): a = i*2.1+w*.5; P.key(m, f, (.12*math.cos(a), .12*math.sin(a), .155))
        for i, q in enumerate(pf):
            u = ((t-4.2)*.42+i/9) % 1; v = P.ease(t, 4.3+.0*i, 4.75)*(1-P.ease(t, 6.65, 6.95)); r = (.75+1.15*u)*(.72+.5*((i*.618) % 1))*min(1, u*7)*min(1, (1-u)*4.5); e = min(1, u*3.2); P.key(q, f, (.3+1.0*(e*e*(3-2*e))+.17*math.sin(u*9+1)+.09*(-1)**i*u, -1.15+.55*u, .95+(z+.62-.95)*u), None, max(.001, v*r))
    P.tick(b, go)
SPEC['extras'] = extras; SPEC['headroom'] = .75; SPEC['minw'] = 3.85
def perform(p):
    idle(p, 1); listen(p, 1); p.key(2.05, lid=0); wind(p, -1); c = p.spec['pt']['chest']; z = c[2]-.12
    p.key(4.05, b_sq=1.0, b_tilt=2, h_tilt=-12, h_pitch=2, h_yaw=4, eL=4, eR=-4, lid=.16, brLz=.9, brRz=.1, brLa=8, brRa=-14); p.mouth(4.1, side=1); p.arm(3.98, 'L', body=(.36, c[1]-.1, z-.06), palm=(-1, .1, 0)); p.arm(3.98, 'R', body=(.42, c[1]-.26, z+.5), palm=(-.5, .4, -.6))
    p.wave('aRx', 4.2, 6.75, .075, 1.25, 1.57); p.wave('aRy', 4.2, 6.75, .075, 1.25, 0); p.wave('h_tilt', 4.4, 6.7, 2, 1.25); p.key(4.2, gx=.9, gy=.6); p.key(4.9, gx=.9, gy=1); p.blink(5.15); p.key(5.25, gx=-.7, gy=.9, h_yaw=-6, h_tilt=9); p.key(5.95, gx=0, gy=-.8, h_pitch=7, h_yaw=0); p.key(6.35, gx=.7, gy=.8, h_pitch=-3); p.mouth(5.3, flat=.8); p.mouth(5.95, oo=.8); p.mouth(6.35, side=.8)
    for s in 'LR': p.arm(6.76, s, body=p.spec['rest']['paw'], palm=(0, -.2, -1))
    aha(p); p.key(6.7, lid=0); talk(p, 'explain', 'L', 1); delight(p, 'wiggle', -1)
