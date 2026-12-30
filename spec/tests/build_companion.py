#!/usr/bin/env python3
"""ADR-0049 companion adapter contracts: schemas, golden fixtures and catalogs.

Source of truth is spec/messages/{screen,overlay,browser,mcp,macos}.cddl. This
builder emits, deterministically:

- spec/messages/<family>.schema.json (closed JSON Schema 2020-12 defs);
- spec/fixtures/<family>/cases.json (golden positives with cbor_hex, closed
  negatives: floats, unknown/missing fields, out-of-range milli coordinates,
  oversize text/arrays, unknown enum values);
- spec/catalogs/<family>.catalog.v1.json and a separately
  reviewed <family>.catalog.v1.sha256 pin (ADR-0022 local catalog v1, one
  namespace per artifact).

Frozen spec-v0 (bindings.json/bindings.md/conventions.md/abi.md, surface-0.1
fixtures) is never read for writing. Language bindings come from codegen/run.
"""
import argparse
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import sys

import cbor2

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'codegen'))
from cddl import parse  # noqa: E402

CATALOGS = 'spec/catalogs'
FAMILIES = ('screen', 'overlay', 'browser', 'mcp', 'macos')
U64 = 18446744073709551615

# operation -> (entry, direction, input rule, output rule | None, resources)
BINDINGS = {
    'screen': {
        'entries': {'screen.perception': []},
        'operations': {
            'screen.active_window': ('screen.perception', 'read', 'screen-empty', 'screen-active-window', []),
            'screen.capture': ('screen.perception', 'action', 'screen-capture-args', 'screen-capture-result', []),
            'screen.document': ('screen.perception', 'action', 'screen-document-args', 'screen-document-result', []),
            'screen.frame_ready': ('screen.perception', 'event', 'screen-frame-ready', None, []),
            'screen.revoked': ('screen.perception', 'event', 'screen-revoked', None, []),
        },
    },
    'overlay': {
        'entries': {'overlay.control': ['overlay.surface']},
        'operations': {
            'overlay.state': ('overlay.control', 'read', 'overlay-empty', 'overlay-state-result', []),
            'overlay.point': ('overlay.control', 'action', 'overlay-point', 'overlay-empty', ['overlay.surface']),
            'overlay.highlight': ('overlay.control', 'action', 'overlay-highlight', 'overlay-empty', ['overlay.surface']),
            'overlay.card': ('overlay.control', 'action', 'overlay-card', 'overlay-empty', ['overlay.surface']),
            'overlay.image': ('overlay.control', 'action', 'overlay-image', 'overlay-empty', ['overlay.surface']),
            'overlay.sketch': ('overlay.control', 'action', 'overlay-sketch', 'overlay-parts-result', ['overlay.surface']),
            'overlay.figure': ('overlay.control', 'action', 'overlay-figure', 'overlay-parts-result', ['overlay.surface']),
            'overlay.edit': ('overlay.control', 'action', 'overlay-edit', 'overlay-empty', ['overlay.surface']),
            'overlay.pause': ('overlay.control', 'action', 'overlay-target', 'overlay-empty', ['overlay.surface']),
            'overlay.resume': ('overlay.control', 'action', 'overlay-target', 'overlay-empty', ['overlay.surface']),
            'overlay.clear': ('overlay.control', 'action', 'overlay-target', 'overlay-empty', ['overlay.surface']),
            'overlay.action': ('overlay.control', 'event', 'overlay-action', None, []),
            'overlay.dismissed': ('overlay.control', 'event', 'overlay-dismissed', None, []),
        },
    },
    'browser': {
        'entries': {'browser.control': [], 'browser.sensitive': [], 'browser.history': [], 'browser.cookies': []},
        'operations': {
            'browser.tabs': ('browser.control', 'read', 'browser-empty', 'browser-tabs-result', []),
            'browser.open': ('browser.control', 'action', 'browser-open', 'browser-snapshot-result', []),
            'browser.snapshot': ('browser.control', 'action', 'browser-snapshot-args', 'browser-snapshot-result', []),
            'browser.extract': ('browser.control', 'action', 'browser-extract-args', 'browser-extract-result', []),
            'browser.query': ('browser.control', 'action', 'browser-query-args', 'browser-query-result', []),
            'browser.edit': ('browser.control', 'action', 'browser-edit-args', 'browser-edit-result', []),
            'browser.kept': ('browser.control', 'action', 'browser-kept-args', 'browser-kept-result', []),
            'browser.batch': ('browser.control', 'action', 'browser-batch', 'browser-batch-result', []),

            'browser.screenshot': ('browser.control', 'action', 'browser-screenshot', 'browser-screenshot-result', []),
            'browser.keep': ('browser.control', 'action', 'browser-keep', 'browser-empty', []),
            'browser.close': ('browser.control', 'action', 'browser-tab', 'browser-empty', []),
            'browser.commit': ('browser.sensitive', 'action', 'browser-commit', 'browser-commit-result', []),
            'browser.downloads': ('browser.control', 'action', 'browser-empty', 'browser-downloads-result', []),
            'browser.bookmarks': ('browser.control', 'action', 'browser-bookmarks-args', 'browser-bookmarks-result', []),
            'browser.history': ('browser.history', 'action', 'browser-history-args', 'browser-history-result', []),
            'browser.cookies': ('browser.cookies', 'action', 'browser-cookies-args', 'browser-cookies-result', []),
            'browser.navigated': ('browser.control', 'event', 'browser-navigated', None, []),
            'browser.stopped': ('browser.control', 'event', 'browser-stopped', None, []),
        },
    },
    'mcp': {
        'entries': {'mcp.bridge': [], 'mcp.write': []},
        'operations': {
            'mcp.catalog': ('mcp.bridge', 'read', 'mcp-catalog-args', 'mcp-catalog-result', []),
            'mcp.accounts': ('mcp.bridge', 'read', 'mcp-empty', 'mcp-accounts-result', []),
            'mcp.call': ('mcp.bridge', 'action', 'mcp-call', 'mcp-call-result', []),
            'mcp.write_call': ('mcp.write', 'action', 'mcp-write-call', 'mcp-call-result', []),
            'mcp.catalog_changed': ('mcp.bridge', 'event', 'mcp-catalog-changed', None, []),
        },
    },
    'macos': {
        'entries': {'macos.automation': [], 'macos.step': ['macos.gui']},
        'operations': {
            'macos.apps': ('macos.automation', 'read', 'macos-empty', 'macos-apps-result', []),
            'macos.script': ('macos.automation', 'action', 'macos-script', 'macos-script-result', []),
            'macos.open_file': ('macos.automation', 'action', 'macos-open-file', 'macos-open-file-result', []),
            'macos.step': ('macos.step', 'action', 'macos-step-args', 'macos-empty', ['macos.gui']),
            'macos.interrupted': ('macos.step', 'event', 'macos-interrupted', None, []),
        },
    },
}


