import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[3]
import sys
sys.path.insert(0, str(ROOT / 'codegen'))
from fixtures import cases as load_cases, shape_valid
from contracts import fixture_paths


class CodecTests(unittest.TestCase):
    def test_fixtures(self):
        self.assertIsNotNone(importlib.util.find_spec('coglet_surface.codec'), 'missing codec')
        from coglet_surface.codec import decode, encode, decode_profile
        valid = invalid = wire = skipped = semantic = 0
        for path in fixture_paths(ROOT, target='python'):
            cases = load_cases(path)
            if cases is None:
                skipped += 1
                continue
            for case in cases:
                semantic += bool(case.get('semantic'))
                with self.subTest(file=str(path), case=case['name']):
                    if 'valid' not in case:
                        with self.assertRaises(ValueError):
                            decode_profile(bytes.fromhex(case['cbor_hex']))
                        wire += 1
                    elif shape_valid(case):
                        raw = encode(case['type'], case['value'])
                        self.assertEqual(encode(case['type'], decode(case['type'], raw)), raw)
                        if 'cbor_hex' in case:
                            self.assertEqual(raw, bytes.fromhex(case['cbor_hex']))
                        valid += 1
                    else:
                        with self.assertRaises(ValueError):
                            encode(case['type'], case['value'])
                        import cbor2
                        with self.assertRaises(ValueError):
                            decode(case['type'], cbor2.dumps(case['value']))
                        if 'cbor_hex' in case:
                            with self.assertRaises(ValueError):
                                decode(case['type'], bytes.fromhex(case['cbor_hex']))
                        invalid += 1
        self.assertGreater(valid, 0)
        print(f'Python fixtures: {valid} shape-valid, {invalid} shape-invalid, {wire} wire-invalid, {semantic} protocol-semantic, {skipped} semantic-vectors-v1 files skipped')

    def test_generated_dataclasses(self):
        from coglet_surface import generated as g
        for family in ('common', 'surface'):
            cases = load_cases(ROOT / 'spec/fixtures' / family / 'cases.json')
            typed = [case for case in cases if case['valid'] and case['type'] in g.RECORDS]
            self.assertTrue(typed, family)
            for case in typed:
                with self.subTest(family=family, case=case['name']):
                    raw = bytes.fromhex(case['cbor_hex'])
                    for cls in g.RECORDS[case['type']]:
                        try:
                            obj = cls.from_cbor(raw)
                        except (TypeError, ValueError, KeyError):
                            continue
                        self.assertEqual(obj.to_cbor(), raw)
                        break
                    else:
                        self.fail('no generated dataclass decoded ' + case['name'])

    def test_profile_guards(self):
        from coglet_surface.codec import decode_profile, encode_profile
        for raw in ('d9d9f700', 'f814', 'f815', 'f816', 'a16161d9d9f700',
                    '3b8000000000000000', '9bffffffffffffffff', '81' * 66 + '00'):
            with self.subTest(raw=raw), self.assertRaises(ValueError):
                decode_profile(bytes.fromhex(raw))
        for value in (b'a', 1.0, {1: 'x'}, 2**64, -(2**63)-1, float('nan')):
            with self.subTest(value=value), self.assertRaises(ValueError):
                encode_profile(value)


if __name__ == '__main__':
    unittest.main()
