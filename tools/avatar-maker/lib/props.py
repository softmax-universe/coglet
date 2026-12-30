"""Small prop helpers shared by the thinking ideas."""
import bpy, math, numpy as np
import geo, mats, anim
from mathutils import Vector

def null(b, name, parent=None, loc=(0, 0, 0)):
    e = bpy.data.objects.new(name, None); e.empty_display_size = .1; b.sc.collection.objects.link(e); e.parent = parent; e.location = loc; return e
def pop(t, a, z, up=.32, down=.2):
    """0..1 scale with an overshooting entrance and a quick dip-out."""
    if t <= a or t >= z: return .0001
    if t < a+up: x = (t-a)/up; c = 2.2; return max(.0001, 1+(c+1)*(x-1)**3+c*(x-1)**2)
    if t > z-down: x = (z-t)/down; return max(.0001, x*x*(3-2*x)*(1+.5*(1-x)))
    return 1
def ease(t, a, b): x = min(1, max(0, (t-a)/(b-a))); return x*x*(3-2*x)
def tick(b, fn):
    if not hasattr(b, 'ticks'): b.ticks = []
    b.ticks.append(fn)
def key(o, f, loc=None, rot=None, s=None):
    if loc is not None: o.location = loc; o.keyframe_insert('location', frame=f)
    if rot is not None: o.rotation_mode = 'XYZ'; o.rotation_euler = rot; o.keyframe_insert('rotation_euler', frame=f)
    if s is not None: o.scale = (s, s, s) if np.isscalar(s) else s; o.keyframe_insert('scale', frame=f)
def ball(name, r, mat, parent=None, loc=(0, 0, 0), n=20): V, F = geo.sellip(n, (r, r, r) if np.isscalar(r) else r); return geo.make(name, V, F, mat, parent=parent, loc=loc)
def tube(name, pts, r, mat, parent=None, loc=(0, 0, 0), n=12, closed=False): V, F = geo.tube(pts, r, n, closed); return geo.make(name, V, F, mat, parent=parent, loc=loc)
def slab(name, outline, d, mat, parent=None, loc=(0, 0, 0), bevel=.03): V, F = geo.extrude(outline, d, bevel); o = geo.make(name, V, F, mat, parent=parent, loc=loc); return o
