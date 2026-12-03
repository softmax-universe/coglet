"""Finite ADR-0051 contract tests, not remote/native execution qualification."""
import json
import sys
import unittest
import cbor2
from jsonschema import Draft202012Validator
from reference_cddl import Schema, ValidationError
from build_intent import ROOT, outputs
sys.path.insert(0, str(ROOT / 'sdk/surface-python'))
from coglet_surface.catalog import TrustedExtensionCatalog
from coglet_surface.codec import validate

class IntentCatalogContractTests(unittest.TestCase):
    def test_artifacts_current_and_catalog_loader(self):
        for rel, raw in outputs().items():
            self.assertEqual((ROOT / rel).read_bytes(), raw, rel)
        raw = (ROOT / 'spec/catalogs/intent.catalog.v1.json').read_bytes()
        pin = (ROOT / 'spec/catalogs/intent.catalog.v1.sha256').read_text().strip()
        cat = TrustedExtensionCatalog.from_pinned_bytes(raw, pin)
        self.assertEqual(set(cat.artifact['operations']), {'intent.request','intent.assign','intent.complete','intent.report','intent.cancel'})
        with self.assertRaises(ValueError): TrustedExtensionCatalog.from_pinned_bytes(raw, '0'*64)

    def test_catalog_regexps_have_exact_size_end(self):
        cat = json.loads((ROOT / 'spec/catalogs/intent.catalog.v1.json').read_text())
        seen = 0
        for name, rule in cat['rules'].items():
            if rule['op'] != 'intersection': continue
            patterns = [x for x in rule['items'] if x['op'] == 'regexp']
            sizes = [x for x in rule['items'] if x['op'] == 'size']
            for item in patterns:
                seen += 1
                self.assertFalse(item['pattern'].endswith('$'), name)
                self.assertTrue(any(x['min'] == x['max'] for x in sizes), name)
        self.assertEqual(seen, 3)

    def test_fixtures_cddl_json_and_catalog_ir(self):
        schema = json.loads((ROOT / 'spec/messages/intent.schema.json').read_text())
        cat = json.loads((ROOT / 'spec/catalogs/intent.catalog.v1.json').read_text())
        Draft202012Validator.check_schema(schema)
        text = (ROOT / 'spec/messages/intent.cddl').read_text()
        counts = {True:0, False:0}
        validators, oracles = {}, {}
        for case in json.loads((ROOT / 'spec/fixtures/intent/cases.json').read_text()):
            rule, value, valid = case['type'], case['value'], case['valid']
            with self.subTest(case=case['name']):
                if rule not in validators:
                    validators[rule] = Draft202012Validator(dict(schema, **{'$ref':'#/$defs/'+rule}))
                    oracles[rule] = Schema('test-root = '+rule+'\n'+text)
                self.assertEqual(validators[rule].is_valid(value), valid)
                try: oracles[rule].validate_cbor(cbor2.dumps(value)); accepted=True
                except ValidationError: accepted=False
                self.assertEqual(accepted,valid,'CDDL')
                if rule in cat['rules']:
                    try: validate(rule,value,cat['rules']); accepted=True
                    except ValueError: accepted=False
                    self.assertEqual(accepted,valid,'catalog IR validator')
                if valid: self.assertEqual(cbor2.dumps(value,canonical=True).hex(),case['cbor_hex'])
                counts[valid]+=1
        print('intent fixtures:',counts)

if __name__ == '__main__': unittest.main()
