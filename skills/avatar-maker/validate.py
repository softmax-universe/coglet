#!/usr/bin/env python3
"""Offline avatar-pack v1 inspection. Never loads a renderer or executes pack code."""
import argparse
import itertools
import json
import math
import re
import stat
import struct
import zlib
from pathlib import Path

MAX_JSON = 1 << 20
MAX_FILE = 16 << 20
MAX_RAW = 32 << 20
MAX_PACK = 64 << 20
ID = re.compile(r"[a-z][a-z0-9-]{0,47}\Z")
COLOR = re.compile(r"#[0-9a-fA-F]{6}\Z")
ROLES = ['main', 'light', 'inner', 'pad', 'belly', 'muzzle', 'ear', 'arm', 'foot', 'outfit', 'trim', 'trim2', 'stitch', 'nose', 'brow', 'lid', 'lash', 'iris', 'white', 'blush', 'mouth', 'tongue', 'bg']
NODES = (['world', 'body', 'head', 'earR', 'earL', 'arm1R', 'arm2R', 'arm1L', 'arm2L', 'footR', 'footL', 'muzzle', 'tongue']
         + [n + side for side in ('R', 'L') for n in ['eye', 'ball', 'lidU', 'lidD', 'lashU', 'lashD', 'glint', 'brow', 'cheek', 'arch', 'arcb']]
         + ['sway0', 'sway1'])
CHANNELS = set(['b_pitch', 'b_yaw', 'b_tilt', 'b_sq', 'b_z', 'b_x', 'h_pitch', 'h_yaw', 'h_tilt', 'h_fwd', 'h_sq', 'gx', 'gy', 'wide', 'ch', 'hap', 'hapL', 'hapR', 'lid', 'lidL', 'lidR', 'blink', 'eL', 'eR', 'brLz', 'brRz', 'brLa', 'brRa', 'fL', 'fR', 'xmagL', 'xmagR', 'x_look', 'x_mug', 'xeye', 'blep', 'pencil']
               + ['m_' + x for x in ['open', 'O', 'wide', 'grin', 'flat', 'side', 'oo', 'tiny']]
               + ['a' + s + x for s in 'RL' for x in ('x', 'y', 'z', 'hx', 'hy', 'hz', 'w')]
               + ['p' + s + x for s in 'RL' for x in 'xyz'])


class Invalid(ValueError):
    pass


def need(ok, message):
    if not ok:
        raise Invalid(message)


def obj(value, required, optional=()):
    need(isinstance(value, dict), 'expected object')
    need(set(required) <= value.keys() <= set(required) | set(optional), 'unknown or missing fields')
    return value


def number(v, lo=-10000, hi=10000):
    need(type(v) in (int, float) and math.isfinite(v) and lo <= v <= hi, 'number outside limits')
    return v


def integer(v, lo, hi):
    need(type(v) is int and lo <= v <= hi, 'integer outside limits')
    return v


def vector(v, n=3, lo=-10000, hi=10000):
    need(isinstance(v, list) and len(v) == n, 'vector length')
    for x in v:
        number(x, lo, hi)
    return v


def ident(v):
    need(isinstance(v, str) and ID.fullmatch(v), 'invalid identifier')
    return v


def text(v):
    need(isinstance(v, str) and len(v) <= 512 and all(ord(c) >= 32 for c in v), 'invalid text')
    need(not re.search(r'(?i)(://|www\.|data:|javascript:|file:)', v), 'external link')


def pairs(items):
    out = {}
    for k, v in items:
        need(k not in out, 'duplicate JSON key')
        out[k] = v
    return out


def json_data(data):
    need(len(data) <= MAX_JSON, 'JSON too large')
    try:
        value = json.loads(data, object_pairs_hook=pairs,
                           parse_constant=lambda _: (_ for _ in ()).throw(Invalid('nonfinite JSON')))
    except (ValueError, UnicodeError, RecursionError) as e:
        raise Invalid('malformed JSON') from e

    def walk(v, depth=0):
        need(depth <= 24, 'JSON nesting')
        if isinstance(v, dict):
            for k, x in v.items():
                text(k)
                walk(x, depth + 1)
        elif isinstance(v, list):
            need(len(v) <= 65536, 'array too large')
            for x in v:
                walk(x, depth + 1)
        elif isinstance(v, str):
            text(v)
        elif type(v) in (int, float):
            number(v, -1e9, 1e9)
    walk(value)
    return value


def read_file(p, limit):
    need(p.is_file() and not p.is_symlink(), 'not a regular file')
    with p.open('rb') as f:
        data = f.read(limit + 1)
    need(len(data) <= limit, 'file too large')
    return data


