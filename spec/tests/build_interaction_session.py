#!/usr/bin/env python3
"""ADR-0022 interaction extension artifacts; no frozen speech edits."""
import hashlib
from build_companion import BINDINGS, ROOT, catalog, dump, fixtures, rules_for, schema

FAMILY = 'interaction_session'
BINDINGS[FAMILY] = {'entries': {'interaction.session': []}, 'operations': {
    'interaction.inject_context': ('interaction.session', 'action', 'interaction-inject-context', 'interaction-empty', []),
    'interaction.session_closed': ('interaction.session', 'event', 'interaction-session-closed', None, []),
}}
def outputs():
    rules = rules_for(FAMILY)
    cat = catalog(FAMILY, rules)
    cat['namespace'] = 'interaction'
    raw = dump(cat, indent=None).encode()
    cases = fixtures(FAMILY, rules)
    for field, value in [('summary', ''), ('summary', 'x' * 2049), ('urgency', 'now'), ('source_kind', 'tool'), ('session', 'stale')]:
        case = next(c for c in cases if c['valid'] and c['type'] == 'interaction-inject-context')
        import copy, cbor2
        body = copy.deepcopy(case['value']); body[field] = value
        cases.append({'name': 'invalid-' + field + '-' + str(len(str(value))), 'type': case['type'], 'valid': False,
                      'value': body, 'cbor_hex': cbor2.dumps(body, canonical=True).hex()})
    return {
        f'spec/messages/{FAMILY}.schema.json': dump(schema(FAMILY, rules), indent=None).encode(),
        f'spec/fixtures/{FAMILY}/cases.json': dump(cases, indent=None).encode(),
        f'spec/catalogs/{FAMILY}.catalog.v1.json': raw,
        f'spec/catalogs/{FAMILY}.catalog.v1.sha256': (hashlib.sha256(raw).hexdigest() + '\n').encode(),
    }
if __name__ == '__main__':
    import sys
    for rel, raw in outputs().items():
        path = ROOT / rel
        if '--check' in sys.argv:
            assert path.read_bytes() == raw, rel
        else:
            path.parent.mkdir(parents=True, exist_ok=True); path.write_bytes(raw)
