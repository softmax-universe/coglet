import numpy as np, math, mats, geo
from anim import *
import props as P
SPEC = dict(num=1, name='Biscuit', personality='The loyal classic: warm, patient and always pleased to see you.', material='Combed honey plush fur, felt muzzle, satin bow',
    thinking='Paw to chin while three big cream dots bounce beside his ear', live='Swap the fur strands for 12-16 shell layers or a baked fur normal map; the rest is bones and shape keys.',
    kind='plush', fglow=.1, bounces=5, bg='#bfe0e2', col=dict(main='#e2b06c', light='#fdeccb', inner='#f2c18c', pad='#f0b98a', belly='#fde6bd'),
    fur=dict(n=100000, len=.1, rad=.0036, clump=5200, bend=.55, tone=.07, gain=1.75),
    head=dict(r=(1.02, .9, .88), p=2.15, cheek=.07), body=dict(r=(.78, .66, .82), pear=.2),
    ear=dict(a=44, r=(.36, .17, .36), rise=.5, splay=34), muzzle=dict(c=(0, -.74, -.25), r=(.44, .36, .32)), mouth=dict(w=.55, cz=-.42, sm=.2, lobe=.05), nose=dict(z=.13, r=(.15, .1, .1)),
    eye=dict(lid='#c98a45', x=.37, z=.1, r=(.145, .1, .165), sink=.0, out=.02, slide=.34), brow=dict(w=.12, h=.035, gap=.13, col='#7a4418', out=.1), blush=dict(x=.62, z=-.2, r=.15, col='#ee7f66', paint=True),
    arm=dict(len=.95, r=.22, paw=.25), foot=dict(c=(.52, -.62, .3), r=(.3, .3, .34)))
def extras(b):
    m = mats.pbr('Satin', '#e2574c', rough=.35, sheen=.5); p, n = b.bsurf.front(0, b.S['body']['r'][2]*.52); k = P.null(b, 'bow', b.B, p+n*.13)
    for sg in (1, -1):
        def w(D): x = D[:, 0]; D[:, 2] *= .45+.55*(sg*x+1)/2; return D
        V, F = geo.sellip(24, (.2, .09, .19), 2.6, w); geo.make('BowLoop', V, F, m, parent=k, loc=(sg*.19, 0, .02)); P.tube('BowTail', [(sg*.03, -.02, -.03), (sg*.1, -.03, -.14), (sg*.15, -.01, -.24)], [.04, .05, .055], m, k)
    P.ball('Knot', (.085, .08, .085), m, k)
    c = mats.pbr('Dots', '#fff6e2', rough=.6, sss=.3, ssss=.1); ds = [P.ball(f'Dot{i}', .17-.0*i, c) for i in range(3)]; z = b.S['top']
    def go(f, t, g):
        for i, d in enumerate(ds):
            s = P.pop(t, 4.15+i*.13, 6.75+i*.06); ph = (t-4.4)*2*math.pi*.9-i*.95; h = max(0, math.sin(ph)); sq = 1+.16*h-.12*max(0, -math.sin(ph))
            P.key(d, f, (-.46+i*.46+.0, -.35, z+.42+.22*h), None, (s*(1/sq**.5), s*(1/sq**.5), s*sq))
    P.tick(b, go)
SPEC['extras'] = extras; SPEC['headroom'] = .92
def perform(p): idle(p, 0); listen(p, 1); ponder(p, 1, 'R', 15, -1); aha(p); talk(p, 'explain', 'R', 0); delight(p, 'cheer', 1)