def base(family):
    return f'https://softmax.com/schemas/{family}/v1#'


def rules_for(family):
    return parse((ROOT / f'spec/messages/{family}.cddl').read_text())


def dump(value, indent=2):
    return json.dumps(value, indent=indent, separators=(',', ':') if indent is None else None, ensure_ascii=False, sort_keys=True) + '\n'


def json_node(n):
    """Closed IR -> JSON Schema. Text bounds follow the spec/messages convention
    (min/maxLength); profile CDDL .size counts UTF-8 bytes and stays authoritative."""
    op = n['op']
    if op == 'ref': return {'$ref': '#/$defs/' + n['name']}
    if op == 'literal': return {'const': n['value']}
    if op == 'primitive': return {'type': {'tstr': 'string', 'bool': 'boolean', 'null': 'null'}[n['name']]}
    if op == 'range': return {'type': 'integer', 'minimum': n['min'], 'maximum': n['max']}
    if op == 'size': return {'type': 'string', 'minLength': n['min'], 'maxLength': n['max']}
    if op == 'regexp':
        # ECMA/Python `$` also matches before a trailing LF; anchor at true end
        # of text like spec/messages/common.schema.json (schema_lint guard).
        pattern = n['pattern']
        if pattern.endswith('$'): pattern = pattern[:-1] + r'(?![\s\S])'
        return {'type': 'string', 'pattern': pattern}
    if op == 'union': return {'anyOf': [json_node(x) for x in n['items']]}
    if op == 'intersection': return {'allOf': [json_node(x) for x in n['items']]}
    if op == 'array': return {'type': 'array', 'items': json_node(n['item']), 'minItems': n['min'], 'maxItems': n['max']}
    if op == 'record':
        assert set(n) == {'op', 'fields'}, 'open records forbidden'
        return {'type': 'object', 'properties': {f['name']: json_node(f['type']) for f in n['fields']},
                'required': [f['name'] for f in n['fields'] if not f['optional']], 'additionalProperties': False}
    raise ValueError('unsupported companion IR node: ' + op)


def schema(family, rules):
    return {'$schema': 'https://json-schema.org/draft/2020-12/schema',
            '$id': f'https://coglet.dev/spec/messages/{family}.schema.json',
            '$ref': '#/$defs/' + family,
            '$defs': {k: json_node(v) for k, v in rules.items()}}


