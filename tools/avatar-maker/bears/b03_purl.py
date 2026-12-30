import bpy, numpy as np, math, mats, geo
from anim import *
import props as P
from geo import lin
SPEC = dict(num=3, name='Purl', personality='A cosy, thoughtful granny-knit friend who likes to get things exactly right.', material='Chunky stockinette wool with real stitch relief, mustard scarf',
    thinking='Scratches his head while a strand of yarn draws itself into a giant question mark', live='Bake the stitch relief to a normal map on a low-poly mesh; draw the yarn question mark as a trimmed tube.',
    kind='knit', bg='#f3cdb9', col=dict(main='#5f9c90', light='#f4e6cf', inner='#f2a98f', pad='#f2a98f', belly='#8cbcae', muzzle='#f6ead6'), stitch=(.1, .034),
    head=dict(r=(.93, .86, .93), p=2.1, cheek=.05, sit=.82), body=dict(r=(.74, .64, .84), pear=.26), pads=1,
    ear=dict(a=36, r=(.3, .15, .34), rise=.55, splay=22), muzzle=dict(c=(0, -.72, -.27), r=(.38, .32, .3)), mouth=dict(w=.5, cz=-.42, sm=.24, lobe=.0, th=.04), nose=dict(z=.12, r=(.12, .09, .085), col='#7a4634', rough=.75, coat=0),
    eye=dict(x=.35, z=.06, r=(.125, .09, .14), out=.03, sink=.0, iris='#2c1a12', slide=.4), brow=dict(w=.13, h=.036, gap=.12, col='#2f5f57', out=.05), blush=dict(x=.58, z=-.22, r=.13, col='#ee9a84', out=.045),
    arm=dict(len=.95, r=.2, paw=.235), foot=dict(c=(.48, -.62, .29), r=(.27, .3, .32)), mouthcol='#5a2b2b')
def extras(b):
    m = mats.pbr('Scarf', None, rough=.9, sheen=.4); nz = b.S['neck'][2]; a = np.linspace(0, 2*math.pi, 90, endpoint=False); C = np.stack([.56*np.cos(a), .5*np.sin(a)-.05, .05*np.cos(a)], 1)
    V, F = geo.tube(C, .155, 60, True); N = geo.vert_normals(V, F); i = np.arange(len(V)); ring, seg = i//60, i % 60; h = np.abs(np.cos(math.pi*(seg/60*14)))**.6*(.75+.25*np.abs(np.sin(math.pi*ring/90*32))); st = (np.floor(ring/90*18) % 2)[:, None]; col = lin('#f0b23e')*(1-st)+lin('#fff0cf')*st
    k = P.null(b, 'scarf', b.B, (0, 0, nz-b.S['bz']-.0)); geo.make('Scarf', V+N*(h*.024)[:, None], F, m, col, k)
    t = P.null(b, 'tail', k, (.3, -.5, -.05)); L = np.stack([np.linspace(0, .08, 40), -.13*np.ones(40)-.03*np.sin(np.linspace(0, 3, 40)), np.linspace(0, -.58, 40)], 1); V, F = geo.tube(L, .14, 48); V[:, 1] = -.13+(V[:, 1]+.13)*.45; N = geo.vert_normals(V, F); r = np.arange(len(V))//48; h = np.abs(np.cos(math.pi*((np.arange(len(V)) % 48)/48*12)))**.6; st = (np.floor(r/48*7) % 2)[:, None]
    geo.make('ScarfTail', V+N*(h*.02)[:, None], F, m, lin('#f0b23e')*(1-st)+lin('#fff0cf')*st, t)
    ym = mats.pbr('Yarn', '#e2574c', rough=.9, sheen=.5); Q = P.null(b, 'Question', None, (.98, -.3, b.S['top']+.12)); th = np.linspace(math.radians(195), math.radians(-60), 70); arc = np.stack([.31*np.cos(th), 0*th, .31*np.sin(th)+.36], 1); e = arc[-1]; tail = np.stack([np.linspace(e[0], 0, 25)[1:], np.zeros(24), e[2]-.24*np.linspace(0, 1, 25)[1:]**1.3], 1); path = np.concatenate([arc, tail]); n = len(path); T = np.gradient(path, axis=0); T /= np.linalg.norm(T, axis=1)[:, None]; S2 = np.cross(T, [0, 1, 0]); cu = []
    for j in range(3):
        ph = np.linspace(0, 2*math.pi*7, n)+j*2*math.pi/3; R = path+.036*(np.cos(ph)[:, None]*S2+np.sin(ph)[:, None]*np.array([0, 1, 0])); d = bpy.data.curves.new('Strand', 'CURVE'); d.dimensions = '3D'; d.bevel_depth = .046; d.bevel_resolution = 4; d.use_fill_caps = True; sp = d.splines.new('POLY'); sp.points.add(n-1); sp.points.foreach_set('co', np.concatenate([R, np.ones((n, 1))], 1).ravel()); d.materials.append(ym); o = bpy.data.objects.new('Strand', d); b.sc.collection.objects.link(o); o.parent = Q; cu.append(d)
    bl = P.null(b, 'YarnBall', Q, (0, 0, -.24)); P.ball('Core', .14, ym, bl)
    for j in range(12):
        a = np.linspace(0, 2*math.pi, 30, endpoint=False); u, w = np.linalg.qr(np.random.default_rng(j).normal(size=(3, 2)))[0].T; P.tube('Wrap', .135*(np.outer(np.cos(a), u)+np.outer(np.sin(a), w)), .024, ym, bl, n=8, closed=True)
    def go(f, t, g):
        s = P.pop(t, 4.05, 6.85); gr = P.ease(t, 4.15, 4.85); 
        for d in cu: d.bevel_factor_end = max(.001, gr); d.keyframe_insert('bevel_factor_end', frame=f)
        P.key(Q, f, (.98, -.3, b.S['top']+.1+.05*math.sin(t*5)), (0, .2*math.sin((t-4)*5.2), .45*math.sin((t-4)*2.6)), s); P.key(bl, f, None, (0, -t*5, 0), 1+.12*math.sin(t*10))
        P.key(t_, f, None, (math.radians(-g('b_pitch')*.8-g('h_pitch')*.4), math.radians(g('b_tilt')*1.5+g('eL')*.3), 0))
    t_ = t; P.tick(b, go)
SPEC['extras'] = extras; SPEC['headroom'] = .8
def perform(p):
    idle(p, 0); listen(p, -1, cup=True); wind(p, 1); h = p.spec['pt']['head']
    p.key(4.05, b_sq=1.02, b_tilt=-4, h_tilt=-15, h_pitch=-5, h_yaw=7, eL=8, eR=-10, wide=1.05, brLz=1, brRz=-.2, brLa=10, brRa=-14); p.mouth(4.1, side=1)
    p.arm(4.0, 'L', head=h, palm=(-.7, .2, -.6)); p.wave('aLhx', 4.5, 6.55, .07, 2.6); p.wave('aLhz', 4.5, 6.55, .05, 2.6, 1.3); p.wave('eL', 4.5, 6.55, 6, 2.6)
    p.key(4.15, gx=.95, gy=.9); p.blink(4.85); p.key(5.2, gx=-.4, gy=.9, h_yaw=-3); p.key(5.75, gx=.95, gy=.8, h_yaw=8, h_tilt=-11); p.blink(5.7); p.mouth(5.2, tiny=.7); p.mouth(5.8, side=1)
    aha(p); talk(p, 'explain', 'R', 2); delight(p, 'clap', 1)
