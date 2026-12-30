"""Backdrop, lights, camera, render settings."""
import bpy, math, numpy as np
from mathutils import Vector
import geo, mats
from geo import lin

def reset():
    bpy.ops.wm.read_factory_settings(use_empty=True); sc = bpy.context.scene; sc.render.fps = 24; sc.frame_start = 0; sc.frame_end = 239; return sc

def light(name, loc, at, size, power, col='#ffffff'):
    d = bpy.data.lights.new(name, 'AREA'); d.size = size; d.energy = power; d.color = lin(col); o = bpy.data.objects.new(name, d); bpy.context.scene.collection.objects.link(o); o.location = loc
    o.rotation_euler = (Vector(at)-Vector(loc)).to_track_quat('-Z', 'Y').to_euler(); return o

def stage(S, head=.62, room=None):
    sc = bpy.context.scene; bg = lin(S['bg'])**S.get('bgk', .72); w = bpy.data.worlds.new('World'); sc.world = w; w.use_nodes = True; b = next(n for n in w.node_tree.nodes if n.type == 'BACKGROUND'); b.inputs[0].default_value = (*(bg*.5+.5), 1); b.inputs[1].default_value = S.get('ambient', .6)
    # curved paper backdrop
    ys = [-9, 0, 2.2]+[2.2+2.2*math.sin(a) for a in np.linspace(.1, math.pi/2, 14)]+[4.4]; zs = [0, 0, 0]+[2.2-2.2*math.cos(a) for a in np.linspace(.1, math.pi/2, 14)]+[14]; X = np.linspace(-14, 14, 5); V = [(x, y, z) for y, z in zip(ys, zs) for x in X]; n = 5
    F = [(i*n+j, i*n+j+1, (i+1)*n+j+1, (i+1)*n+j) for i in range(len(ys)-1) for j in range(n-1)]; bd = geo.make('Backdrop', np.array(V), np.array(F), mats.pbr('Paper', bg, rough=1, spec=.1))
    top = S['top']+S.get('headroom', .72); bot = -.22; H = top-bot; c = (0, 0, (top+bot)/2); d = bpy.data.cameras.new('Cam'); cam = bpy.data.objects.new('Cam', d); sc.collection.objects.link(cam); sc.camera = cam; dist = 13
    d.lens = 80; d.sensor_width = 36; H = max(H, S.get('minw', 3.6)); dist = H*80/36*1.0+.9; cam.location = (0, -dist, c[2]+dist*.075); cam.rotation_euler = (Vector((0, 0, c[2]))-cam.location).to_track_quat('-Z', 'Y').to_euler(); s = H/4
    k = S.get('light', 1); light('Key', (-3.4, -4.6, 6.0), (0, 0, 1.5), 2.6, 560*k, '#fff2e2'); light('Fill', (4.2, -5, 2.6), (0, 0, 1.5), 4, 130*k, S.get('fill', '#e6ecff')); ex = bpy.data.collections.new('NoRim'); ex.objects.link(bd); ex.collection_objects[0].light_linking.link_state = 'EXCLUDE'
    for l in (light('Rim', (3.2, 2.6, 4.6), (0, 0, 2), 1.8, 420*k, S.get('rim', '#fff4ea')), light('RimL', (-3.4, 2.4, 3.6), (0, 0, 1.8), 1.6, 230*k, S.get('rim', '#fff4ea'))): l.light_linking.receiver_collection = ex

def cycles(samples=40, size=640, bounces=3):
    sc = bpy.context.scene; r = sc.render; r.engine = 'CYCLES'; p = bpy.context.preferences.addons['cycles'].preferences; p.compute_device_type = 'METAL'; p.get_devices()
    for d in p.devices: d.use = d.type == 'METAL'
    c = sc.cycles; c.device = 'GPU'; c.samples = samples; c.use_adaptive_sampling = True; c.adaptive_threshold = .03; c.use_denoising = True; c.denoiser = 'OPENIMAGEDENOISE'
    try: c.denoising_use_gpu = True
    except Exception: pass
    c.max_bounces = bounces+2; c.diffuse_bounces = bounces; c.glossy_bounces = 2; c.transmission_bounces = 4; c.transparent_max_bounces = 4; c.caustics_reflective = c.caustics_refractive = False; c.sample_clamp_indirect = 4; r.use_persistent_data = True
    sc.cycles_curves.shape = 'RIBBONS'; r.resolution_x = r.resolution_y = size; r.resolution_percentage = 100; r.film_transparent = False; sc.view_settings.view_transform = 'Khronos PBR Neutral'; sc.view_settings.look = 'None'; r.image_settings.file_format = 'PNG'