def bear(path):
    """Check BEA1 layout and mesh references; not a production renderer admission API."""
    d = read_file(path, MAX_FILE)
    need(len(d) >= 16 and d[:4] == b'BEA1', 'BEA1 magic')
    jn, zn, rn = struct.unpack_from('<III', d, 4)
    need(0 < jn <= MAX_JSON and 0 < zn <= MAX_FILE and 0 < rn <= MAX_RAW, 'BEA1 limits')
    need(len(d) == 16 + jn + zn, 'BEA1 length/trailing bytes')
    h = json_data(d[16:16 + jn])
    try:
        dec = zlib.decompressobj(-15)
        raw = dec.decompress(d[16 + jn:], rn + 1)
        need(len(raw) == rn and dec.eof and not dec.unused_data and not dec.unconsumed_tail, 'deflate length/stream')
    except zlib.error as e:
        raise Invalid('damaged deflate') from e
    obj(h, ['version', 'num', 'name', 'personality', 'kind', 'roles', 'nodes', 'verts', 'index', 'tex', 'morph', 'palette', 'underEye', 'points', 'sway', 'skipProps', 'rig', 'eye', 'brow', 'arcs', 'mouth', 'cheeks', 'camera', 'look', 'fur', 'blobs'])
    need(h['version'] == 1 and type(h['version']) is int, 'BEA1 version')
    need(h['nodes'] == NODES and h['roles'] == ROLES, 'unsupported rig/roles')
    for k in ('name', 'personality', 'kind'):
        text(h[k])
    integer(h['num'], 1, 10000)
    nv = integer(h['verts'], 1, 200000)
    w = integer(h['tex'], 1, 2048)
    need(w & (w - 1) == 0, 'texture power of two')
    need(set(h['palette']) == set(ROLES), 'palette roles')
    for c in h['palette'].values():
        need(isinstance(c, str) and COLOR.fullmatch(c), 'palette color')
    need(h['underEye'] in ROLES, 'underEye')
    obj(h['blobs'], ['vertices', 'indices', 'morph', 'texture'])
    blobs, spans = {}, []
    for k, span in h['blobs'].items():
        need(isinstance(span, list) and len(span) == 2, 'blob span')
        a, n = [integer(x, 0, rn) for x in span]
        need(a + n <= rn, 'blob bounds')
        blobs[k] = raw[a:a + n]
        spans.append((a, a + n))
    spans.sort()
    need(spans[0][0] == 0 and spans[-1][1] == rn, 'blob coverage')
    for a, b in itertools.pairwise(spans):
        need(a[1] <= b[0] <= a[1] + 15 and not any(raw[a[1]:b[0]]), 'blob overlap/padding')
    need(len(blobs['vertices']) == nv * 36 and len(blobs['texture']) == w * w * 4, 'mesh/texture layout')
    ni = len(blobs['indices']) // 4
    need(len(blobs['indices']) % 12 == 0, 'triangle layout')
    for (i,) in struct.iter_unpack('<I', blobs['indices']):
        need(i < nv, 'index outside vertices')
    for row in struct.iter_unpack('<3f4b2H4B4B2e4B', blobs['vertices']):
        for v in row[:3] + row[17:19]:
            number(v, -1e6, 1e6)
        need(row[9] < len(NODES) and row[13] < len(ROLES) and row[14] < len(ROLES), 'vertex node/role')
    for name, span in h['index'].items():
        need(name in ('base', 'eye', 'fur', 'shell'), 'draw group')
        vector(span, 2, 0, ni)
        need(all(type(x) is int for x in span) and sum(span) <= ni and all(x % 3 == 0 for x in span), 'draw range')
    m = obj(h['morph'], ['first', 'count', 'keys'])
    first, count = integer(m['first'], 0, nv), integer(m['count'], 0, nv)
    need(first + count <= nv and m['keys'] == ['open', 'O', 'wide', 'grin', 'flat', 'side', 'oo', 'tiny'], 'morph range/keys')
    need(len(blobs['morph']) == count * 8 * 16, 'morph size')
    for (v,) in struct.iter_unpack('<e', blobs['morph']):
        number(v, -1e6, 1e6)
    need(isinstance(h['points'], dict) and len(h['points']) <= 128, 'points')
    for name, p in h['points'].items():
        need(isinstance(name, str) and len(p) == 2 and p[0] in ('world', 'body', 'head', 'top', 'none', 'pawR'), 'point space')
        vector(p[1])
    from header import check
    check(h, obj, need, vector, number, integer)
    for s in h['sway']:
        need(all(d[0] in CHANNELS for d in s['drive']), 'drive channel')
    for k in ('rim', 'fill'):
        need(isinstance(h['look'][k], str) and COLOR.fullmatch(h['look'][k]), 'lighting color')
    return h


def colors(c):
    obj(c, ['id', 'roles'])
    ident(c['id'])
    need(isinstance(c['roles'], dict) and set(c['roles']) <= set(ROLES), 'color roles')
    for v in c['roles'].values():
        need(isinstance(v, str) and COLOR.fullmatch(v), 'color')


