import bpy, numpy as np, math, mats, geo
from anim import *
from geo import sstep
import props as P
def bcol(U, C): m = (1-sstep(.36, .38, U[:, 2]))[:, None]; return C['main']*(1-m)+C['pants']*m
SPEC = dict(num=5, name='Pop', personality='Sunny, bouncy and bursting with ideas; the hype friend.', material='Glossy designer vinyl toy, two-tone with a moulded romper and star badge',
    thinking='Taps his temple as a light bulb flickers overhead, then lights up', live='Clear coat becomes one cube-map reflection. The bulb glow is an additive sprite.',
    kind='vinyl', bg='#f8ab9c', col=dict(main='#ffd02a', light='#fff8e8', inner='#ff7f6b', pad='#ff7f6b', pants='#2f6fd6', foot='#2f6fd6'), body_col=bcol, tempo=1.15,
    head=dict(r=(1.06, .86, .84), p=2.75, cheek=.02, taper=.0, chin=.97, sit=.78), body=dict(r=(.72, .6, .74), pear=.12, p=2.7),
    ear=dict(a=52, r=(.29, .2, .3), rise=.5, splay=42, dish=.5, p=2.4), muzzle=dict(c=(0, -.72, -.25), r=(.42, .3, .27), p=2.4), mouth=dict(w=.52, cz=-.35, sm=.28, lobe=0, th=.045, phil=False), nose=dict(z=.13, r=(.14, .08, .085), col='#26365f', rough=.12, coat=1),
    eye=dict(x=.45, z=.13, r=(.155, .085, .215), sink=.1, iris='#1d2a52', ri=2.2, rp=1.0, slide=.34, roll=.3, white='#ffffff', lash='#26365f', glints=((-.3, .42, .24), (.3, -.38, .11))), brow=dict(w=.15, h=.042, gap=.11, col='#26365f', out=.0, arch=.3, amp=.1), blush=dict(x=.82, z=-.2, r=.13, col='#ff8a5c', out=.02),
    arm=dict(len=.88, r=.17, paw=.235, wrist=.15), foot=dict(c=(.46, -.55, .25), r=(.29, .34, .27), p=2.7, tip=6), mouthcol='#8c2740')
def extras(b):
    q, n = b.bsurf.front(0, .02); sb = P.slab('Badge', geo.star(5, .2, .56), .08, mats.pbr('BadgeM', '#ffd23f', rough=.25, coat=1), b.B, q+n*.03, .03); sb.rotation_euler = (math.asin(n[2])*-1, 0, 0)
    cr = mats.pbr('Cap', '#8f9bb3', rough=.3, metal=.8); gl = mats.pbr('BulbGlass', '#fff3b8', rough=.15, coat=1, emit=.2, emitc='#ffd84d'); em = next(n for n in gl.node_tree.nodes if n.type == 'BSDF_PRINCIPLED').inputs['Emission Strength']; K = P.null(b, 'Bulb'); z = b.S['top']
    def w(D): z = D[:, 2]; f = np.where(z < 0, 1-.5*sstep(0, 1, -z), 1); D[:, 0] *= f; D[:, 1] *= f; D[:, 2] = np.where(z < 0, z*1.25, z); return D
    V, F = geo.sellip(24, (.27, .27, .27), 2, w); geo.make('Glass', V, F, gl, parent=K, loc=(0, 0, .12)); P.tube('Screw', [(0, 0, -.3), (0, 0, -.18)], .105, cr, K, n=24)
    for i in range(3): a = np.linspace(0, 2*math.pi, 24, endpoint=False); P.tube('Thread', np.stack([.11*np.cos(a), .11*np.sin(a), 0*a-.19-i*.05], 1), .02, cr, K, closed=True)
    rm = mats.pbr('Ray', '#fff0a0', emit=1.6, emitc='#ffe36b'); R = []
    for i in range(7): a = math.radians(-105+i*35); k = P.null(b, 'ray', K, (0, 0, .14)); P.tube('Ray', [(.36*math.sin(a), 0, .36*math.cos(a)), (.46*math.sin(a), 0, .46*math.cos(a))], .034, rm, k); R.append(k)
    L = bpy.data.lights.new('BulbLight', 'POINT'); L.color = (1, .8, .35); L.shadow_soft_size = .25; lo = bpy.data.objects.new('BulbLight', L); b.sc.collection.objects.link(lo); lo.parent = K; lo.location = (0, -.1, -.45)
    def go(f, t, g):
        on = 0 if not 4.3 < t < 6.7 else .22
        for a, c, h in ((4.55, .1, .5), (4.95, .16, .7), (5.05, .05, .2), (5.5, .1, .45), (5.72, .2, .8), (6.2, .08, .5)): on = max(on, h*max(0, 1-abs(t-a-c/2)/c))
        on = max(on, P.ease(t, 6.6, 6.72)*(1-P.ease(t, 7.0, 7.25))*1.25, P.ease(t, 8.85, 8.95)*1.3*(1-P.ease(t, 9.5, 9.7))); s = max(P.pop(t, 4.05, 7.3), P.pop(t, 8.75, 9.75)); em.default_value = .12+3.2*on; em.keyframe_insert('default_value', frame=f); L.energy = 34*on; L.keyframe_insert('energy', frame=f)
        P.key(K, f, (0, -.2, z+.42+.05*math.sin(t*4)+g('b_z')), (0, .12*math.sin(t*5.5)*(1+on), 0), s*(1+.12*on))
        for k in R: P.key(k, f, None, None, max(.001, min(1.1, on*1.1)))
    P.tick(b, go)
SPEC['extras'] = extras; SPEC['headroom'] = 1.3
def perform(p):
    idle(p, 0); listen(p, 1); wind(p, -1); h = p.spec['pt']['head']
    p.key(4.05, b_sq=1.04, b_tilt=4, h_tilt=-10, h_pitch=-7, h_yaw=-5, eL=10, eR=-4, brLz=.9, brRz=-.5, brLa=8, brRa=-20); p.mouth(4.1, side=1); p.arm(4.0, 'R', head=(h[0], h[1], h[2]-.1), palm=(-.8, .3, 0)); p.wave('aRhx', 4.5, 6.5, .07, 2.4)
    p.arm(4.0, 'L', body=(p.spec['body']['r'][0]+.12, -.2, p.spec['bz']-.05), palm=(-.5, .3, -.5)); p.key(4.15, gx=.2, gy=1, lid=.12); p.key(4.9, gx=-.8, gy=.5, h_yaw=-9); p.key(5.45, gx=.3, gy=1, h_yaw=3, h_tilt=8, b_tilt=-3); p.key(6.05, gx=.8, gy=.5); p.blink(4.85); p.blink(5.95); p.mouth(5.45, flat=1); p.mouth(6.05, side=1)
    p.arm(6.7, 'L', body=p.spec['rest']['paw'], palm=(0, -.2, -1)); aha(p, 6.62); p.key(6.66, wide=1.12, brLz=.9, brRz=.9); talk(p, 'open', 'R', 0); delight(p, 'cheer', -1)
