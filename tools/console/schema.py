"""Application-only topology document validation. Not a runtime wire schema."""
import json
import math
from typing import Any, cast

MAX_BYTES = 1_000_000
KINDS = {'world', 'device', 'runtime', 'surface', 'coglet', 'assembly'}
CHILDREN = {'world': {'device', 'assembly'}, 'device': {'runtime', 'surface'},
            'runtime': {'coglet'}, 'assembly': {'assembly', 'coglet', 'surface'},
            'surface': set(), 'coglet': set()}


def validate(data: Any):
    def require(ok, message):
        if not ok:
            raise ValueError(message)
    def number(v):
        return type(v) in (int, float) and math.isfinite(v) and abs(v) <= 100000
    require(type(data) is dict, 'document must be an object')
    def walk(v, depth=0):
        require(depth <= 24, 'document too deep')
        if isinstance(v, str):
            require(len(v) <= 4096, 'text exceeds 4096 characters')
        elif type(v) in (int, float):
            require(abs(v) <= 1e15 and math.isfinite(v), 'invalid numeric value')
        elif isinstance(v, (list, dict)):
            require(len(v) <= 4000, 'collection too large')
            for key, item in (v.items() if isinstance(v, dict) else enumerate(v)):
                if isinstance(key, str):
                    require(len(key) <= 128, 'key too long')
                walk(item, depth + 1)
        else:
            require(v is None or type(v) is bool, 'invalid JSON value')
    walk(data)
    require(type(data.get('schemaVersion')) is int and data['schemaVersion'] == 1, 'schemaVersion must be 1')
    require('title' not in data or type(data['title']) is str, 'title must be text')
    nodes, edges = data.get('nodes'), data.get('edges')
    require(type(nodes) is list and 0 < len(nodes) <= 500, 'nodes: expected 1–500 entries')
    require(type(edges) is list and len(edges) <= 1500, 'edges: expected 0–1500 entries')
    nodes = cast(list[dict[str, Any]], nodes)
    edges = cast(list[dict[str, Any]], edges)
    ids = set()
    def identity(item):
        require(type(item) is dict, 'entry must be an object')
        id_ = item.get('id')
        require(type(id_) is str and 0 < len(id_) <= 128 and id_ not in ids, 'IDs must be nonempty and globally unique')
        ids.add(id_)
    for n in nodes:
        identity(n)
        require(type(n.get('kind')) is str and n['kind'] in KINDS and type(n.get('label')) is str and bool(n['label']), 'node kind/label required')
        require('description' not in n or type(n['description']) is str, 'description must be text')
        if 'preview' in n:
            require(type(n['preview']) is dict, 'preview must be an object')
            require(all(k not in n['preview'] or type(n['preview'][k]) is str for k in ('caption', 'expression')), 'preview caption/expression must be text')
        require(type(n.get('children')) is list and all(type(x) is str for x in n['children']) and len(set(n['children'])) == len(n['children']), 'children must be unique ID references')
        require(type(n.get('position')) is dict and all(number(n['position'].get(k)) for k in ('x', 'y')), 'node position invalid')
        require(n.get('visual', 'card') in ('card', 'mac', 'phone', 'dog', 'hub', 'mini'), 'unknown visual kind')
        require(n.get('status', 'unknown') in ('running', 'stopped', 'unknown'), 'invalid status')
        require(n.get('connection', 'unknown') in ('connected', 'disconnected', 'unknown'), 'invalid connection')
    index = {n['id']: n for n in nodes}
    require(type(data.get('root')) is str and data['root'] in index and index[data['root']]['kind'] == 'world', 'root must reference a world')
    parents = {id_: [] for id_ in index}
    for n in nodes:
        for child in n['children']:
            require(child in index and index[child]['kind'] in CHILDREN[n['kind']], 'invalid containment reference/type')
            parents[child].append(n)
    colors = {}
    def visit(id_):
        require(colors.get(id_) != 1, 'containment cycle')
        if colors.get(id_) == 2:
            return
        colors[id_] = 1
        for child in index[id_]['children']:
            visit(child)
        colors[id_] = 2
    for id_ in index:
        visit(id_)
    for n in nodes:
        physical = [p for p in parents[n['id']] if p['kind'] != 'assembly']
        if n['kind'] in {'device', 'runtime', 'surface', 'coglet'}:
            expected = {'device': 'world', 'runtime': 'device', 'surface': 'device', 'coglet': 'runtime'}[n['kind']]
            require(len(physical) == 1 and physical[0]['kind'] == expected, 'each physical node needs exactly one physical owner')
        if n['kind'] == 'assembly':
            require(bool(parents[n['id']]), 'assembly needs a parent')
    for e in edges:
        identity(e)
        require(type(e.get('source')) is str and type(e.get('target')) is str and e['source'] in index and e['target'] in index, 'edge reference missing')
        require('label' not in e or type(e['label']) is str, 'edge label must be text')
        require(e.get('flow', 'unknown') in ('active', 'idle', 'unknown'), 'invalid edge flow')
    p = cast(dict[str, Any], data.get('presence'))
    require(type(p) is dict and type(p.get('known')) is bool, 'presence.known required')
    require(type(p.get('present')) is list and all(type(x) is str for x in p['present']), 'presence.present must be IDs')
    require(len(set(p['present'])) == len(p['present']), 'duplicate presence')
    require(type(p.get('limit')) is int and 0 <= p['limit'] <= 255 and len(p['present']) <= p['limit'], 'presence limit exceeded')
    require('attention' in p and (p.get('attention') is None or (type(p.get('attention')) is str and p['attention'] in index and index[p['attention']]['kind'] == 'coglet')), 'attention must be coglet or null')
    require(not p['known'] or p['attention'] is not None, 'known presence requires attention')
    require(p.get('attention') not in p['present'] and all(x in index and index[x]['kind'] == 'coglet' for x in p['present']), 'explicit presence must contain coglets, excluding attention')
    layout = cast(dict[str, Any], data.get('layout'))
    require(type(layout) is dict and type(layout.get('regions')) is list and len(layout['regions']) <= 100, 'layout.regions required, max 100')
    layout['regions'] = cast(list[dict[str, Any]], layout['regions'])
    for r in layout['regions']:
        identity(r)
        require(type(r.get('node')) is str and r['node'] in index and all(number(r.get(k)) for k in ('x', 'y')), 'invalid region reference/position')
    for r in layout['regions']:
        require(r.get('parent') is None or (type(r['parent']) is str and any(q['id'] == r['parent'] for q in layout['regions'])), 'region parent missing')
        seen = {r['id']}
        cursor = r
        while cursor.get('parent'):
            require(cursor['parent'] not in seen, 'region parent cycle')
            seen.add(cursor['parent'])
            cursor = next(q for q in layout['regions'] if q['id'] == cursor['parent'])
    return data


def strict(raw):
    """JSON loader refusing duplicate keys and NaN/Infinity constants."""
    def pairs(items):
        result = {}
        for key, value in items:
            if key in result:
                raise ValueError('duplicate JSON key')
            result[key] = value
        return result
    def constant(_):
        raise ValueError('nonfinite JSON number')
    return json.loads(raw, object_pairs_hook=pairs, parse_constant=constant)


def parse(raw):
    if len(raw) > MAX_BYTES:
        raise ValueError('file exceeds 1,000,000 bytes')
    return validate(strict(raw))
