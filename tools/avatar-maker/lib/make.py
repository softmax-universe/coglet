"""blender -b --factory-startup -P lib/make.py -- 01 [--stills 0,2.8,5] [--size 640] [--samples 40] [--loop DIR] [--save]"""
import sys, os, time, argparse, importlib.util, glob
R = os.path.dirname(os.path.dirname(os.path.abspath(__file__))); sys.path[:0] = [R+'/lib', R+'/bears']
import bpy, anim, bear, stage
a = argparse.ArgumentParser(); a.add_argument('num'); a.add_argument('--stills'); a.add_argument('--size', type=int, default=640); a.add_argument('--samples', type=int, default=40); a.add_argument('--loop'); a.add_argument('--save', action='store_true'); a.add_argument('--out', default='/tmp'); a.add_argument('--scheme')
o = a.parse_args(sys.argv[sys.argv.index('--')+1:]); f = glob.glob(f'{R}/bears/b{o.num}_*.py')[0]; sp = importlib.util.spec_from_file_location('spec', f); mod = importlib.util.module_from_spec(sp); sp.loader.exec_module(mod); S = mod.SPEC
if o.scheme: import schemes; schemes.apply(S, o.scheme)
t0 = time.time(); sc = stage.reset(); B = bear.Bear(S); p = anim.Perf(S); anim.base(p); mod.perform(p); M = p.solve()
fr = range(0, 241) if (o.loop or o.save) else [round(float(x)*24) for x in o.stills.split(',')]
B.bake_rig(M, fr); B.build(); B.rig.data.pose_position = 'POSE'; B.bake_face(M, fr); stage.stage(S); stage.cycles(o.samples, o.size, S.get('bounces', 3)); print('BUILT', round(time.time()-t0, 1))
if o.save: sc.frame_set(0); bpy.ops.wm.save_as_mainfile(filepath=f'{R}/blend/{o.num}-{S["name"].lower()}.blend', compress=True)
todo = [] if not (o.stills or o.loop) else (range(240) if o.loop else fr); d = o.loop or o.out; os.makedirs(d, exist_ok=True)
for i in todo:
    q = f'{d}/{i:04d}.png' if o.loop else f'{d}/{o.num}_{i:04d}.png'
    if o.loop and os.path.exists(q): continue
    sc.frame_set(i); sc.render.filepath = q; t1 = time.time(); bpy.ops.render.render(write_still=True); print('FRAME', i, round(time.time()-t1, 2), flush=True)