def catalog(family, rules):
    spec = BINDINGS[family]
    operations, schemas = {}, {}
    for name, (entry, direction, inp, out, resources) in spec['operations'].items():
        record = {'entry': entry, 'direction': direction, 'input': base(family) + inp,
                  'resources': list(resources), 'single_owner': True}
        schemas[base(family) + inp] = inp
        if out:
            record['output'] = base(family) + out
            schemas[base(family) + out] = out
        operations[name] = record
    # Only rules reachable from a binding are pinned; the CDDL root union is a
    # codegen convenience, not a catalog contract.
    keep, todo = set(), list(schemas.values())
    while todo:
        rule = todo.pop()
        if rule in keep: continue
        keep.add(rule)
        def walk(n):
            if n['op'] == 'ref': todo.append(n['name'])
            for f in n.get('fields', []): walk(f['type'])
            for x in n.get('items', []): walk(x)
            if 'item' in n: walk(n['item'])
        walk(rules[rule])
    return {'version': 1, 'namespace': family, 'entries': spec['entries'], 'schemas': schemas,
            'rules': {k: rules[k] for k in sorted(keep)}, 'operations': operations}


def sample(rules, n):
    op = n['op']
    if op == 'ref': return sample(rules, rules[n['name']])
    if op == 'literal': return n['value']
    if op == 'primitive': return {'tstr': 'x', 'bool': False, 'null': None}[n['name']]
    if op == 'range': return min(max(0, n['min']), n['max'])
    if op == 'size': return 'x' * max(1, n['min']) if n['max'] else ''
    if op == 'regexp': return '0' * (64 if '{64}' in n['pattern'] else 32)
    if op == 'union': return sample(rules, n['items'][0])
    if op == 'array': return [sample(rules, n['item']) for _ in range(max(1, n['min']) if n['max'] else 0)]
    if op == 'record': return {f['name']: sample(rules, f['type']) for f in n['fields']}
    if op == 'intersection':
        for kind in ('regexp', 'size'):
            for x in n['items']:
                if x['op'] == kind: return sample(rules, x)
        return sample(rules, n['items'][0])
    raise ValueError(op)


def minimal(rules, n):
    if n['op'] == 'ref': return minimal(rules, rules[n['name']])
    if n['op'] == 'record': return {f['name']: sample(rules, f['type']) for f in n['fields'] if not f['optional']}
    return sample(rules, n)


def fixtures(family, rules):
    out = []
    def add(name, rule, valid, value):
        assert rule in rules, rule
        case = {'name': f'{family}-{name}', 'type': rule, 'valid': valid, 'value': value}
        if valid:
            case['cbor_hex'] = cbor2.dumps(value, canonical=True).hex()
        out.append(case)
    for rule, node in rules.items():
        if rule == family: continue
        branches = node['items'] if node['op'] == 'union' else [node]
        for i, branch in enumerate(branches):
            full = sample(rules, branch)
            add(f'{rule}-full-{i}', rule, True, full)
            if isinstance(full, dict):
                least = minimal(rules, branch)
                if least != full: add(f'{rule}-minimal-{i}', rule, True, least)
                add(f'{rule}-unknown-field-{i}', rule, False, dict(full, unknown_field='no'))
                target = branch
                while target['op'] == 'ref': target = rules[target['name']]
                required = [f['name'] for f in target.get('fields', []) if not f['optional']]
                for key in required:
                    if key in full:
                        missing = deepcopy(full); del missing[key]
<<<<<<< 3d4e399ec159f506c96ce91fd497dfc4941850c2
                        # Removing a targeted-undo selector yields valid legacy
                        # undo-all; it is a compatibility positive, not a negative.
                        legacy_undo = (family == 'browser' and rule == 'browser-edit'
                                       and key in ('change_id', 'label')
                                       and missing == {'kind': 'undo'})
                        add(f'{rule}-missing-{i}-{key}', rule, legacy_undo, missing)
=======
                        # Without `report`, a reporting hide is the plain hide step.
                        plain_hide = missing == {'kind': 'hide'}
                        add(f'{rule}-missing-{i}-{key}', rule, plain_hide, missing)
