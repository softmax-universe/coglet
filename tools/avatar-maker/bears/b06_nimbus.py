import numpy as np, math, mats, geo
from anim import *
import props as P
SPEC = dict(num=6, name='Nimbus', personality='A big gentle cloud of a polar bear; soft-spoken and full of hugs.', material='Extra-long airy polar fur, coral earmuffs',
    thinking='A snow cloud gathers over his head and drops flakes while he ponders', live='Longest fur of the ten: needs shells or alpha cards. Cloud and flakes are simple instances.',
    kind='cloud', bg='#8fb9ee', col=dict(main='#fbfaf8', light='#ffffff', inner='#c5d3ee', pad='#9db4de', belly='#ffffff', muzzle='#f3f5fd'), tempo=.88, fsheen=.1,
    fur=dict(n=95000, len=.2, rad=.0046, clump=2600, bend=.75, tone=.02, gain=1.2, comb=.8),
    head=dict(r=(.98, .88, .8), p=2.1, cheek=.09, sit=.82), body=dict(r=(.84, .7, .8), pear=.14),
    ear=dict(a=38, r=(.23, .15, .23), rise=.75, splay=28, fur=.5), muzzle=dict(c=(0, -.86, -.2), r=(.4, .36, .29)), muzzle_fur=.18, mouth=dict(w=.5, cz=-.42, sm=.2, lobe=.06, th=.04), nose=dict(z=.13, r=(.155, .1, .095), col='#26304f'),
    eye=dict(x=.36, z=.12, r=(.135, .1, .16), out=.07, sink=0, flat=.6, iris='#1c2747', slide=.4, lash='#26304f', lid='#dcdce6'), brow=dict(w=.11, h=.036, gap=.14, col='#8a9cc4', out=.18), blush=dict(x=.6, z=-.16, r=.17, col='#f9a9a6', paint=True, amt=.75),
    arm=dict(len=.95, r=.22, paw=.24), foot=dict(c=(.54, -.64, .3), r=(.3, .3, .32)), mouthcol='#4d3055', light=1.02, ambient=.8, bounces=8, fglow=.08)
def extras(b):
    m = mats.pbr('Muff', None, rough=1, sheen=.6); from geo import lin; k = P.null(b, 'muffs', b.H); r = b.S['head']['r']; a = np.linspace(math.radians(8), math.radians(172), 50); P.tube('Band', np.stack([(r[0]+.2)*np.cos(a), 0*a-.14, (r[2]+.24)*np.sin(a)], 1), .055, mats.pbr('BandM', '#e8604f', rough=.35, coat=.4), k, n=16)
    ng = geo.fibre_nodes('hair', mats.fibre('MuffFibre'))
    for sg in (1, -1): V, F = geo.sellip(24, (.16, .27, .27)); col = np.tile(lin('#f2705d'), (len(V), 1)); geo.make('Puff', V, F, m, col, k, (sg*(r[0]+.13), -.14, .02)); geo.fibres('Puff_fibre', V, F, np.clip(col*1.4, 0, 1), ng, 9000, .1, .0042, clump=300, parent=k, loc=(sg*(r[0]+.13), -.14, .02)).modifiers.new('Fibres', 'NODES').node_group = ng
    cm = mats.pbr('Cloud', '#ffffff', rough=1, sss=.5, ssss=.15, sssr=(.8, .9, 1)); K = P.null(b, 'Cloud'); z = b.S['top']; pf = []
    for i, (x, y, h, s) in enumerate(((-.5, 0, 0, .25), (-.2, -.05, .13, .33), (.18, 0, .18, .36), (.52, .02, .02, .27), (0, -.12, -.05, .32), (-.28, .1, -.02, .28), (.3, -.1, -.04, .29))): pf.append((P.ball('CloudPuff', s, cm, K, (x, y, h)), i))
    fm = mats.pbr('Flake', '#3f7de6', rough=.4, emit=.25, emitc='#5a94f0'); fl = []
    for i in range(9):
        q = P.null(b, 'flake')
        for j in range(3): a = j*math.pi/3; P.tube('F', [(-.085*math.cos(a), 0, -.085*math.sin(a)), (.085*math.cos(a), 0, .085*math.sin(a))], .022, fm, q, n=6)
        fl.append(q)
    def go(f, t, g):
        s = P.pop(t, 4.0, 6.95, .45, .25); P.key(K, f, (.08*math.sin(t*1.7), -.35, z+.62+.03*math.sin(t*3)), (0, .04*math.sin(t*2.3), 0), (s*(1+.03*math.sin(t*6)), s, s*(1-.05*math.sin(t*6))))
        for o, i in pf: P.key(o, f, None, None, 1+.09*math.sin(t*5+i*1.7))
        for i, q in enumerate(fl):
            u = ((t-4.5)*.62+i*.618) % 1; x = (.72+.5*((i*.382) % 1))*(1 if i % 2 else -1); v = P.ease(t, 4.45, 4.8)*(1-P.ease(t, 6.7, 6.9)); P.key(q, f, (x+.1*math.sin(t*3+i*2), -1.25-.25*(i % 3)/2, z+.5-1.9*u), (0, t*1.6+i, 0), max(.001, v*min(1, u*8, (1-u)*6)*1.15))
    P.tick(b, go)
SPEC['extras'] = extras; SPEC['headroom'] = 1.16
def perform(p):
    idle(p, 1); listen(p, 1); ponder(p, 1, 'L', 12, 1, up=10); g_ = p.spec['pt']['gest']; p.arm(4.0, 'R', body=(g_[0]*.95, -.85, g_[2]+.02), palm=(-.1, -.75, 1)); p.wave('aRz', 4.5, 6.6, .05, 1.2); p.arm(6.74, 'R', body=p.spec['rest']['paw'], palm=(0, -.2, -1)); p.key(5.2, gx=.7, gy=.2); p.key(5.5, gx=.6, gy=-.5); p.key(5.8, gx=0, gy=1); aha(p); talk(p, 'heart', 'R', 2); delight(p, 'hug', 1)
