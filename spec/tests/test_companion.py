"""ADR-0049 companion contracts: schema/catalog currency and fail-closed fixtures.

Shape contracts only. No ScreenCaptureKit, overlay renderer, browser extension,
MCP host or GUI automation is qualified here.
"""
import hashlib
import json
from pathlib import Path
import sys
import unittest

import cbor2
from jsonschema import Draft202012Validator
from reference_cddl import Schema, ValidationError

from build_companion import BINDINGS, CATALOGS, FAMILIES, outputs

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'sdk/surface-python'))
from coglet_surface.codec import decode, validate  # noqa: E402
sys.path.insert(0, str(ROOT / 'codegen'))
from cddl import parse_files  # noqa: E402
from contracts import schema_paths  # noqa: E402

# Spec proof covers every generated companion family, including Swift/Rust-only
# macos and mcp. Adapter emit is covered by each target's fixture suite.
FULL_RULES = parse_files({p.stem: p.read_text() for p in schema_paths(ROOT)})

FROZEN = ['spec/capabilities/bindings.json', 'spec/capabilities/bindings.md',
          'spec/conventions.md', 'spec/abi.md']


def cddl(family, rule):
    return Schema(f'companion-root = {rule}\n' + (ROOT / f'spec/messages/{family}.cddl').read_text())


class CompanionTests(unittest.TestCase):
    def test_generated_artifacts_are_current(self):
        for rel, raw in outputs().items():
            self.assertEqual((ROOT / rel).read_bytes(), raw, rel)

    def test_frozen_v0_does_not_name_companion_operations(self):
        for rel in FROZEN:
            text = (ROOT / rel).read_text()
            for family in FAMILIES:
                for op in BINDINGS[family]['operations']:
                    self.assertNotIn(op, text, f'{rel} must stay frozen: {op}')

    def test_catalogs_are_closed_single_namespace_and_pinned(self):
        for family in FAMILIES:
            raw = (ROOT / CATALOGS / f'{family}.catalog.v1.json').read_bytes()
            pin = (ROOT / CATALOGS / f'{family}.catalog.v1.sha256').read_text().strip()
            self.assertEqual(hashlib.sha256(raw).hexdigest(), pin)
            self.assertLessEqual(len(raw), 1_048_576)
            cat = json.loads(raw)
            self.assertEqual(set(cat), {'version', 'namespace', 'entries', 'schemas', 'rules', 'operations'})
            self.assertEqual((cat['version'], cat['namespace']), (1, family))
            names = list(cat['entries']) + list(cat['operations']) + [r for v in cat['entries'].values() for r in v]
            for name in names:
                parts = name.split('.')
                self.assertEqual(len(parts), 2, name)
                self.assertEqual(parts[0], family, name)
            for op in cat['operations'].values():
                self.assertTrue(op['single_owner'])
                self.assertEqual(op['direction'] == 'event', 'output' not in op)
                for res in op['resources']: self.assertIn(res, cat['entries'][op['entry']])
            def closed(n):
                self.assertIn(n['op'], {'record', 'ref', 'union', 'intersection', 'array', 'primitive',
                                        'range', 'size', 'literal', 'regexp'})
                if n['op'] == 'primitive': self.assertIn(n['name'], {'tstr', 'bool', 'null'})
                if n['op'] == 'array': self.assertLessEqual(n['max'], 262144); closed(n['item'])
                if n['op'] == 'ref': self.assertIn(n['name'], cat['rules'])
                for f in n.get('fields', []): closed(f['type'])
                for x in n.get('items', []): closed(x)
            for n in cat['rules'].values(): closed(n)
        # Exclusive resources named by the card.
        overlay = json.loads((ROOT / CATALOGS / 'overlay.catalog.v1.json').read_text())
        self.assertEqual(overlay['entries'], {'overlay.control': ['overlay.surface']})
        macos = json.loads((ROOT / CATALOGS / 'macos.catalog.v1.json').read_text())
        self.assertEqual(macos['operations']['macos.step']['resources'], ['macos.gui'])

    def test_fixtures_agree_across_cddl_json_schema_and_generated_codec(self):
        counts = {True: 0, False: 0}
        for family in FAMILIES:
            schema = json.loads((ROOT / f'spec/messages/{family}.schema.json').read_text())
            Draft202012Validator.check_schema(schema)
            oracles, validators = {}, {}
            for case in json.loads((ROOT / f'spec/fixtures/{family}/cases.json').read_text()):
                rule, valid, value = case['type'], case['valid'], case['value']
                with self.subTest(case=case['name']):
                    if rule not in validators:
                        validators[rule] = Draft202012Validator(dict(schema, **{'$ref': '#/$defs/' + rule}))
                        oracles[rule] = cddl(family, rule)
                    self.assertEqual(validators[rule].is_valid(value), valid, 'JSON Schema')
                    try: oracles[rule].validate_cbor(cbor2.dumps(value)); cd = True
                    except ValidationError: cd = False
                    self.assertEqual(cd, valid, 'CDDL')
                    try: validate(rule, value, schema=FULL_RULES); gen = True
                    except ValueError: gen = False
                    self.assertEqual(gen, valid, 'generated codec')
                    if valid: self.assertEqual(cbor2.dumps(value, canonical=True).hex(), case['cbor_hex'])
                    counts[valid] += 1
        self.assertGreater(counts[False], 300)
        print(f'companion fixtures: {counts[True]} positive, {counts[False]} negative')

    def test_wire_floats_and_byte_strings_fail_closed(self):
        point = {'id': 'o1', 'display_id': 1, 'x_milli': 5000, 'y_milli': 5000, 'duration_ms': 500}
        oracle = cddl('overlay', 'overlay-point')
        oracle.validate_cbor(cbor2.dumps(point))
        decode('overlay-point', cbor2.dumps(point, canonical=True))
        bad = [
            cbor2.dumps(dict(point, x_milli=5000.0)),  # integer-valued float
            cbor2.dumps(dict(point, x_milli=0.5)),
            cbor2.dumps(dict(point, id=b'o1')),  # major type 2
            cbor2.dumps(dict(point, image=b'\x89PNG')),
        ]
        for raw in bad:
            with self.subTest(raw=raw.hex()):
                with self.assertRaises(ValidationError): oracle.validate_cbor(raw)
                with self.assertRaises(ValueError): decode('overlay-point', raw)
        frame = {'frame_id': '0' * 32, 'sha256': b'\x00' * 32, 'trigger': 'ptt',
                 'bounds': {'display_id': 1, 'x': 0, 'y': 0, 'width': 1, 'height': 1, 'scale_milli': 2000},
                 'app_bundle_id': 'x', 'expires_ms': 1}
        with self.assertRaises(ValidationError): cddl('screen', 'screen-frame-ready').validate_cbor(cbor2.dumps(frame))
        with self.assertRaises(ValueError): decode('screen-frame-ready', cbor2.dumps(frame))


if __name__ == '__main__':
    unittest.main(verbosity=2)