>>>>>>> 9316f1df03253d80cacc9c63ebfc1e385761c262
    # Every top-level root union accepts each operation payload rule.
    for member in rules[family]['items']:
        add(f'root-{member["name"]}', family, True, sample(rules, member))

    def over(rule, mutate, label):
        value = sample(rules, rules[rule]); mutate(value); add(label, rule, False, value)

    def ok(rule, mutate, label):
        value = sample(rules, rules[rule]); mutate(value); add(label, rule, True, value)

    def setp(path, v):
        def m(value):
            target = value
            for p in path[:-1]: target = target[p]
            target[path[-1]] = v
        return m
    F = 5000.5  # never integer-valued: JSON Schema would accept 1.0 as an integer
    if family == 'screen':
        ok('screen-capture-args', setp(['settle_ms'], 250), 'settle-max')
        over('screen-capture-args', setp(['settle_ms'], 251), 'settle-over')
        over('screen-capture-args', setp(['max_edge_px'], 2561), 'max-edge-over')
        over('screen-capture-args', setp(['max_edge_px'], 1024.5), 'max-edge-float')
        over('screen-capture-args', setp(['scope'], 'all_displays'), 'unknown-scope')
        over('screen-rect', setp(['scale_milli'], 2.0), 'scale-float-2.0')
        over('screen-rect', setp(['scale_milli'], F), 'scale-float')
        over('screen-rect', setp(['width'], 0), 'zero-width')
        over('screen-rect', setp(['x'], -2147483649), 'x-below-i32')
        over('screen-capture-result', setp(['frame_id'], 'A' * 32), 'frame-id-upper-hex')
        over('screen-capture-result', setp(['sha256'], '0' * 63), 'sha-short')
        over('screen-capture-result', setp(['image_base64'], 'iVBORw0KGgo='), 'inline-base64-image')
        over('screen-frame-ready', setp(['pixels'], [0, 0, 0]), 'inline-pixels')
        over('screen-active-window', setp(['window_title'], 'x' * 257), 'title-over')
        ok('screen-active-window', setp(['window_title'], 'x' * 256), 'title-max')
        over('screen-document-args', setp(['max_bytes'], 65537), 'document-bytes-over')
        over('screen-document-args', setp(['max_pages'], 33), 'document-pages-over')
        over('screen-document-result', setp(['text'], 'x' * 65537), 'document-text-over')
        over('screen-revoked', setp(['reason'], 'unknown'), 'revoked-unknown')
    if family == 'overlay':
        for field in ('x_milli', 'y_milli'):
            ok('overlay-point', setp([field], 10000), f'point-{field}-max')
            over('overlay-point', setp([field], 10001), f'point-{field}-over')
            over('overlay-point', setp([field], -1), f'point-{field}-negative')
            over('overlay-point', setp([field], F), f'point-{field}-float')
            over('overlay-point', setp([field], 0.5), f'point-{field}-normalized-float')
        over('overlay-highlight', setp(['rect_milli', 'w'], 0), 'rect-zero-width')
        over('overlay-highlight', setp(['rect_milli', 'h'], 10001), 'rect-height-over')
        over('overlay-highlight', setp(['rect_milli', 'x'], 0.25), 'rect-float')
        over('overlay-highlight', setp(['tone'], '#ff0000'), 'tone-free-color')
        over('overlay-point', setp(['duration_ms'], 499), 'duration-under')
        over('overlay-point', setp(['duration_ms'], 30001), 'duration-over')
        over('overlay-point', setp(['pace_stream'], 'not-hex'), 'pace-stream-format')
        over('overlay-card', setp(['actions'], [{'action_id': 'a', 'label': 'b'}] * 5), 'card-actions-over')
        ok('overlay-card', setp(['actions'], [{'action_id': 'a', 'label': 'b'}] * 4), 'card-actions-max')
        over('overlay-card', setp(['markdown'], 'x' * 8193), 'card-markdown-over')
        over('overlay-sketch', setp(['source'], 'x' * 32769), 'sketch-source-over')
        ok('overlay-sketch', setp(['source'], 'x' * 32768), 'sketch-source-max')
        over('overlay-sketch', setp(['format'], 'svg'), 'sketch-format-unknown')
        part = {'part_id': 'p1', 'kind': 'box', 'params': []}
        ok('overlay-figure', setp(['parts'], [part] * 32), 'figure-parts-max')
        over('overlay-figure', setp(['parts'], [part] * 33), 'figure-parts-over')
        over('overlay-figure', setp(['parts'], []), 'figure-parts-empty')
        over('overlay-figure', setp(['vertices'], [0, 1, 2]), 'figure-inline-vertices')
        over('overlay-edit', setp(['params'], [{'name': 'scale', 'value': 1.5}]), 'edit-param-float')
        over('overlay-edit', setp(['params'], [{'name': 'colour', 'value': {'r': 1}}]), 'edit-param-open-map')
        over('overlay-edit', setp(['params'], [{'name': 'n', 'value': 1}] * 17), 'edit-params-over')
        ok('overlay-edit', setp(['params'], [{'name': 'dx', 'value': -250}, {'name': 'tone', 'value': 'mint'},
                                             {'name': 'all', 'value': True}, {'name': 'none', 'value': None}]),
           'edit-param-scalars')
        over('overlay-state-result', setp(['items'], [sample(rules, rules['overlay-item'])] * 65), 'state-items-over')
        over('overlay-dismissed', setp(['reason'], 'timeout'), 'dismissed-unknown-reason')
    if family == 'browser':
        for label in ('A', 'Dark page', 'a' * 64):
            ok('browser-edit-args', setp(['edits'], [{'kind': 'css', 'css': 'p{}', 'label': label}]),
               'edit-label-valid-' + str(len(label)))
        for i, label in enumerate(('', 'a' * 65, ' leading', 'a\n', '<b>', 'é')):
            over('browser-edit-args', setp(['edits'], [{'kind': 'css', 'css': 'p{}', 'label': label}]),
                 'edit-label-invalid-' + str(i))
        for i, target in enumerate(('A' * 32, '0' * 31, '0' * 32 + '\n')):
            over('browser-edit-args', setp(['edits'], [{'kind': 'undo', 'change_id': target}]),
                 'undo-id-invalid-' + str(i))
        over('browser-edit-args', setp(['edits'], [{'kind': 'undo', 'label': 'Grey', 'steps': 1}]),
             'undo-target-with-steps')
        over('browser-edit-args', setp(['edits'], [{'kind': 'undo', 'label': 'Grey', 'change_id': '0' * 32}]),
             'undo-two-targets')
        steps = rules['browser-step']['items']
        ok('browser-batch', setp(['steps'], [sample(rules, s) for s in steps] + [sample(rules, steps[0])] * (20 - len(steps))), 'batch-steps-max')
        over('browser-batch', setp(['steps'], [sample(rules, steps[0])] * 21), 'batch-steps-over')
        over('browser-batch', setp(['steps'], []), 'batch-steps-empty')
        over('browser-batch', setp(['steps'], [{'kind': 'submit', 'ref': 'e1'}]), 'batch-no-sensitive-submit')
        over('browser-batch', setp(['steps'], [{'kind': 'click_at', 'x_milli': 10001, 'y_milli': 0}]), 'click-at-over')
        over('browser-batch', setp(['steps'], [{'kind': 'click_at', 'x_milli': 0.5, 'y_milli': 0}]), 'click-at-float')
        over('browser-batch', setp(['steps'], [{'kind': 'click', 'ref': 'e1', 'x': 3}]), 'step-unknown-field')
        ok('browser-batch', setp(['steps'], [{'kind': 'hide'}]), 'batch-hide-ads')
        location = {'x_milli': 100, 'y_milli': 200, 'width_milli': 300, 'height_milli': 400}
        ads = {'step': 0, 'count': 1, 'locations': [location], 'truncated': False}
        zero_ads = {'step': 0, 'count': 0, 'locations': [], 'truncated': False}
        ok('browser-batch-result', setp(['ads'], [ads]), 'batch-ads-found')
        ok('browser-batch-result', lambda v: v.update(completed=1, stop='done', ads=[zero_ads]),
           'batch-ads-zero-success')
        ok('browser-batch-result', lambda v: v.pop('ads', None), 'batch-ads-legacy')
        ok('browser-ad-report', lambda v: v.update(ads), 'ads-report-one')
        ok('browser-ad-report', lambda v: (v.clear(), v.update(zero_ads)), 'ads-report-zero')
        ok('browser-ad-report', lambda v: v.update(count=256, locations=[location] * 32, truncated=True),
           'ads-report-max')
        over('browser-batch-result', setp(['ads'], []), 'batch-ads-empty')
        over('browser-batch-result', setp(['ads'], [ads] * 21), 'batch-ads-over')
        for key, value in [('count', 257), ('step', 20), ('locations', [location] * 33),
                           ('selector', '.ad'), ('text', 'page text'), ('url', 'https://example.com/')]:
            over('browser-ad-report', lambda v, k=key, x=value: v.update({**ads, k: x}),
                 'ads-report-invalid-' + key)
        over('browser-ad-report', lambda v: (v.clear(), v.update(zero_ads, truncated=True)),
             'ads-zero-not-truncated')
        over('browser-ad-report', lambda v: (v.clear(), v.update(zero_ads, locations=[location])),
             'ads-zero-no-locations')
        over('browser-ad-report', lambda v: v.update(ads, locations=[]), 'ads-positive-needs-location')
        over('browser-ad-location', setp(['x_milli'], 0.5), 'ads-location-no-float')
        over('browser-ad-location', setp(['width_milli'], 0), 'ads-location-nonempty')
        over('browser-ad-location', setp(['y_milli'], 10001), 'ads-location-bounded')
        ok('browser-edit-args', setp(['edits'], [{'kind': 'undo', 'steps': 1}]), 'ads-undo-one-change')
        ok('browser-batch', setp(['steps'], [{'kind': 'hide', 'report': True}]), 'batch-hide-ads-report')
        for name, step in [('ref', {'report': True, 'ref': 'e1'}), ('false', {'report': False}),
                           ('selector', {'report': True, 'selector': '.ad'})]:
            over('browser-batch', setp(['steps'], [{'kind': 'hide', **step}]), 'batch-hide-ads-report-' + name)
        over('browser-batch', setp(['steps'], [{'kind': 'hide', 'selector': '.ad'}]), 'batch-hide-no-selector')
        show = {'kind': 'scroll_into_view', 'ref': 'e1'}
        ok('browser-batch', setp(['steps'], [show]), 'batch-scroll-into-view')
        over('browser-batch', setp(['steps'], [{'kind': 'scroll_into_view'}]), 'batch-scroll-into-view-no-ref')
        over('browser-batch', setp(['steps'], [{**show, 'dy_px': 1}]), 'batch-scroll-into-view-no-offset')
        over('browser-batch', setp(['steps'], [{**show, 'text': 'note'}]), 'batch-scroll-into-view-no-text')
        ok('browser-batch-result', setp(['in_view'], ['e1']), 'batch-in-view')
        ok('browser-batch-result', lambda v: v.pop('in_view', None), 'batch-in-view-absent')
        over('browser-batch-result', setp(['in_view'], []), 'batch-in-view-empty')
        over('browser-batch-result', setp(['in_view'], ['e1'] * 21), 'batch-in-view-over')
        ok('browser-node', lambda v: v.pop('checked', None), 'node-not-a-toggle')
        ok('browser-node', setp(['checked'], 'mixed'), 'node-checked-mixed')
        over('browser-node', setp(['checked'], True), 'node-checked-bool')
        for reason in ('conflict', 'permission_denied', 'invalid_argument', 'not_found',
                       'deadline_exceeded', 'unsupported', 'unavailable', 'internal', 'future_code'):
            ok('browser-batch-result', lambda v, r=reason: v.update(stop='error', reason=r),
               'batch-reason-' + reason)
        ok('browser-batch-result', lambda v: v.pop('reason', None), 'batch-reason-absent')
        over('browser-batch-result', setp(['reason'], ''), 'batch-reason-empty')
        over('browser-batch-result', setp(['reason'], 'x' * 65), 'batch-reason-over')
        ok('browser-edit-result', lambda v: v.update(stop='done', reason='hiding_rule_matched_nothing', changed=2),
           'edit-hiding-rule-matched-nothing')
        ok('browser-batch-result', lambda v: v.pop('opened', None), 'batch-opened-none')
        over('browser-batch-result', setp(['opened'], [sample(rules, rules['browser-opened-tab'])] * 9), 'batch-opened-over')
        ok('browser-commit', setp(['step'], {'kind': 'submit', 'ref': 'e1'}), 'commit-submit')
        ok('browser-commit', setp(['step'], {'kind': 'accept_dialog'}), 'commit-accept-dialog')
        ok('browser-commit', setp(['step'], {'kind': 'download', 'url': 'https://example.com/a.pdf'}), 'commit-download')
        over('browser-commit', setp(['step'], {'kind': 'download', 'url': 'https://example.com/a.pdf', 'filename': 'b'}), 'commit-download-no-filename')
        over('browser-batch', setp(['steps'], [{'kind': 'download', 'url': 'https://example.com/a.pdf'}]), 'batch-no-download')
        over('browser-downloads-result', setp(['downloads'], [sample(rules, rules['browser-download-info'])] * 33), 'downloads-over')
        over('browser-download-info', setp(['path'], '/Users/person/Downloads/a.pdf'), 'download-no-local-path')
        bookmark = {'kind': 'bookmark', 'url': 'https://example.com/a', 'title': 'A'}
        ok('browser-commit', setp(['step'], bookmark), 'commit-bookmark')
        over('browser-commit', setp(['step'], {**bookmark, 'title': 'x' * 97}), 'commit-bookmark-title-over')
        over('browser-commit', setp(['step'], {**bookmark, 'folder': '1'}), 'commit-bookmark-no-folder')
        over('browser-batch', setp(['steps'], [bookmark]), 'batch-no-bookmark')
        over('browser-bookmarks-args', setp(['query'], ''), 'bookmarks-query-empty')
        over('browser-bookmarks-args', setp(['query'], 'x' * 129), 'bookmarks-query-over')
        over('browser-bookmarks-result', setp(['bookmarks'], [sample(rules, rules['browser-bookmark'])] * 51), 'bookmarks-over')
        ok('browser-history-args', lambda v: v.clear(), 'history-args-empty')
        over('browser-history-args', setp(['query'], ''), 'history-query-empty')
        over('browser-history-args', setp(['start_ms'], 1.5), 'history-start-float')
        over('browser-history-args', setp(['approved'], True), 'history-no-guest-approval')
        over('browser-history-result', setp(['visits'], [sample(rules, rules['browser-visit'])] * 51), 'history-over')
        over('browser-cookies-args', setp(['approved'], True), 'cookies-no-guest-approval')
        over('browser-cookies-result', setp(['cookies'], [sample(rules, rules['browser-cookie'])] * 101), 'cookies-over')
        over('browser-cookie', setp(['value'], 'secret'), 'cookie-no-value')
        ok('browser-cookie', lambda v: v.pop('expires_ms', None), 'cookie-session')
        forget = {'kind': 'delete_cookies', 'origin': 'https://example.com', 'names': ['sid']}
        ok('browser-commit', setp(['step'], forget), 'commit-delete-cookies')
        over('browser-commit', setp(['step'], {**forget, 'names': []}), 'commit-delete-cookies-none')
        over('browser-commit', setp(['step'], {**forget, 'names': ['a'] * 9}), 'commit-delete-cookies-over')
        over('browser-batch', setp(['steps'], [forget]), 'batch-no-delete-cookies')
        over('browser-commit', setp(['confirm_mode'], 'preapproved'), 'commit-no-guest-waiver')
        over('browser-commit', setp(['confirm_mode'], 'person'), 'commit-no-confirm-mode')
        over('browser-open', setp(['url'], 'x' * 2049), 'open-url-over')
        over('browser-open', setp(['url'], ''), 'open-url-empty')
        over('browser-snapshot-args', setp(['max_nodes'], 513), 'snapshot-nodes-over')
        over('browser-snapshot-args', setp(['max_nodes'], 31), 'snapshot-nodes-under')
        ok('browser-query-args', lambda v: [v.pop(k, None) for k in ('ref', 'columns', 'depth')], 'query-args-short')
        over('browser-query-args', setp(['xpath'], ''), 'query-xpath-empty')
        over('browser-query-args', setp(['xpath'], 'x' * 1025), 'query-xpath-over')
        over('browser-query-args', setp(['columns'], ['a'] * 13), 'query-columns-over')
        over('browser-query-args', setp(['script'], '1'), 'query-no-script')
        ok('browser-query-node', lambda v: v.pop('ref', None), 'query-node-read-only')
        over('browser-query-result', setp(['nodes'], [sample(rules, rules['browser-query-node'])] * 513), 'query-nodes-over')
        over('browser-edit-args', setp(['edits'], []), 'edits-empty')
        over('browser-edit-args', setp(['edits'], [{'kind': 'undo'}] * 21), 'edits-over')
        ok('browser-edit-args', setp(['edits'], [{'kind': 'undo'}]), 'edit-undo-all')
        ok('browser-edit-args', setp(['edits'], [{'kind': 'remove', 'xpath': '//aside'}]), 'edit-by-xpath')
        ok('browser-edit-args', setp(['edits'], [{'kind': 'keep', 'for': 'site', 'name': 'Dark'}]), 'edit-keep')
        over('browser-edit-args', setp(['edits'], [{'kind': 'keep', 'for': 'all', 'name': 'Dark'}]), 'edit-keep-everywhere')
        over('browser-kept-args', setp(['action'], 'edit'), 'kept-unknown-action')
        over('browser-edit-args', setp(['edits'], [{'kind': 'script', 'code': '1'}]), 'edit-no-script')
        over('browser-edit-args', setp(['edits'], [{'kind': 'css', 'css': 'a{}', 'url': 'x'}]), 'edit-css-no-url')
        over('browser-tabs-result', setp(['tabs'], [sample(rules, rules['browser-tab-info'])] * 129), 'tabs-over')
        over('browser-screenshot-result', setp(['png_base64'], 'iVBORw0KGgo='), 'screenshot-inline-base64')
        over('browser-tab', setp(['tab_id'], -1), 'tab-id-negative')
        over('browser-tab', setp(['tab_id'], U64 + 1), 'tab-id-over-u64')
        ok('browser-tab', setp(['tab_id'], U64), 'tab-id-u64-max')
        over('browser-stopped', setp(['reason'], 'crash'), 'stopped-unknown')
    if family == 'mcp':
        over('mcp-call', setp(['args'], {'q': 'inbox'}), 'call-open-args-map')
        over('mcp-call', setp(['args_json'], '{'), 'call-args-json-under')
        over('mcp-call', setp(['args_json'], 'x' * 65537), 'call-args-json-over')
        over('mcp-call', setp(['server'], 'x' * 65), 'call-server-over')
        over('mcp-write-call', setp(['summary'], ''), 'write-summary-empty')
        over('mcp-catalog-args', setp(['limit'], 65), 'catalog-limit-over')
        over('mcp-catalog-args', setp(['limit'], 0), 'catalog-limit-zero')
        over('mcp-catalog-args', setp(['limit'], 8.5), 'catalog-limit-float')
        over('mcp-tool-info', setp(['approval'], 'auto'), 'tool-approval-unknown')
        over('mcp-tool-info', setp(['approval'], 'kernel'), 'tool-approval-kernel-forbidden')
        over('mcp-tool-info', setp(['oauth_token'], 'secret'), 'tool-secret-field')
        over('mcp-call-result', setp(['result_json'], 'x' * 65537), 'call-result-over')
        over('mcp-catalog-changed', setp(['added_writes'], 4097), 'changed-writes-over')
    if family == 'macos':
        steps = rules['macos-step-args']['items']
        click = sample(rules, steps[0])
        for field in ('x_milli', 'y_milli'):
            add(f'step-{field}-max', 'macos-step-args', True, dict(click, **{field: 10000}))
            add(f'step-{field}-over', 'macos-step-args', False, dict(click, **{field: 10001}))
            add(f'step-{field}-negative', 'macos-step-args', False, dict(click, **{field: -1}))
            add(f'step-{field}-float', 'macos-step-args', False, dict(click, **{field: F}))
        add('step-click-with-text', 'macos-step-args', False, dict(click, text='x'))
        add('step-unknown-kind', 'macos-step-args', False, dict(click, kind='triple_click'))
        add('step-description-over', 'macos-step-args', False, dict(click, description='x' * 257))
        add('step-type-text-over', 'macos-step-args', False,
            dict(sample(rules, steps[1]), text='x' * 1025))
        over('macos-script', setp(['template_id'], 'x' * 129), 'template-id-over')
        over('macos-script', setp(['template_id'], ''), 'template-id-empty')
        script = sample(rules, rules['macos-script']['items'][0])
        add('script-with-source', 'macos-script', False, dict(script, script='return 1'))
        del script['template_id']
        add('script-legacy-source', 'macos-script', False, dict(script, script='return 1'))
        add('script-shortcut-with-script', 'macos-script', False,
            dict(sample(rules, rules['macos-script']['items'][1]), script='x'))
        over('macos-script', setp(['args'], ['a'] * 17), 'script-args-over')
        over('macos-interrupted', setp(['action_id'], 'z' * 32), 'interrupted-action-id')
        over('macos-interrupted', setp(['reason'], 'timeout'), 'interrupted-unknown-reason')
    names = [c['name'] for c in out]
    assert len(names) == len(set(names)), 'duplicate fixture names'
    return out


def outputs():
    out = {}
    for family in FAMILIES:
        rules = rules_for(family)
        out[f'spec/messages/{family}.schema.json'] = dump(schema(family, rules)).encode()
        out[f'spec/fixtures/{family}/cases.json'] = dump(fixtures(family, rules), indent=None).encode()
        raw = dump(catalog(family, rules)).encode()
        if len(raw) > 1_048_576: raise ValueError(family + ' catalog exceeds 1 MiB')
        out[f'{CATALOGS}/{family}.catalog.v1.json'] = raw
        out[f'{CATALOGS}/{family}.catalog.v1.sha256'] = (hashlib.sha256(raw).hexdigest() + '\n').encode()
    return out


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    stale = []
    for rel, raw in outputs().items():
        path = ROOT / rel
        if args.check:
            if not path.exists() or path.read_bytes() != raw: stale.append(rel)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(raw)
    if stale: raise SystemExit('stale companion artifacts: ' + ', '.join(stale))
    print(('checked' if args.check else 'generated') + f' companion artifacts for {len(FAMILIES)} families')


if __name__ == '__main__':
    main()
