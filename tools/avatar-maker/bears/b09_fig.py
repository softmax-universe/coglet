import numpy as np, math, mats, geo
from anim import *
from geo import sstep, lin
import props as P
def bcol(U, C): x, z = U[:, 0], U[:, 2]; bib = (np.abs(x) < .46) & (z < .42) & (U[:, 1] < 0); m = np.maximum(1-sstep(-.12, -.1, z), bib)[:, None]; return C['main']*(1-m)+C['denim']*m
SPEC = dict(num=9, name='Fig', personality='An earnest little helper in dungarees who writes everything down.', material='Wide-wale corduroy, denim dungarees, patched ear',
    thinking='Scribbles in a notebook, then stops and holds the pencil up beside his head', live='Bake the cord ribs to a normal map; notebook and pencil stay as rigid props.',
    kind='cord', bg='#b7cdec', col=dict(main='#cf6a35', light='#f8e2c0', inner='#f4c08e', pad='#f4c08e', denim='#3f6396', muzzle='#f8e2c0'), body_col=bcol, stitch=(.075, .026), tempo=1.05,
    head=dict(r=(1.0, .86, .84), p=2.3, cheek=.05, sit=.8), body=dict(r=(.74, .64, .84), pear=.16, p=2.4),
    ear=dict(a=48, r=(.35, .14, .37), rise=.5, splay=44, swing=1.15), muzzle=dict(c=(0, -.72, -.26), r=(.4, .32, .28)), mouth=dict(w=.55, cz=-.38, sm=.24, lobe=.0), nose=dict(z=.12, r=(.14, .1, .09), col='#5a2d20', rough=.4),
    eye=dict(x=.38, z=.1, r=(.15, .095, .17), out=.02, sink=.0, iris='#5a2c12', ri=1.25, rp=.75, slide=.14, roll=.4, lash='#3a1c10', white='#fffaf0'), brow=dict(w=.13, h=.04, gap=.11, col='#7d3514', out=.035), blush=dict(x=.68, z=-.2, r=.13, col='#f08a68', out=.04),
    arm=dict(len=.95, r=.19, paw=.235), foot=dict(c=(.48, -.62, .28), r=(.27, .3, .3)), mouthcol='#6b2626')
