"""Independent CDDL/schema/catalog parity for the opt-in session extension."""
import hashlib
import json
import sys
import unittest
import cbor2
from jsonschema import Draft202012Validator
from reference_cddl import Schema, ValidationError
from build_interaction_session import ROOT, FAMILY, outputs
sys.path.insert(0, str(ROOT / 'sdk/surface-python'))
from coglet_surface.catalog import TrustedExtensionCatalog
from coglet_surface.codec import validate

class InteractionSessionTests(unittest.TestCase):
    def test_artifacts_and_all_golden_cases(self):
        for rel, raw in outputs().items():
            self.assertEqual((ROOT / rel).read_bytes(), raw, rel)
        raw = (ROOT / f'spec/catalogs/{FAMILY}.catalog.v1.json').read_bytes()
        pin = (ROOT / f'spec/catalogs/{FAMILY}.catalog.v1.sha256').read_text().strip()
        self.assertEqual(hashlib.sha256(raw).hexdigest(), pin)
        catalog = TrustedExtensionCatalog.from_pinned_bytes(raw, pin)
        schema = json.loads((ROOT / f'spec/messages/{FAMILY}.schema.json').read_text())
        text = (ROOT / f'spec/messages/{FAMILY}.cddl').read_text()
        cases = json.loads((ROOT / f'spec/fixtures/{FAMILY}/cases.json').read_text())
        for case in cases:
            with self.subTest(case=case['name']):
                selected = dict(schema, **{'$ref': '#/$defs/' + case['type']})
                self.assertEqual(Draft202012Validator(selected).is_valid(case['value']), case['valid'], 'schema')
                if case['type'] in catalog.artifact['rules']:
                    try:
                        validate(case['type'], case['value'], catalog.artifact['rules'])
                        accepted = True
                    except ValueError:
                        accepted = False
                    self.assertEqual(accepted, case['valid'], 'catalog')
    def test_independent_cddl(self):
        text = (ROOT / f'spec/messages/{FAMILY}.cddl').read_text()
        cases = json.loads((ROOT / f'spec/fixtures/{FAMILY}/cases.json').read_text())
        for case in cases:
            with self.subTest(case=case['name']):
                oracle = Schema('test-root = ' + case['type'] + '\n' + text)
                try:
                    oracle.validate_cbor(cbor2.dumps(case['value']))
                    accepted = True
                except ValidationError:
                    accepted = False
                self.assertEqual(accepted, case['valid'], 'CDDL')
    def test_operations_are_exact_and_not_frozen(self):
        catalog = json.loads((ROOT / f'spec/catalogs/{FAMILY}.catalog.v1.json').read_text())
        self.assertEqual(set(catalog['operations']), {'interaction.inject_context', 'interaction.session_closed'})
        for rel in ['spec/capabilities/bindings.json', 'spec/messages/speech.cddl', 'spec/messages/speech.schema.json', 'coglets/face/manifest.json']:
            for operation in catalog['operations']:
                self.assertNotIn(operation, (ROOT / rel).read_text())
