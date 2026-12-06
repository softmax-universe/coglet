"""Opt-in generic fixture parity; no registration or execution authority."""
import copy
import hashlib
import json
import sys
import unittest
import cbor2
from reference_cddl import Schema, ValidationError
from build_intent import ROOT
sys.path.insert(0, str(ROOT / 'sdk/surface-python'))
from coglet_surface.catalog import TrustedExtensionCatalog
from coglet_surface.codec import validate, encode_profile, decode_profile


class IntentExtensionCatalogContractTests(unittest.TestCase):
    def test_example_cddl_and_pinned_catalog_ir_parity(self):
        raw = (ROOT / 'spec/extensions/example.intent.catalog.json').read_bytes()
        pin = (ROOT / 'spec/extensions/example.intent.catalog.sha256').read_text().strip()
        self.assertEqual(hashlib.sha256(raw).hexdigest(), pin)
        cat = TrustedExtensionCatalog.from_pinned_bytes(raw, pin)
        text = (ROOT / 'spec/messages/intent.cddl').read_text()
        text += '\n' + (ROOT / 'spec/extensions/intent-work.cddl').read_text()
        oracle = Schema('test-root = intent-example-request\n' + text)
        base = next(c['value'] for c in json.loads((ROOT / 'spec/fixtures/intent/cases.json').read_text())
                    if c['valid'] and c['type'] == 'intent-request')
        value = {k: v for k, v in base.items() if k not in ('text', 'kind', 'app', 'browser')}
        value.update(catalog=pin, kind='example.move', body='example-body-1',
                     target='example-target-1', payload={'steps': 2})
        cases = [(value, True)]
        for key, replacement in [('kind', 'example.unknown'), ('payload', {'steps': 0}),
                                 ('payload', {'steps': 11}), ('payload', {'steps': 1, 'extra': True}),
                                 ('catalog', 'not-a-pin'), ('catalog', pin + '\n'),
                                 ('catalog', pin[:-1] + '\n'), ('catalog', pin[:-1] + 'g'),
                                 ('body', ''), ('epoch', 0)]:
            bad = copy.deepcopy(value)
            bad[key] = replacement
            cases.append((bad, False))
        bad = dict(value, extra=True)
        cases.append((bad, False))
        for candidate, expected in cases:
            with self.subTest(candidate=candidate):
                encoded = encode_profile(candidate)
                self.assertEqual(decode_profile(encoded), candidate)
                try:
                    oracle.validate_cbor(cbor2.dumps(candidate))
                    accepted = True
                except ValidationError:
                    accepted = False
                self.assertEqual(accepted, expected, 'independent CDDL')
                try:
                    validate('intent-request', candidate, cat.artifact['rules'])
                    accepted = True
                except ValueError:
                    accepted = False
                self.assertEqual(accepted, expected, 'catalog IR')