def extras(b):
    dn = mats.pbr('Denim', '#3f6396', rough=.9, bump=[(80, .01, 4)]); br = mats.pbr('Button', '#f2b632', rough=.3, coat=.6); th = mats.pbr('GoldThread', '#f0b75a', rough=.7); f = lambda x, z, o=.035: (lambda q: q[0]+q[1]*o)(b.bsurf.front(x, z)); r = b.S['body']['r'][2]
    for sg in (1, -1):
        P.tube('Strap', [f(sg*.27, r*v, .03) for v in np.linspace(.36, .86, 9)], .055, dn, b.B); P.ball('Button', (.062, .035, .062), br, b.B, f(sg*.27, r*.36, .07))
    pk = [(-.2, .0), (.2, .0), (.19, -.2), (.1, -.28), (-.1, -.28), (-.19, -.2)]; P.tube('Pocket', [f(x, z+.08, .03) for x, z in pk], .013, th, b.B, closed=True, n=8)
    pm = mats.pbr('Patch', '#4d7a8c', rough=.95, bump=[(60, .01, 3)]); p, n = b.hsurf.front(.56, .6); K = P.null(b, 'patch', b.H, p+n*.03); K.rotation_euler = (math.asin(n[2])*-1, .25, math.atan2(n[0], -n[1])); a = np.linspace(0, 2*math.pi, 48, endpoint=False); q = np.stack([np.sign(np.cos(a))*np.abs(np.cos(a))**.5, np.sign(np.sin(a))*np.abs(np.sin(a))**.5], 1)*.14; P.slab('PatchCloth', q, .035, pm, K, bevel=.012)
    for i in range(12): a = i*math.pi/6+.13; u = np.array([math.cos(a), math.sin(a)]); u = u/max(abs(u))*.125; P.tube('PStitch', [(u[0]*.85, -.025, u[1]*.85), (u[0]*1.2, -.012, u[1]*1.2)], .01, th, K, n=6)
    N = P.null(b, 'NoteCtl', b.B); cv = mats.pbr('Cover', '#f4c542', rough=.5); pg = mats.pbr('Page', '#fffaf0', rough=.9); w, h = .3, .37; o = lambda w, h, r=.05: np.array([(sx*(w-r)+r*math.cos(t), sz*(h-r)+r*math.sin(t)) for sx, sz, t0 in ((1, -1, -90), (1, 1, 0), (-1, 1, 90), (-1, -1, 180)) for t in np.radians(np.linspace(t0, t0+90, 6))]); P.slab('CoverB', o(w, h), .035, cv, N, bevel=.012); P.slab('Pages', o(w*.93, h*.94, .03), .05, pg, N, (0, .035, 0), .01); P.slab('Label', o(.16, .09, .03), .012, pg, N, (0, -.02, .1), .004)
    for i in range(6): a = np.linspace(0, 2*math.pi, 16, endpoint=False); P.tube('Ring', np.stack([0*a-w*.83+i*w*.332, .02+.05*np.cos(a), h+.045*np.sin(a)], 1), .011, mats.pbr('Wire', '#6d7688', rough=.3, metal=.8), N, closed=True, n=6)
    pc = P.null(b, 'PencilCtl', b.pawR); pw = mats.pbr('PWood', '#f3d2a0', rough=.7); d = np.array([0, 0, 1.]); P.tube('PencilBody', [d*-.26, d*.42], .045, mats.pbr('PBody', '#3fae8f', rough=.35, coat=.5), pc, n=6); P.tube('PTip', [d*-.27, d*-.4], [.042, .008], pw, pc); P.tube('PLead', [d*-.39, d*-.43], [.012, .004], mats.pbr('Lead', '#333333'), pc); P.ball('Eraser', .055, mats.pbr('Rub', '#f58ca0', rough=.6), pc, d*.46)
    c = b.S['pt']['chest']; cz = c[2]-b.S['bz']
    def go(fr, t, g): s = P.pop(t, 3.95, 6.9, .28, .16); P.key(N, fr, (-.16, c[1]-.24, cz-.16+.012*math.sin(t*21)*(t < 5.5)), (-.5, -.12+.03*math.sin(t*10.5), 0), s*1.08); P.key(pc, fr, (.1, -.2, .02), (3.4-3.4*P.ease(t, 5.3, 5.6), .35+.95*P.ease(t, 5.3, 5.6), 0), s)
    P.tick(b, go)
SPEC['extras'] = extras; SPEC['headroom'] = .74; SPEC['minw'] = 3.65
def perform(p):
    idle(p, 0); listen(p, 1); wind(p, 1); c = p.spec['pt']['chest']; h = p.spec['pt']['head']
    p.arm(3.95, 'L', body=(.46, c[1]-.16, c[2]-.3), palm=(-1, -.2, .2)); p.arm(3.95, 'R', body=(.42, c[1]-.42, c[2]+.02), palm=(-.4, .8, -.4)); p.key(4.0, b_pitch=5, h_pitch=11, h_tilt=8, h_yaw=-5, eL=-4, eR=8, gx=-.3, gy=-.8, brLz=-.2, brRz=.3, brLa=-14, brRa=-14); p.mouth(4.1, grin=.0, side=.5, tiny=.5)
    p.wave('aRx', 4.2, 5.35, .1, 3.1); p.wave('aRz', 4.2, 5.35, .035, 6.2); p.wave('h_yaw', 4.2, 5.35, 2.5, 1.55); p.blink(4.75)
    p.key(5.4, b_pitch=-2, h_pitch=-9, h_tilt=-14, h_yaw=5, gx=.7, gy=1, brLz=1, brRz=.2, brLa=8, eL=8, eR=-8); p.mouth(5.4, side=1); p.arm(5.4, 'R', head=(h[0]*.96, h[1]-.12, h[2]-.42), palm=(-.25, -1, .1)); p.wave('aRhx', 5.75, 6.65, .06, 3); p.key(6.0, gx=-.7, gy=.9, h_yaw=-3); p.blink(5.95)
    for s in 'LR': p.arm(6.74, s, body=p.spec['rest']['paw'], palm=(0, -.2, -1))
    aha(p); talk(p, 'open', 'R', 2); delight(p, 'clap', -1)
