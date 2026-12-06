#!/usr/bin/env python3
"""Generate only ADR-0051 artifacts using the existing ADR-0022 catalog IR."""
import argparse
import hashlib
import re._parser
import build_companion
from build_companion import ROOT, BINDINGS, rules_for, schema, catalog, fixtures, dump

_original_sample = build_companion.sample
def _sample(rules, node):
    if node['op'] == 'regexp' and node['pattern'].startswith('^coglet:'):
        return 'coglet:' + '0' * 64
    return _original_sample(rules, node)
from unittest.mock import patch

INTENT_BINDINGS = {
    'entries': {'intent.work': []},
    'operations': {
        'intent.request': ('intent.work', 'action', 'intent-request', 'intent-empty', []),
        'intent.report': ('intent.work', 'event', 'intent-report', None, []),
        'intent.assign': ('intent.work', 'event', 'intent-request', None, []),
        'intent.complete': ('intent.work', 'action', 'intent-report', 'intent-empty', []),
        'intent.cancel': ('intent.work', 'action', 'intent-cancel', 'intent-empty', []),
    },
}

_LF_SAFE_TAIL = r'[\x00-\x7f]*'

def _strict_end(node):
    """Catalog IR end-of-text strictness that no regexp engine has to assert.

    A trailing `$` also matches before a final LF in Python search semantics and
    ICU, while `\\Z`, `\\z` and `(?!...)` are not in the portable subset shared by
    Python 3.12, Rust regex, Go RE2 and ICU (the catalog loader rejects them).
    Fixed-width `^...$` leaves therefore become an ASCII-tail pattern (LF is consumed
    by the grammar, never an anchor bypass) intersected with the exact UTF-8 size,
    which every validator enforces and which rejects any extra trailing byte.
    """
    if node['op'] == 'regexp':
        pattern = node['pattern']
        assert pattern.isascii() and pattern.startswith('^') and pattern.endswith('$') and not pattern.endswith(r'\$'), pattern
        low, high = re._parser.parse(pattern).getwidth()
        assert low == high, 'strict end needs a fixed-width pattern: ' + pattern
        return [{'op': 'regexp', 'pattern': pattern[:-1] + _LF_SAFE_TAIL}, {'op': 'size', 'min': low, 'max': high}]
    if node['op'] == 'intersection':
        items = [part for item in node['items'] for part in _strict_end(item)]
        return items
    result = dict(node)
    if 'fields' in node:
        result['fields'] = [dict(f, type=_one(f['type'])) for f in node['fields']]
    if 'items' in node:
        result['items'] = [_one(x) for x in node['items']]
    if 'item' in node:
        result['item'] = _one(node['item'])
    return [result]

def _one(node):
    parts = _strict_end(node)
    return parts[0] if len(parts) == 1 and node['op'] != 'intersection' else {'op': 'intersection', 'items': parts}

def strict_catalog(artifact):
    return dict(artifact, rules={name: _one(rule) for name, rule in artifact['rules'].items()})

def outputs():
    # Do not mutate companion generation when unittest discovery imports both
    # modules in one process. Only this finite generation sees the extra binding.
    with patch.dict(BINDINGS, {'intent': INTENT_BINDINGS}), patch.object(build_companion, 'sample', _sample):
        return _outputs()

