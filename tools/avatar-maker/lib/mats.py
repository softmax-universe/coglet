"""Materials. All body materials read the painted vertex colour attribute 'Col'."""
import bpy
from geo import lin

SSSR, SSSK = None, 1   # schemes.py: scatter tint and strength for recoloured skins
def pbr(name, color=None, **k):
    if 'sss' in k and color is None: k['sss'] *= SSSK; k['sssr'] = SSSR or k.get('sssr', (.5, .5, .5))
    m = bpy.data.materials.new(name); m.use_nodes = True; nt = m.node_tree; b = next(n for n in nt.nodes if n.type == 'BSDF_PRINCIPLED')
    if color is None:
        a = nt.nodes.new('ShaderNodeAttribute'); a.attribute_name = 'Col'; nt.links.new(a.outputs['Color'], b.inputs['Base Color'])
    else: b.inputs['Base Color'].default_value = (*lin(color), 1); m.diffuse_color = (*lin(color), 1)
    bump = k.pop('bump', None)
    for n, v in k.items():
        n = {'rough': 'Roughness', 'sss': 'Subsurface Weight', 'sssr': 'Subsurface Radius', 'ssss': 'Subsurface Scale', 'sheen': 'Sheen Weight', 'sheenr': 'Sheen Roughness',
             'coat': 'Coat Weight', 'coatr': 'Coat Roughness', 'spec': 'Specular IOR Level', 'emit': 'Emission Strength', 'emitc': 'Emission Color', 'trans': 'Transmission Weight', 'metal': 'Metallic', 'ior': 'IOR', 'alpha': 'Alpha'}[n]
        if n == 'Emission Color': v = (*lin(v), 1)
        b.inputs[n].default_value = v
    if bump:
        prev = None
        for scale, dist, detail in bump:
            tc = nt.nodes.new('ShaderNodeTexCoord'); t = nt.nodes.new('ShaderNodeTexNoise'); t.inputs['Scale'].default_value = scale; t.inputs['Detail'].default_value = detail
            nt.links.new(tc.outputs['Object'], t.inputs['Vector']); bp = nt.nodes.new('ShaderNodeBump'); bp.inputs['Distance'].default_value = dist; bp.inputs['Strength'].default_value = .8
            nt.links.new(t.outputs[0], bp.inputs['Height'])
            if prev: nt.links.new(prev.outputs[0], bp.inputs['Normal'])
            prev = bp
        nt.links.new(prev.outputs[0], b.inputs['Normal'])
    return m

def body(kind):
    return {
        'plush': lambda: pbr('Plush', rough=.95, sheen=.3),
        'cloud': lambda: pbr('CloudFur', rough=.95, sheen=.3),
        'boucle': lambda: pbr('Boucle', rough=.95, bump=[(18, .03, 2)]),
        'felt': lambda: pbr('Felt', rough=.95, sheen=.5, sheenr=.5, bump=[(70, .012, 6), (9, .02, 2)]),
        'knit': lambda: pbr('Knit', rough=.9, sheen=.4, bump=[(90, .006, 4)]),
        'cord': lambda: pbr('Corduroy', rough=.85, sheen=.6, sheenr=.35, bump=[(110, .004, 3)]),
        'clay': lambda: pbr('Clay', rough=.52, sss=.25, sssr=(.6, .35, .25), ssss=.08, bump=[(5, .03, 1), (45, .004, 3)]),
        'vinyl': lambda: pbr('Vinyl', rough=.3, coat=.8, coatr=.08, sss=.12, sssr=(.5, .3, .2), ssss=.06),
        'mochi': lambda: pbr('Mochi', rough=.48, sss=.45, sssr=(1, .5, .42), ssss=.1, sheen=.25, bump=[(120, .002, 2)]),
        'flock': lambda: pbr('Flocked', rough=1, sheen=.8, sheenr=.4, bump=[(160, .004, 2)]),
    }[kind]()

def fibre(name='Fibre', sheen=.2, glow=0):
    m = pbr(name, rough=.7, spec=.25, sheen=sheen)
    if glow:   # stands in for light scattering through pale fur
        b = next(n for n in m.node_tree.nodes if n.type == 'BSDF_PRINCIPLED'); a = next(n for n in m.node_tree.nodes if n.type == 'ATTRIBUTE'); m.node_tree.links.new(a.outputs['Color'], b.inputs['Emission Color']); b.inputs['Emission Strength'].default_value = glow
    return m
