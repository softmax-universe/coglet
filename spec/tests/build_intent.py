#!/usr/bin/env python3
"""Generate only ADR-0051 artifacts using the existing ADR-0022 catalog IR."""
import argparse
import hashlib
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

def outputs():
    # Do not mutate companion generation when unittest discovery imports both
    # modules in one process. Only this finite generation sees the extra binding.
    with patch.dict(BINDINGS, {'intent': INTENT_BINDINGS}), patch.object(build_companion, 'sample', _sample):
        return _outputs()

def _outputs():
    rules = rules_for('intent')
    raw = dump(catalog('intent', rules)).encode()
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
        ('summary-over', 'intent-report', success, 'summary', 'x'*4097),
        ('status-unknown', 'intent-report', success, 'status', 'done'),
        ('failed-missing-error', 'intent-report', success, 'status', 'failed'),
        ('success-with-error', 'intent-report', success, 'error', {'code':'internal','message':'failed','retryable':False}),
    ]:
        v = deepcopy(base); v[key] = value
        cases.append({'name':'intent-'+label, 'type':rule, 'valid':False, 'value':v})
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
    return {
        'spec/messages/intent.schema.json': dump(schema('intent', rules)).encode(),
        'spec/fixtures/intent/cases.json': dump(cases).encode(),
        'spec/catalogs/intent.catalog.v1.json': raw,
        'spec/catalogs/intent.catalog.v1.sha256': (hashlib.sha256(raw).hexdigest() + '\n').encode(),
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