def _outputs():
    rules = rules_for('intent')
    raw = dump(strict_catalog(catalog('intent', rules))).encode()
    cases = fixtures('intent', rules)
    from copy import deepcopy
    request = _sample(rules, rules['intent-request'])
    success = _sample(rules, rules['intent-success'])
    assert isinstance(success, dict)
    for label, rule, base, key, value in [
        ('text-over', 'intent-request', request, 'text', 'x'*4097),
        ('text-empty', 'intent-request', request, 'text', ''),
        ('kind-do', 'intent-request', request, 'kind', 'do'),
        ('kind-unknown', 'intent-request', request, 'kind', 'shell'),
        ('epoch-zero', 'intent-request', request, 'epoch', 0),
        ('deadline-float', 'intent-request', request, 'deadline', 1.5),
        ('owner-hub', 'intent-request', request, 'owner', 'hub:'+'0'*64),
        # A final LF must never satisfy an end anchor in any validator.
        ('request-trailing-lf', 'intent-request', request, 'request', request['request'] + '\n'),
        ('owner-trailing-lf', 'intent-request', request, 'owner', request['owner'] + '\n'),
        ('executor-trailing-lf', 'intent-request', request, 'executor', request['executor'] + '\n'),
        ('turn-trailing-lf', 'intent-request', request, 'turn', request['turn'] + '\n'),
        ('call-trailing-lf', 'intent-request', request, 'call', request['call'] + '\n'),
        ('owner-trailing-text', 'intent-request', request, 'owner', request['owner'] + 'x'),
        ('summary-over', 'intent-report', success, 'summary', 'x'*4097),
        ('status-unknown', 'intent-report', success, 'status', 'done'),
        ('failed-missing-error', 'intent-report', success, 'status', 'failed'),
        ('success-with-error', 'intent-report', success, 'error', {'code':'internal','message':'failed','retryable':False}),
    ]:
        v = deepcopy(base); v[key] = value
        cases.append({'name':'intent-'+label, 'type':rule, 'valid':False, 'value':v})
    browser = deepcopy(request)
    browser.update(kind='do', app='browser', text='open https://example.com/')
    cases.append({'name': 'intent-browser-open', 'type': 'intent-request', 'valid': True,
                  'value': browser})
    for label, key, val in [('alias-case', 'app', 'Browser'), ('alias-space', 'app', 'browser '),
                            ('alias-principal', 'app', browser['executor']),
                            ('alias-unicode', 'app', 'brоwser'), ('alias-wildcard', 'app', '*'),
                            ('browser-extra', 'url', 'https://example.com/')]:
        v = deepcopy(browser); v[key] = val
        cases.append({'name': 'intent-' + label, 'type': 'intent-request', 'valid': False, 'value': v})
    v = deepcopy(browser); del v['app']
    cases.append({'name': 'intent-browser-missing-app', 'type': 'intent-request', 'valid': False, 'value': v})
    v = deepcopy(request); v['app'] = 'browser'
    cases.append({'name': 'intent-memory-forbids-app', 'type': 'intent-request', 'valid': False, 'value': v})
    for code in ['invalid_argument', 'unsupported_version', 'unauthenticated', 'permission_denied',
                 'not_found', 'conflict', 'resource_exhausted', 'unavailable',
                 'deadline_exceeded', 'cancelled', 'internal']:
        value = deepcopy(success)
        value.update(status='failed', error={'code': code, 'message': 'refused', 'retryable': False})
        cases.append({'name': 'intent-error-' + code, 'type': 'intent-report', 'valid': True,
                      'value': value, 'cbor_hex': __import__('cbor2').dumps(value, canonical=True).hex()})
    value = deepcopy(success)
    value.update(status='failed', summary='', error={'code': 'deadline_exceeded', 'message': 'effect unknown',
                 'retryable': False, 'details': {'effect': 'unknown'}})
    cases.append({'name': 'intent-unknown-effect', 'type': 'intent-report', 'valid': True,
                  'value': value, 'cbor_hex': __import__('cbor2').dumps(value, canonical=True).hex()})
    value = deepcopy(value)
    value['error']['details']['effect'] = 'succeeded'
    cases.append({'name': 'intent-invalid-effect', 'type': 'intent-report', 'valid': False, 'value': value})
    import cbor2
    for case in cases:
        case['cbor_hex'] = cbor2.dumps(case['value'], canonical=True).hex()
    return {
        'spec/messages/intent.schema.json': dump(schema('intent', rules)).encode(),
        'spec/fixtures/intent/cases.json': dump(cases).encode(),
        # v1 is immutable historical session/WAL interpretation, never regenerated.
        'spec/catalogs/intent.catalog.v2.json': raw,
        'spec/catalogs/intent.catalog.v2.sha256': (hashlib.sha256(raw).hexdigest() + '\n').encode(),
    }

if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    for rel, raw in outputs().items():
        path = ROOT / rel
        if args.check:
            assert path.read_bytes() == raw, 'stale: ' + rel
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(raw)
    print('intent companion artifacts verified' if args.check else 'intent companion artifacts generated')
