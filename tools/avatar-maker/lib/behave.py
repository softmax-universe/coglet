"""Render behaviours: blender -b --factory-startup -P lib/behave.py -- 07 happy,love [--out dir] [--scheme s] [--size 360] [--samples 24] [--stills n]
Frames go to dir/NN-behaviour/0000.png. --stills n renders n evenly spaced frames instead of the clip. Existing frames are skipped."""
import sys, os, time, argparse, importlib.util, glob, math
R = os.path.dirname(os.path.dirname(os.path.abspath(__file__))); sys.path[:0] = [R+'/lib', R+'/bears']
import bpy, anim, bear, stage, player, propmesh, mats, geo, schemes, numpy as np
from mathutils import Matrix, Vector
a = argparse.ArgumentParser(); a.add_argument('num'); a.add_argument('names'); a.add_argument('--out', default=R+'/.tmp/beh'); a.add_argument('--scheme', default='original'); a.add_argument('--size', type=int, default=360); a.add_argument('--samples', type=int, default=24); a.add_argument('--stills', type=int); a.add_argument('--at'); a.add_argument('--seq', help='name@start,name@start: plays a base with interruptions, for transition checks'); a.add_argument('--dump')
o = a.parse_args(sys.argv[sys.argv.index('--')+1:]); MESH = propmesh.build()
f = glob.glob(f'{R}/bears/b{o.num}_*.py')[0]; sp = importlib.util.spec_from_file_location('spec', f); mod = importlib.util.module_from_spec(sp); sp.loader.exec_module(mod)
SIGOBJ = {1: ['Dot'], 2: ['Mini'], 3: ['Question'], 4: ['Gear'], 5: ['Bulb'], 6: ['Cloud', 'flake'], 7: ['Magnifier'], 8: ['MugCtl', 'Steam'], 9: ['NoteCtl', 'PencilCtl'], 10: ['star', 'link']}   # props of the original loops, now in behaviors.json
SWAY = {2: [('leaf', 0, 0, (('h_pitch', -.4), ('eL', .5))), ('leaf', 1, 0, (('eR', .4),))], 3: [('tail', 0, 0, (('b_pitch', -.8), ('h_pitch', -.4))), ('tail', 1, 0, (('b_tilt', 1.5), ('eL', .3)))], 7: [('leaf', 1, 0, (('eL', -.6), ('h_pitch', -.7))), ('leaf.001', 1, 0, (('eL', .6), ('h_pitch', .7)))], 10: [('pom', 1, 0, (('h_tilt', -1.5), ('eR', .8))), ('cap', 0, -6.9, (('h_pitch', -.15),))]}
def kill(ob): [kill(c) for c in list(ob.children)]; bpy.data.objects.remove(ob, do_unlink=True)
def run(name, S0):
    import copy; t0 = time.time(); S = copy.deepcopy(S0) if 0 else dict(S0); geo.RECOLOR.clear(); schemes.apply(S, o.scheme); S['arcs'] = True; sc = stage.reset(); B = bear.Bear(S); B.head_edge((0, 0, 1)); pts = player.points(B); num = S['num']; M, PR = player.record(pts, num, name); n = len(M['t']); anim.N = n
    fr = [round(float(x)*24) for x in o.at.split(',')] if o.at else sorted({int((i+.5)*n/o.stills) for i in range(o.stills)}) if o.stills else range(n); nm = player.lookup(name, num); d = f'{o.out}/{o.num}-{name}'; os.makedirs(d, exist_ok=True); tops = {}
    orig = B.rig_pose
    def rp(R_, i): orig(R_, i); tops[i] = B.toppos.copy()
    B.rig_pose = rp; B.bake_rig(M, fr); B.build(); B.rig.data.pose_position = 'POSE'
    for q in [x.name for x in bpy.data.objects if any(x.name.startswith(p) for p in SIGOBJ[num]) and (x.parent is None or x.parent.type == 'EMPTY' and not any(x.parent.name.startswith(p) for p in SIGOBJ[num]))]:
        if q in bpy.data.objects and not q.startswith('Star'): kill(bpy.data.objects[q])
    B.ticks = []; g = lambda c, i: float(M[c][i])
    for ob, ax, base, cs in SWAY.get(num, []):
        x = bpy.data.objects[ob]; x.rotation_mode = 'XYZ'
        for i in fr: x.rotation_euler[ax] = math.radians(base+sum(g(c, i)*k for c, k in cs)); x.keyframe_insert('rotation_euler', frame=i)
    B.bake_face(M, fr); used = sorted({k for i in fr for k in PR[i]}); top = bpy.data.objects.new('top', None); sc.collection.objects.link(top); [(setattr(top, 'location', tops[i]), top.keyframe_insert('location', frame=i)) for i in fr]; mt = {}
    def mat(h, em, ro):
        if (h, em, ro) not in mt: mt[h, em, ro] = mats.pbr('Prop', h, rough=ro, **({'emit': em, 'emitc': h} if em else {}))
        return mt[h, em, ro]
    for k in used:
        obs = []
        for nd in player.D['props'][k]['nodes']:
            sp_, pt = pts[nd['pt']]; e = bpy.data.objects.new('p_'+k, None); sc.collection.objects.link(e); e.rotation_mode = 'XYZ'; obs.append(e)
            e.parent = obs[nd['up']] if nd.get('up') is not None else {'head': B.H, 'body': B.B, 'top': top, 'world': None, 'pawR': B.pawR}[sp_]
            if sp_ == 'body': pt = [pt[0], pt[1], pt[2]-S['bz']]
            for V, F, h, em, ro in MESH[nd['mesh']]: geo.make('prop', V, F, mat(h, em, ro), parent=e)
            for i in fr:
                v, tau = PR[i].get(k, (0, 0)); P, E, Z = player.node_pose(nd, tau, v, lambda c: g(c, i), pt, S['eye']['x'], S['head']['r']); e.location = P; e.rotation_euler = [math.radians(q) for q in E]; e.scale = Z; e.keyframe_insert('location', frame=i); e.keyframe_insert('rotation_euler', frame=i); e.keyframe_insert('scale', frame=i)
    S['headroom'] = max(S.get('headroom', .72), 1.0); stage.stage(S); stage.cycles(o.samples, o.size, min(3, S.get('bounces', 3))); print('BUILT', name, n, round(time.time()-t0, 1), flush=True)
    for i in fr:
        q = f'{d}/{i:04d}.png'
        if os.path.exists(q): continue
        sc.frame_set(i); sc.render.filepath = q; bpy.ops.render.render(write_still=True)
    print('DONE', name, round(time.time()-t0, 1), flush=True)
for x in o.names.split(','): run(x, dict(mod.SPEC))
