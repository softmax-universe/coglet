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
from coglet_surface.codec import validate, encode_profile, decode_profile

class IntentCatalogContractTests(unittest.TestCase):
    def test_artifacts_current_and_catalog_loader(self):
        for rel, raw in outputs().items():
            self.assertEqual((ROOT / rel).read_bytes(), raw, rel)
        raw = (ROOT / 'spec/catalogs/intent.catalog.v2.json').read_bytes()
        pin = (ROOT / 'spec/catalogs/intent.catalog.v2.sha256').read_text().strip()
        cat = TrustedExtensionCatalog.from_pinned_bytes(raw, pin)
        self.assertEqual(set(cat.artifact['operations']), {'intent.request','intent.assign','intent.complete','intent.report','intent.cancel'})
        with self.assertRaises(ValueError): TrustedExtensionCatalog.from_pinned_bytes(raw, '0'*64)

    def test_old_catalog_pin_and_interpretation_unchanged(self):
        import hashlib
        raw = (ROOT / 'spec/catalogs/intent.catalog.v1.json').read_bytes()
        pin = '7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346'
        self.assertEqual(hashlib.sha256(raw).hexdigest(), pin)
        self.assertEqual((ROOT / 'spec/catalogs/intent.catalog.v1.sha256').read_text().strip(), pin)
        old = TrustedExtensionCatalog.from_pinned_bytes(raw, pin)
        browser = next(c['value'] for c in json.loads((ROOT / 'spec/fixtures/intent/cases.json').read_text())
                       if c['name'] == 'intent-browser-open')
        with self.assertRaises(ValueError):
            validate('intent-request', browser, old.artifact['rules'])

    def test_catalog_regexps_have_exact_size_end(self):
        cat = json.loads((ROOT / 'spec/catalogs/intent.catalog.v2.json').read_text())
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

    def test_browser_semantic_vectors_encoded_and_bounded(self):
        import re
        import ipaddress
        def syntax(text):
            if not text.startswith('open '): return False
            url = text[5:]
            if not url.isascii() or not 1 <= len(url) <= 2048: return False
            match = re.fullmatch(r'https://([a-z0-9.-]+)/([a-zA-Z0-9/._~-]*)', url)
            if not match: return False
            host, path = match.groups()
            if '.' not in host or len(host) > 253 or all(c in '0123456789.' for c in host): return False
            if all(re.fullmatch(r'(?:[0-9]+|0x[0-9a-f]+)', label) for label in host.split('.')): return False
            try: ipaddress.ip_address(host); return False
            except ValueError: pass
            if any(not re.fullmatch(r'[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?', label) for label in host.split('.')): return False
            return not any(p in ('.','..') for p in path.split('/'))
        cases = json.loads((ROOT / 'spec/fixtures/intent/browser-command.fixture').read_text())
        self.assertEqual(len(cases), 52)
        for c in cases:
            with self.subTest(text=c['text']):
                raw = encode_profile(c['text'])
                self.assertEqual(decode_profile(raw), c['text'])
                self.assertEqual(syntax(decode_profile(raw)), c['valid'])

    def test_fixtures_cddl_json_and_catalog_ir(self):
        schema = json.loads((ROOT / 'spec/messages/intent.schema.json').read_text())
        cat = json.loads((ROOT / 'spec/catalogs/intent.catalog.v2.json').read_text())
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
                raw = bytes.fromhex(case['cbor_hex'])
                self.assertEqual(cbor2.dumps(value,canonical=True), raw)
                try:
                    decoded = decode_profile(raw)
                except ValueError:
                    self.assertFalse(valid, 'valid fixture violates common profile')
                else:
                    self.assertEqual(decoded, value)
                    self.assertEqual(encode_profile(decoded), raw)
                counts[valid]+=1
        print('intent fixtures:',counts)

if __name__ == '__main__': unittest.main()
