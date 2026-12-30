import numpy as np, math, mats, geo
from anim import *
from geo import lin
import props as P
SPEC = dict(num=10, name='Luna', personality='A dreamy bedtime storyteller with stars in her eyes.', material='Velvety flocked toy, quilted nightcap with a pompom',
    thinking='Points up as stars light one by one and join into a constellation', live='Flocking is just a rim-light term; the nightcap needs one or two swing bones. Stars are sprites.',
    kind='flock', bg='#6a69b8', bgk=.85, col=dict(main='#b7a4e6', light='#f5eaff', inner='#f3b4d2', pad='#f3b4d2', belly='#e6daff', muzzle='#f5eaff'), fur=dict(n=60000, len=.02, rad=.0028, bend=.5, tone=.05, gain=1.15), muzzle_fur=1,
    head=dict(r=(1.02, .9, .84), p=2.2, cheek=.1, cheekz=.42, sit=.78), body=dict(r=(.72, .62, .78), pear=.22),
    ear=dict(a=63, r=(.31, .15, .31), rise=.42, splay=55, fur=1), muzzle=dict(c=(0, -.79, -.27), r=(.32, .25, .235)), mouth=dict(w=.62, cz=-.4, sm=.4, lobe=.13, th=.05), nose=dict(z=.12, r=(.1, .065, .065), col='#6a3f7d', rough=.35),
    eye=dict(x=.42, z=.0, r=(.175, .1, .2), out=.0, sink=.08, iris='#6b3fc4', ri=1.75, rp=.78, slide=.2, roll=.25, lash='#33195a', lid='#9a86d8', glints=((-.3, .4, .22), (.32, -.34, .12))), brow=dict(w=.1, h=.028, gap=.09, col='#7f63bd', out=.015), blush=dict(x=.72, z=-.28, r=.15, col='#f49ac0', out=.01),
    arm=dict(len=.92, r=.18, paw=.215), foot=dict(c=(.46, -.6, .27), r=(.26, .27, .3)), rest=dict(tilt=3), mouthcol='#7a2f5c', rim='#d9d0ff', ambient=.7, light=.95)
def extras(b):
    cm = mats.pbr('CapCloth', None, rough=.9, sheen=.5, bump=[(40, .008, 3)]); wm = mats.pbr('Trim', '#fff7ea', rough=1, sheen=.5, bump=[(16, .05, 2)]); r = b.S['head']['r']; k = P.null(b, 'cap', b.H, (0, .02, r[2]*.7)); k.rotation_euler = (-.12, .1, 0)
    s = np.linspace(0, 1, 60); path = np.stack([.0+.95*np.clip(s-.25, 0, 1)**1.35*1.25, -.3*s*s, .62*np.sin(s*2.35)], 1); rad = .77*(1-s)**.8+.05; V, F = geo.tube(path, rad, 72, caps=False); st = ((np.arange(len(V))//72)//6 % 2)[:, None]; geo.make('Cap', V, F, cm, lin('#3c3f94')*(1-st)+lin('#f6c95a')*st*1+0*lin('#ffffff'), k)
    a = np.linspace(0, 2*math.pi, 60, endpoint=False); T, TF = geo.tube(np.stack([.8*np.cos(a), .74*np.sin(a), 0*a+.0], 1), .1, 20, True); T += geo.vert_normals(T, TF)*(geo.noise3(T, 14, 2)*.012)[:, None]; geo.make('CapTrim', T, TF, wm, parent=k); pk = P.null(b, 'pom', k, path[-1]); V, F = geo.sellip(30, (.15, .15, .15)); V += geo.vert_normals(V, F)*(geo.noise3(V, 30, 4)*.012)[:, None]; geo.make('Pompom', V, F, wm, parent=pk, loc=(.03, 0, -.08))
    sm = [mats.pbr(f'Star{i}', '#ffe58a', rough=.4, emit=.0, emitc='#ffd95e') for i in range(7)]; em = [next(n for n in m.node_tree.nodes if n.type == 'BSDF_PRINCIPLED').inputs['Emission Strength'] for m in sm]; lm = mats.pbr('Line', '#ffffff', emit=.9, emitc='#cfd3ff'); z = b.S['top']
    pts = np.array([(-1.42, .02), (-1.12, .48), (-.62, .62), (-.12, .84), (.42, .6), (.98, .82), (1.4, .4)]); S = []; Ls = []
    for i, (x, h) in enumerate(pts): q = P.null(b, 'star', None, (x, -.85, z+h+.16)); P.slab('Star', geo.star(5, .17 if i % 2 else .2, .52), .09, sm[i], q, bevel=.035); S.append(q)
    for i in range(6): d = pts[i+1]-pts[i]; L = np.linalg.norm(d); q = P.null(b, 'link', None, (pts[i][0], -.82, z+pts[i][1]+.16)); q.rotation_euler = (0, -math.atan2(d[1], d[0]), 0); P.tube('Link', [(0, 0, 0), (L, 0, 0)], .017, lm, q, n=8); Ls.append(q)
    def go(f, t, g):
        for i, q in enumerate(S):
            s = P.pop(t, 4.0+i*.05, 6.8+i*.03); on = 4.35+i*.32; l = P.ease(t, on, on+.12); pu = math.exp(-max(0, t-on)*5)*(t >= on); em[i].default_value = .1+1.7*l+2*pu; em[i].keyframe_insert('default_value', frame=f); P.key(q, f, None, (0, .15*math.sin(t*2.5+i), 0), s*(.55+.45*l+.5*pu))
        for i, q in enumerate(Ls): on = 4.35+i*.32; q.scale = (max(.0001, P.ease(t, on+.06, on+.32)*(1-P.ease(t, 6.7, 6.85))),)+(1 if on+.06 < t < 6.85 else .0001,)*2; q.keyframe_insert('scale', frame=f)
        P.key(pk, f, None, (0, math.radians(-g('h_tilt')*1.5+g('eR')*.8), 0)); P.key(k, f, None, (-.12-math.radians(g('h_pitch')*.15), .1, 0))
    P.tick(b, go)
SPEC['extras'] = extras; SPEC['headroom'] = 1.3
def perform(p):
    idle(p, 1); listen(p, -1); wind(p, 1); u = p.spec['pt']['up']
    p.key(4.05, b_sq=1.03, h_pitch=-13, h_tilt=-10, h_yaw=-9, b_tilt=-4, eL=8, eR=4, wide=1.08, brLz=.8, brRz=.8, ch=.4); p.mouth(4.1, oo=.9); p.key(4.15, gx=-.9, gy=.9); p.arm(3.98, 'R', head=p.spec['pt']['chin'], palm=(-.5, .5, .7)); p.arm(4.05, 'L', body=(u[0]*.95, -.55, u[2]+.15), palm=(0, -1, .2))
    for i in range(7): p.key(4.35+i*.32, gx=-.9+i*.3, h_yaw=-9+i*3, h_tilt=-10+i*3.3); p.key(4.37+i*.32, b_sq=1.045 if i % 2 else 1.02)
    p.blink(5.3); p.mouth(5.3, tiny=.9); p.arm(5.35, 'L', head=p.spec['pt']['chin'], palm=(-.5, .5, .7)); p.arm(5.3, 'R', body=(u[0]*.95, -.55, u[2]+.15), palm=(0, -1, .2)); p.key(5.32, b_tilt=4)
    for s in 'LR': p.arm(6.74, s, body=p.spec['rest']['paw'], palm=(0, -.2, -1))
    aha(p, 6.74); talk(p, 'heart', 'L', 0); delight(p, 'cheer', -1)
