import copy
import json
import struct
import tempfile
import unittest
import zlib
from pathlib import Path

from make_example import ASSETS, example, fit_sheet
from validate import MAX_RAW, Invalid, bear, json_data, validate


class PackTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name) / 'pack'
        self.m = example(self.root)

    def save(self):
        (self.root / 'pack.json').write_text(json.dumps(self.m))

    def reject(self):
        self.save()
        with self.assertRaises((Invalid, ValueError)):
            validate(self.root)

    def test_clean_checkout_recipe_and_six_fits(self):
        self.assertEqual(validate(self.root), self.m)
        sheet = Path(self.tmp.name) / 'sheet.svg'
        fit_sheet(self.root, sheet)
        for a in self.m['avatars']:
            for o in self.m['outfits']:
                self.assertIn(f'{a["id"]}: {o["id"]}', sheet.read_text())
        self.assertEqual(len(self.m['colors']), 1)
        self.assertEqual(len(self.m['behaviors']), 1)

    def test_all_ten_bundled_bears(self):
        files = sorted(ASSETS.glob('[0-9]*.bear'))
        self.assertEqual(len(files), 10)
        for p in files:
            with self.subTest(p=p.name):
                self.assertEqual(bear(p)['version'], 1)

    def test_channel_and_role_registry_parity(self):
        from validate import CHANNELS, ROLES
        native = json.loads((ASSETS / 'behaviors.json').read_bytes())
        self.assertEqual(CHANNELS, {c['name'] for c in native['channels']})
        self.assertEqual(ROLES, json.loads((ASSETS / 'schemes.json').read_bytes())['roles'])

    def test_only_one_part_changes(self):
        for key in ('colors', 'behaviors', 'outfits'):
            original = copy.deepcopy(self.m)
            if key == 'colors':
                self.m[key][0]['roles']['main'] = '#123456'
            elif key == 'behaviors':
                self.m[key][0]['keys']['h_pitch'][1][1] = 4
            else:
                self.m[key][0]['fits']['biscuit']['scale'] = [0.8, 1, 1]
            self.save()
            validate(self.root)
            for other in ('avatars', 'styles', 'colors', 'behaviors', 'outfits'):
                if other != key:
                    self.assertEqual(self.m[other], original[other])
            self.m = original

    def test_unknown_keys_code_and_links(self):
        for key, value in [('script', 'doThings()'), ('shader', 'metal'), ('url', 'https://example.com/a')]:
            with self.subTest(key=key):
                self.m[key] = value
                self.reject()
                del self.m[key]
        self.m['colors'][0]['roles']['main'] = 'https://example.com/color'
        self.reject()

    def test_unlisted_file_and_symlink(self):
        p = self.root / 'run.py'
        p.write_text('print(1)')
        with self.assertRaises(Invalid):
            validate(self.root)
        p.unlink()
        p.symlink_to(self.root / 'biscuit.bear')
        with self.assertRaises(Invalid):
            validate(self.root)

    def test_executable_file(self):
        (self.root / 'pack.json').chmod(0o755)
        with self.assertRaises(Invalid):
            validate(self.root)

    def test_duplicate_and_nonfinite_json(self):
        for data in [b'{"version":1,"version":1}', b'{"x":NaN}', b'[]x', b'\xff', b'[' * 1000]:
            with self.subTest(data=data[:40]), self.assertRaises(Invalid):
                json_data(data)

    def test_versions_ids_choices_paths(self):
        mutations = [('version', True), ('version', 2), ('choice', {}), ('id', '../x')]
        for key, v in mutations:
            original = self.m[key]
            self.m[key] = v
            self.reject()
            self.m[key] = original
        self.m['avatars'][0]['file'] = '../biscuit.bear'
        self.reject()

    def test_behavior_limits_and_channels(self):
        b = self.m['behaviors'][0]
        for keys in [{'ear-code': [[0, 1]]}, {'h_pitch': [[1, 0], [0, 1]]},
                     {'h_pitch': [[0, 0], [3, 1]]}, {'h_pitch': [[0, 181]]},
                     {'b_sq': [[0, 0]]}, {'h_pitch': [[0, 0]] * 257}]:
            b['keys'] = keys
            self.reject()

    def test_outfit_bad_fit_and_geometry(self):
        o = self.m['outfits'][0]
        for point in ('ear-code', 'https://example.com'):
            o['point'] = point
            self.reject()
        o['point'] = 'chest'
        o['triangles'] = [[0, 1, 3]]
        self.reject()
        o['triangles'] = [[0, 1, 2]]
        o['fits']['biscuit']['scale'] = [0, 1, 1]
        self.reject()
        o['fits']['biscuit']['scale'] = [1, 1, 1]
        del o['fits']['biscuit']
        self.reject()

    def test_size_limits_and_deflate_bombs(self):
        p = self.root / 'biscuit.bear'
        original = p.read_bytes()
        cases = [b'BEA1', b'NOPE' + original[4:], original[:-1], original + b'x',
                 original[:12] + struct.pack('<I', MAX_RAW + 1) + original[16:]]
        comp = zlib.compressobj(wbits=-15)
        bomb = comp.compress(b'0' * (1 << 20)) + comp.flush()
        cases.append(b'BEA1' + struct.pack('<III', 2, len(bomb), 1) + b'{}' + bomb)
        for data in cases:
            p.write_bytes(data)
            with self.subTest(size=len(data)), self.assertRaises(Invalid):
                bear(p)
        p.write_bytes(original)
        with (self.root / 'pack.json').open('wb') as f:
            f.write(b' ' * ((1 << 20) + 1))
        with self.assertRaises(Invalid):
            validate(self.root)

    def test_hostile_mesh_and_rig(self):
        p = self.root / 'biscuit.bear'
        original = p.read_bytes()
        jn, _, _ = struct.unpack_from('<III', original, 4)
        h = json.loads(original[16:16 + jn])
        raw = zlib.decompress(original[16 + jn:], -15)
        def write(header, data):
            j = json.dumps(header).encode()
            c = zlib.compressobj(wbits=-15)
            z = c.compress(data) + c.flush()
            p.write_bytes(b'BEA1' + struct.pack('<III', len(j), len(z), len(data)) + j + z)
        for mutate in [lambda x: x['rig'].__setitem__('neck', []),
                       lambda x: x['eye'].__setitem__('grid', [0, 0]),
                       lambda x: x['blobs']['vertices'].__setitem__(1, len(raw) + 1),
                       lambda x: x.__setitem__('code', 'print(1)')]:
            changed = copy.deepcopy(h)
            mutate(changed)
            write(changed, raw)
            with self.assertRaises(Invalid):
                bear(p)
        data = bytearray(raw)
        struct.pack_into('<I', data, h['blobs']['indices'][0], h['verts'])
        write(h, data)
        with self.assertRaises(Invalid):
            bear(p)
        data = bytearray(raw)
        struct.pack_into('<f', data, 0, float('nan'))
        write(h, data)
        with self.assertRaises(Invalid):
            bear(p)


if __name__ == '__main__':
    unittest.main()
