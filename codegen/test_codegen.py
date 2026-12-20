import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class GeneratorTests(unittest.TestCase):
    def test_parse_common_and_refuse_unsupported(self):
        self.assertTrue((ROOT / 'codegen/generate.py').exists(), 'missing CDDL generator')
        spec = importlib.util.spec_from_file_location('generate', ROOT / 'codegen/generate.py')
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        rules = module.parse((ROOT / 'spec/messages/common.cddl').read_text())
        self.assertEqual(rules['uint64'], {'op': 'range', 'min': 0, 'max': 18446744073709551615})
        self.assertEqual(rules['event']['fields'][0]['name'], 'source')
        with self.assertRaises(ValueError):
            module.parse('bad = bstr .cbor any')
    def test_check_detects_stale_and_is_read_only(self):
        import shutil
        import subprocess
        import sys
        import tempfile
        with tempfile.TemporaryDirectory(dir=ROOT) as temp:
            root = Path(temp)
            (root / 'codegen').mkdir()
            for filename in ('generate.py', 'cddl.py', 'contracts.py', 'emit_go.py', 'target_ir.py', 'swift.py', 'domains.py'):
                shutil.copy(ROOT / 'codegen' / filename, root / 'codegen' / filename)
            (root / 'codegen/contracts.json').write_text('{"test":"generated"}')
            (root / 'spec/fixtures/test').mkdir(parents=True)
            (root / 'spec/fixtures/test/cases.json').write_text('[]')
            (root / 'spec/messages').mkdir(parents=True)
            (root / 'spec/messages/test.cddl').write_text('thing = {name: tstr}')
            cmd = [sys.executable, str(root / 'codegen/generate.py')]
            subprocess.run(cmd, check=True, capture_output=True)
            subprocess.run(cmd + ['--check'], check=True, capture_output=True)
            out = root / 'sdk/surface-python/coglet_surface/generated.py'
            out.write_text(out.read_text() + '# stale\n')
            result = subprocess.run(cmd + ['--check'], capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('stale generated files', result.stderr)
            self.assertTrue(out.read_text().endswith('# stale\n'))
            subprocess.run(cmd, check=True, capture_output=True)
            subprocess.run(cmd + ['--check'], check=True, capture_output=True)
            legacy_paths = [
                'sdk/surface-swift/Sources/CogletTypes/Generated/Types.swift',
                'crates/coglet-types/src/generated.rs',
                'crates/coglet-types/src/generated/types_removed.rs',
                'sdk/surface-go/types/generated.go',
                'sdk/surface-go/types/generated_removed_types.go',
            ]
            for relative in legacy_paths:
                (root / relative).write_text('// legacy\n')
            handwritten = root / 'sdk/surface-go/types/custom.go'
            handwritten.write_text('// keep\n')
            result = subprocess.run(cmd + ['--check'], capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('stale generated files', result.stderr)
            for relative in legacy_paths:
                self.assertIn(relative, result.stderr)
                self.assertEqual((root / relative).read_text(), '// legacy\n')
            subprocess.run(cmd, check=True, capture_output=True)
            for relative in legacy_paths:
                self.assertFalse((root / relative).exists())
            self.assertEqual(handwritten.read_text(), '// keep\n')
            subprocess.run(cmd + ['--check'], check=True, capture_output=True)


if __name__ == '__main__':
    unittest.main()