def behavior(b):
    obj(b, ['id', 'length', 'loop', 'keys'])
    ident(b['id'])
    length = number(b['length'], 0.1, 60)
    need(type(b['loop']) is bool and isinstance(b['keys'], dict) and len(b['keys']) <= 64, 'behavior fields')
    for channel, keys in b['keys'].items():
        need(channel in CHANNELS and isinstance(keys, list) and 1 <= len(keys) <= 256, 'channel/key limit')
        last = -1
        for key in keys:
            vector(key, 2)
            t, v = key
            need(last < t <= length and t >= 0, 'key order/time')
            number(v, 0.3 if channel in ('b_sq', 'h_sq') else -180, 3 if channel in ('b_sq', 'h_sq') else 180)
            last = t


def outfit(o, avatars):
    obj(o, ['id', 'point', 'vertices', 'triangles', 'role', 'fits'])
    ident(o['id'])
    need(o['point'] in ('chest', 'headc', 'hip') and o['role'] in ROLES, 'outfit attachment/role')
    vs, ts = o['vertices'], o['triangles']
    need(isinstance(vs, list) and 3 <= len(vs) <= 4096 and isinstance(ts, list) and 1 <= len(ts) <= 8192, 'outfit mesh limits')
    for v in vs:
        vector(v, lo=-4, hi=4)
    for t in ts:
        need(isinstance(t, list) and len(t) == 3 and len(set(t)) == 3, 'triangle')
        for i in t:
            integer(i, 0, len(vs) - 1)
    need(isinstance(o['fits'], dict) and set(o['fits']) <= avatars.keys(), 'fit avatar')
    for aid, f in o['fits'].items():
        obj(f, ['offset', 'scale'])
        need(o['point'] in avatars[aid]['points'], 'missing attachment')
        vector(f['offset'], lo=-4, hi=4)
        vector(f['scale'], lo=0.01, hi=4)


def validate(root):
    root = Path(root)
    need(root.is_dir() and not root.is_symlink(), 'pack directory')
    total, files = 0, set()
    for p in root.rglob('*'):
        mode = p.lstat().st_mode
        need(stat.S_ISREG(mode) or stat.S_ISDIR(mode), 'symlink/special file')
        need(len(p.relative_to(root).parts) <= 2, 'directory depth')
        if p.is_file():
            need(not mode & 0o111, 'executable file')
            total += p.stat().st_size
            files.add(p.relative_to(root).as_posix())
        need(total <= MAX_PACK and len(files) <= 32, 'pack limits')
    m = json_data(read_file(root / 'pack.json', MAX_JSON))
    obj(m, ['version', 'id', 'avatars', 'styles', 'colors', 'behaviors', 'outfits', 'choice'])
    need(type(m['version']) is int and m['version'] == 1, 'pack version')
    ident(m['id'])
    avatars, expected = {}, {'pack.json'}
    need(isinstance(m['avatars'], list) and 1 <= len(m['avatars']) <= 10, 'avatar limit')
    for a in m['avatars']:
        obj(a, ['id', 'file', 'profile'])
        aid = ident(a['id'])
        need(aid not in avatars and a['profile'] == 'bearkit-1', 'duplicate avatar/profile')
        need(a['file'] == aid + '.bear', 'local bear filename')
        expected.add(a['file'])
        avatars[aid] = bear(root / a['file'])
    need(files == expected, 'unlisted or missing file (no code, shaders or links)')
    catalogs = {'avatars': set(avatars)}
    for key, check in [('styles', None), ('colors', colors), ('behaviors', behavior), ('outfits', None)]:
        items = m[key]
        need(isinstance(items, list) and len(items) <= 32, 'part limit')
        ids = set()
        for item in items:
            need(isinstance(item, dict), 'part object')
            iid = ident(item.get('id'))
            need(iid not in ids and iid not in ('original', 'idle', 'none'), 'duplicate/reserved part')
            ids.add(iid)
            if check:
                check(item)
            elif key == 'styles':
                obj(item, ['id', 'kind'])
                need(item['kind'] in ('plush', 'clay'), 'style kind')
            else:
                outfit(item, avatars)
        catalogs[key] = ids | {{"styles": 'original', "colors": 'original', "behaviors": 'idle', "outfits": 'none'}[key]}
    choice = obj(m['choice'], ['avatar', 'style', 'colors', 'behavior', 'outfit'])
    for singular, plural in [('avatar', 'avatars'), ('style', 'styles'), ('colors', 'colors'), ('behavior', 'behaviors'), ('outfit', 'outfits')]:
        need(isinstance(choice[singular], str) and choice[singular] in catalogs[plural], 'unresolved choice')
    if choice['outfit'] != 'none':
        selected = next(o for o in m['outfits'] if o['id'] == choice['outfit'])
        need(choice['avatar'] in selected['fits'], 'choice has no outfit fit')
    return m


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('path', type=Path)
    parser.add_argument('--bear', action='store_true', help='inspect one existing BEA1 avatar')
    args = parser.parse_args()
    try:
        (bear if args.bear else validate)(args.path)
    except (Invalid, OSError, TypeError, KeyError, IndexError, RecursionError, struct.error) as e:
        parser.exit(1, f'invalid: {e}\n')
    print('valid offline data (not renderer qualification)')


if __name__ == '__main__':
    main()
