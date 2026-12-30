# Props: rigid pieces with small looping motions, so one description drives both Blender and the live renderer. Read by build.py.
# node: mesh, pt (named point it hangs from), at (offset), rot (degrees xyz), scl, osc [[target, amount, Hz, phase]], spin (turns/s xyz), pop (delay s),
#       flow {per, ph, to, sway [x, turns], grow [s0, s1]}, chan [[target, channel, gain]], keys {per, s: [[t, scale]]}, up (index of parent node), face (keep upright)
# All rates are multiples of 1/4 Hz so every prop repeats inside a 4 s loop.
POINTS = ['rest', 'chin', 'ear', 'cheek', 'gest', 'up', 'chest', 'head', 'eye', 'mouth', 'brow', 'belly', 'hip', 'front', 'side', 'lap', 'keys', 'book', 'lens', 'lens2', 'mug', 'mug2', 'spoon', 'clock', 'envelope', 'umbrella', 'hold']
PROPS = {}
def P(name, *nodes): PROPS[name] = dict(name=name, nodes=list(nodes))
def n(mesh, pt, at=(0, 0, 0), **k): return dict(mesh=mesh, pt=pt, at=list(at), **k)
TAU = 6.2832
P('dots', *[n('dot', 'top', (-.46+i*.46, -.35, .4), pop=i*.13, osc=[['z', .11, 1, -i*.95], ['s', .06, 1, -i*.95]]) for i in range(3)])
P('question', n('question', 'top', (.62, -.3, .14), osc=[['ry', 9, .5, 0], ['z', .035, 1, 0]]))
P('exclaim', n('exclaim', 'top', (.62, -.3, .16), osc=[['ry', 5, 4, 0], ['s', .05, 4, 0]]))
P('hearts', *[n('heart', 'world', (sg*(.95+.12*(i % 2)), -.7, 1.0+.1*i), scl=.8+.25*(i % 2), flow=dict(per=2, ph=i/6, to=[sg*.12, -.1, 1.75], sway=[.12, 1], grow=[.6, 1.1])) for i, sg in enumerate((1, -1, 1, -1, 1, -1))])
P('hearts-few', *[n('heart', 'top', (sg*.5, -.6, -.35), scl=.8, flow=dict(per=2, ph=i/3, to=[sg*.15, 0, .95], sway=[.1, 1], grow=[.6, 1.1])) for i, sg in enumerate((1, -1, .1))])
P('kissheart', n('heart', 'mouth', (.05, -.25, .02), scl=1.1, flow=dict(per=2, ph=0, to=[.95, -1.1, .55], sway=[.08, 1], grow=[.35, 1.5])), n('heart', 'mouth', (.1, -.25, -.05), scl=.6, flow=dict(per=2, ph=.9, to=[.8, -.9, .2], sway=[.08, 1], grow=[.35, 1.2])))
P('stareyes', n('star', 'eyeR', (0, -.1, 0), scl=.95, osc=[['ry', 8, 1, 0], ['s', .1, 2, 0]]), n('star', 'eyeL', (0, -.1, 0), scl=.95, osc=[['ry', -8, 1, 0], ['s', .1, 2, 0]]))
SP = [(-1.25, .1), (1.2, .3), (-.85, .62), (.75, .72), (1.42, -.45), (-1.45, -.5)]
P('sparkles', *[n('spark', 'top', (x, -.4, z-.35), scl=.8+.3*(i % 2), keys=dict(per=2, s=[[0, 0], [.25, 1], [.6, 0], [2, 0]], ph=i*.34), osc=[['ry', 12, .5, i]]) for i, (x, z) in enumerate(SP)])
P('winkstar', n('spark', 'eyeR', (.36, -.25, .3), scl=1.0, osc=[['ry', 20, 1, 0]]))
P('sparkles-book', *[n('star', 'book', (sg*.16, -.05, .15), scl=.5, flow=dict(per=4, ph=i/5, to=[sg*.75, -.15, 1.9], sway=[.12, 1], grow=[.5, 1.2]), spin=[0, .25*(1 if sg > 0 else -1), 0]) for i, sg in enumerate((1.2, -1.1, .5, -1.4, 1.5))])
P('orbitstars', *[n('star', 'top', (0, -.02, .26), scl=.8, orbit=[.98, .8, .5, i/5, .07], osc=[['ry', 15, 1, i]]) for i in range(5)])
P('zzz', *[n('zed', 'top', (.45, -.3, -.12), scl=.95, flow=dict(per=4, ph=i/3, to=[.62, 0, .95], sway=[.07, 1], grow=[.45, 1.2]), osc=[['ry', 8, .5, i]]) for i in range(3)])
P('zzz-small', *[n('zed', 'top', (.4, -.3, -.15), scl=.7, flow=dict(per=2, ph=i/2, to=[.45, 0, .6], sway=[.05, 1], grow=[.4, 1.1])) for i in range(2)])
P('bubble', n('bubble', 'nose', (.09, -.1, -.06), osc=[['s', .38, .25, -1.2]], scl=.62))
P('sweat', n('drop', 'head', (-.1, -.16, .16), scl=.85, flow=dict(per=2, ph=0, to=[.03, -.02, -.3], sway=[0, 1], grow=[.8, 1])))
P('tears', *[n('drop', 'eye'+s, (.03 if s == 'R' else -.03, -.1, -.14), scl=.75, flow=dict(per=1, ph=p, to=[.2 if s == 'R' else -.2, -.12, -.75], sway=[0, 1], grow=[.7, 1])) for s in 'RL' for p in (0, .5)])
P('joy-tears', *[n('drop', 'eye'+s, (g*.2, -.06, 0), rot=[0, g*35, 0], scl=.6, flow=dict(per=1, ph=p, to=[g*.3, 0, .06], sway=[0, 1], grow=[.5, 1])) for s, g, p in (('R', 1, 0), ('L', -1, .5))])
NT = [('note', 1, 0), ('note2', -1, .33), ('note', -1.15, .66), ('note2', 1.15, .8)]
P('notes', *[n(m, 'top', (g*.95, -.35, -.75), scl=.95, flow=dict(per=2, ph=p, to=[g*.35, 0, 1.25], sway=[.12, 1], grow=[.6, 1.1]), osc=[['ry', 12, 1, i]]) for i, (m, g, p) in enumerate(NT)])
P('notes-soft', *[n(m, 'top', (g*.98, -.35, -.6), scl=.7, flow=dict(per=4, ph=p, to=[g*.28, 0, .95], sway=[.1, 1], grow=[.6, 1.1]), osc=[['ry', 10, .5, i]]) for i, (m, g, p) in enumerate((('note', 1, 0), ('note2', -1, .5)))])
P('butterfly', n('empty', 'top', (0, -.7, .32), osc=[['x', 1.15, .125, -1.57], ['z', .13, .75, 0], ['z', .1, .25, 1]]), n('wingR', 'none', (0, 0, 0), up=0, osc=[['rz', 48, 4, 0]], rot=[12, 0, 0]), n('wingL', 'none', (0, 0, 0), up=0, osc=[['rz', -48, 4, 0]], rot=[12, 0, 0]), n('bugbody', 'none', (0, 0, 0), up=0))
P('laptop', n('laptop', 'keys', (0, -.2, -.16), centre=1))
P('book', n('book', 'book', (0, -.02, .02), centre=1, rot=[-32, 0, 0], osc=[['rx', 1.5, .5, 0]]))
P('plug', n('plug', 'gest', (-.12, -.22, .16), rot=[0, -18, 0], osc=[['ry', 7, .5, 0], ['z', .04, 1, 0]]), n('spark', 'gest', (-.03, -.3, .62), scl=.75, keys=dict(per=2, s=[[0, 0], [.1, 1], [.2, .2], [.3, 1], [.5, 0], [2, 0]])))
P('spinner', *[n('bead%d' % (i % 4), 'top', (0, -.15, .62), scl=1, orbit=[.56, .14, .25, i/8, 0, .3], osc=[['s', .28, .5, -i*TAU/8]]) for i in range(8)])
P('clock', n('clock', 'clock', (.04, -.34, .1), rot=[0, 0, -8], osc=[['ry', 2.5, 1, 0]]), n('handmin', 'none', (0, -.075, 0), up=0, spin=[0, .25, 0]), n('handhour', 'none', (0, -.085, 0), up=0, rot=[0, 60, 0]))
FL = [(-1.5, .62), (-1.05, .4), (-.55, .28), (0, .24), (.55, .28), (1.05, .4), (1.5, .62)]
P('fairylights', n('wire', 'top', (0, -.25, .3)), *[n('fairy%d' % (i % 4), 'top', (x, -.25, z+.2), osc=[['s', .22, .5, i*1.9], ['ry', 5, .5, i]]) for i, (x, z) in enumerate(FL)])
P('raincloud', n('cloudgrey', 'top', (0, -1.05, .44), scl=.95, osc=[['x', .06, .25, 0], ['s', .025, .5, 0]]), *[n('drop', 'top', (-.5+.25*i, -1.0-.1*(i % 2), .22), scl=.95, flow=dict(per=1, ph=(i*.382) % 1, to=[-.03, 0, -1.0-.2*(i % 2)], sway=[0, 1], grow=[.8, 1])) for i in range(5)])
P('rain', *[n('drop', 'world', ((-1.75, -1.4, -1.1, -.85, 1.05, 1.3, 1.55, 1.8)[i], -.9-.2*(i % 3), 3.8), scl=1.0, flow=dict(per=1, ph=(i*.382) % 1, to=[-.12, 0, -3.2], sway=[0, 1], grow=[.8, 1])) for i in range(8)])
P('umbrella', n('umbrella', 'umbrella', (0, -.05, -.05), rot=[0, -8, 0], osc=[['ry', 2.5, .5, 0]]))
P('steam-ears', *[n('puffw', 'ear'+s, (g*.12, -.05, .12), scl=.55, flow=dict(per=1, ph=p, to=[g*.5, 0, .42], sway=[.03, 1], grow=[.4, 1.4])) for s, g in (('R', 1), ('L', -1)) for p in (0, .5)])
P('angermark', n('anger', 'head', (-.28, -.32, .26), osc=[['s', .14, 2, 0]]))
CF = [(math.cos(i*2.4)*(.35+.07*i), .5+.11*(i % 5), i) for i in range(16)]
P('confetti', *[n('conf%d' % (i % 4), 'top', (x*.8, -.75-.05*(i % 3), .0), scl=1.7, flow=dict(per=4, ph=0, to=[x*1.5, -.2, -.1], arc=.18+z*.5, sway=[.06, 2], grow=[1, 1]), spin=[1+.25*(i % 3), .5, .75]) for x, z, i in CF])
P('burst', *[n('ray', 'front', (.3, -.25, .5), rot=[0, i*45, 0], osc=[['s', .1, 4, 0]]) for i in range(8)])
P('burst-low', *[n('puffw', 'world', (g*(.75+.25*k), -.55, .14+.07*k), scl=.6-.12*k, osc=[['s', .1, 3, k]]) for g in (1, -1) for k in range(3)])
P('puff', *[n('puffw', 'mouth', (dx, -.35-.2*k, -.02+dz), scl=.42+.1*k, osc=[['s', .12, 3, k]]) for k, (dx, dz) in enumerate(((0, 0), (-.18, .07), (.16, -.08)))])
P('feather', n('feather', 'belly', (.42, -.42, .12), rot=[0, -38, 0], osc=[['x', .1, 3, 0], ['ry', 14, 3, .6]]))
P('cookie', n('cookie', 'mouth', (0, -.06, -.17), centre=1, chan=[['z', 'hap', -.28], ['y', 'hap', -.06]]))
P('headphones', n('hband', 'headc'), n('hcup', 'earcupR'), n('hcup', 'earcupL', rot=[0, 180, 0]))
P('bell', n('bell', 'gest', (-.08, -.24, .24), osc=[['ry', 22, 4, 0]]))
P('envelope', n('envelope', 'envelope', (0, -.12, .04), centre=1, rot=[-12, 0, 0], osc=[['ry', 3, 1, 0]]))
P('bulb', n('bulb', 'top', (0, -.2, .42), glow=1, osc=[['ry', 7, 1, 0]]), *[n('ray', 'top', (0, -.2, .54), rot=[0, -105+i*35, 0], pop=.08, osc=[['s', .08, 2, i]]) for i in range(7)])
P('bulb-flicker', n('bulb', 'top', (0, -.2, .42), glow=.35, osc=[['ry', 6, .75, 0], ['z', .04, .5, 0]]), *[n('ray', 'top', (0, -.2, .54), rot=[0, -105+i*35, 0], keys=dict(per=4, s=[[0, 0], [.5, 0], [.54, .8], [.62, 0], [.9, 0], [.96, 1], [1.1, .2], [1.16, .9], [1.3, 0], [2.6, 0], [2.7, 1.05], [3.5, 1.05], [3.7, 0], [4, 0]])) for i in range(7)])
P('magnifier', n('magnifier', 'lenspos', (0, 0, 0), chan=[['x', 'x_look', 'eyex']], osc=[['ry', 5, .5, 0]]))
P('minis', *[n('mini%d' % i, 'top', (0, -.05, -.18), orbit=[1.42, 1.05, .25, i/3, .3, 0], osc=[['z', .06, 1, i*2], ['s', .05, 1.5, i*2]]) for i in range(3)])
P('yarn', n('empty', 'top', (.95, -.3, .1), osc=[['ry', 9, .75, 0], ['z', .04, .75, 0]]), *[n('yarn%d' % i, 'none', (0, 0, 0), up=0, keys=dict(per=8, s=[[0, 0], [.25+i*.11, 0], [.4+i*.11, 1], [7.4, 1], [7.7, 0], [8, 0]])) for i in range(14)], n('yarnball', 'none', (0, 0, -.24), up=0, spin=[0, .5, 0], osc=[['s', .08, 1.5, 0]]))
P('gears', n('gear0', 'top', (.72, -.25, .28), spin=[0, .25/3, 0], tick=1), n('gear1', 'top', (1.33, -.25, .02), rot=[0, 13.8, 0], spin=[0, -.25*9/7/3, 0], pop=.13, tick=1), n('gear2', 'top', (.2, -.25, .52), rot=[0, 17, 0], spin=[0, -.125, 0], pop=.26, tick=1))
P('snowcloud', n('cloud', 'top', (0, -1.0, .47), scl=.9, osc=[['x', .08, .25, 0], ['s', .03, 1, 0]]), *[n('flake', 'top', ((.72+.5*((i*.382) % 1))*(1 if i % 2 else -1), -1.0-.12*(i % 3), .45), scl=1.1, flow=dict(per=2, ph=(i*.618) % 1, to=[.1*(1 if i % 3 else -1), 0, -1.9], sway=[.1, 1], grow=[1, 1]), spin=[0, .25, 0]) for i in range(9)])
P('mug', n('mug', 'mugpos', (0, 0, 0), rot=[7, 0, 0], osc=[['ry', 2.5, 1, 0]], chan=[['z', 'x_mug', .34], ['y', 'x_mug', -.05], ['rx', 'x_mug', 28]], scl=1.12), n('spoon', 'none', (0, 0, .1), up=0, osc=[['x', .07, 1.25, 1.57], ['y', .07, 1.25, 0], ['ry', 7, 1.25, 1.57], ['rx', 7, 1.25, 0]], chan=[['s', 'x_mug', -1]]))
P('steam', *[n('puffw', 'steam', (-.1, 0, -.08), scl=.42+.22*((i*.618) % 1), flow=dict(per=3.6, ph=i/6, to=[.75, .3, 1.7], sway=[.13, 1.2], grow=[.7, 1.5])) for i in range(6)])
P('notebook', n('notebook', 'chest', (-.16, -.24, -.16), rot=[-28, -7, 0], scl=1.08, osc=[['ry', 1, 1.5, 0]]))
P('pencil', n('pencil', 'pawR', (.1, -.2, .02), rot=[195, 20, 0], chan=[['rx', 'pencil', -195], ['ry', 'pencil', 54]]))
CP = [(-1.42, .02), (-1.12, .48), (-.62, .62), (-.12, .84), (.42, .6), (.98, .82), (1.4, .4)]
def lit(i): t = .3+i*1.0; return [[0, .55], [t, .55], [t+.1, 1.35], [t+.45, 1], [7.5, 1], [7.8, .55], [8, .55]]
P('constellation', *[n('starglow', 'top', (x, -.85, z+.16), scl=.88 if i % 2 else 1.05, pop=i*.05, keys=dict(per=8, s=lit(i)), osc=[['ry', 9, .5, i]]) for i, (x, z) in enumerate(CP)],
  *[n('link', 'top', (CP[i][0], -.82, CP[i][1]+.16), rot=[0, -math.degrees(math.atan2(CP[i+1][1]-CP[i][1], CP[i+1][0]-CP[i][0])), 0], len=math.hypot(CP[i+1][0]-CP[i][0], CP[i+1][1]-CP[i][1]), keys=dict(per=8, axis='x', s=[[0, 0], [.45+i, 0], [1.2+i, 1], [7.5, 1], [7.7, 0], [8, 0]])) for i in range(6)])
