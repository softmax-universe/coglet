"""The bear-specific numeric rig profile, separate from container framing."""


def check(h, obj, need, vector, number, integer):
    def fields(v, scalar=(), triples=(), optional=()):
        obj(v, list(scalar) + list(triples), optional)
        for k in scalar:
            number(v[k])
        for k in triples:
            vector(v[k])

    r = h['rig']
    fields(r, ['top', 'bz', 'swing', 'headP', 'fur'],
           ['neck', 'hc', 'earR', 'earL', 'foot', 'headR', 'bodyR', 'muzzleC', 'muzzleR', 'footR', 'footC'], ['arm'])
    fields(r['arm'], ['len', 'paw'], ['sh'])
    for k in ('headR', 'bodyR', 'muzzleR', 'footR'):
        need(all(v > 0 for v in r[k]), 'positive rig radii')
    need(r['arm']['len'] > 0 and r['arm']['paw'] > 0 and r['headP'] > 0, 'positive arm/head')
    e = h['eye']
    fields(e, ['x', 'z', 'sink', 'out', 'flat', 'slide', 'roll', 'ri', 'rp'], ['r'], ['grid', 'front'])
    vector(e['grid'], len(e['grid']))
    need(2 <= len(e['grid']) <= 32 and all(a < b for a, b in zip(e['grid'], e['grid'][1:])), 'eye grid')
    step = e['grid'][1] - e['grid'][0]
    need(all(abs(b - a - step) < 1e-6 for a, b in zip(e['grid'], e['grid'][1:])), 'uniform eye grid')
    need(all(v > 0 for v in e['r']), 'eye radii')
    b = h['brow']
    fields(b, ['h', 'ang', 'out', 'z0', 'z1'], optional=['front'])
    need(b['z1'] > b['z0'], 'brow extent')
    for table, size in [(e['front'], len(e['grid']) ** 2), (b['front'], None)]:
        need(isinstance(table, list) and len(table) == 2, 'front sides')
        for side in table:
            need(isinstance(side, list) and (len(side) == size if size else 2 <= len(side) <= 256), 'front samples')
            for row in side:
                vector(row, 6)
                need(sum(x*x for x in row[3:]) > 1e-12, 'front normal')
    obj(h['arcs'], ['hR', 'hL', 'bR', 'bL'])
    for v in h['arcs'].values():
        vector(v)
    fields(h['mouth'], ['depth', 'tz'])
    fields(h['camera'], ['headroom', 'minw'])
    need(h['camera']['minw'] > 0, 'camera width')
    fields(h['look'], ['bgk', 'ambient', 'light'], optional=['rim', 'fill'])
    obj(h['fur'], [], ['len', 'rad', 'bend', 'tone', 'gain', 'n', 'clump', 'comb'])
    for k, v in h['fur'].items():
        if k in ('n', 'clump'):
            integer(v, 0, 200000 if k == 'n' else 20000)
        else:
            number(v, 0, 100)
    need(isinstance(h['cheeks'], list) and len(h['cheeks']) <= 2, 'cheeks')
    for c in h['cheeks']:
        fields(c, triples=['at', 'n', 'rot'])
    need(isinstance(h['sway'], list) and len(h['sway']) <= 2, 'sway count')
    for s in h['sway']:
        obj(s, ['pivot', 'rot', 'parent', 'drive'])
        vector(s['pivot'])
        vector(s['rot'], 4)
        need(s['parent'] in h['nodes'], 'sway parent')
        need(isinstance(s['drive'], list) and len(s['drive']) <= 32, 'drive count')
        for d in s['drive']:
            need(isinstance(d, list) and len(d) == 3 and isinstance(d[0], str), 'drive')
            integer(d[1], 0, 2)
            number(d[2], -180, 180)
    need(isinstance(h['skipProps'], list) and len(h['skipProps']) <= 128 and all(isinstance(x, str) for x in h['skipProps']), 'skipProps')
