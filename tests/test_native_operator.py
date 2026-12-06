"""Validation/orchestration tests only: mocked evaluation is NOT native proof."""
from copy import deepcopy
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / 'sim'), str(ROOT / 'sdk' / 'surface-python')]
from coglet_sim import native_operator as operator


class NativeOperatorTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.tool = self.base / 'tool'
        self.tool.write_text('#!/bin/sh\nexit 1\n')
        self.tool.chmod(0o700)
        self.output = self.base / 'output'
        self.output.mkdir()
        self.request_path = self.base / 'request.json'
        self.coglet = 'coglet:' + 'b' * 64
        self.files = {
            'manifest.json': json.dumps({'id': self.coglet, 'budgets': {}}).encode().hex(),
            'bin/step.wasm': b'\0asm\x01\0\0\0'.hex(),
            'aux/data': '00ff',
        }
        self.request = dict(version=1, code_files=self.files, coglet=self.coglet,
                            world='gridbot', seed=0, max_steps=16, minimum_actions=1,
                            daemon=str(self.tool), proof=str(self.tool))

    def raw(self, request=None):
        return json.dumps(self.request if request is None else request).encode()

    def test_valid_boundaries_and_exact_bundle(self):
        for world, seed, steps in [('gridbot', 0, 1), ('cartpole', 2**64 - 1, 1024)]:
            request = dict(self.request, world=world, seed=seed, max_steps=steps)
            parsed, bundle, tools = operator.validate_request(self.raw(request))
            self.assertEqual(parsed, request)
            self.assertEqual(bundle.files(), self.files)
            self.assertEqual(tools.daemon, self.tool)

    def test_reject_field_shapes_and_values(self):
        bad = {
            'version': [True, 1.0, 0, 2, '1', None],
            'coglet': ['coglet:' + 'B' * 64, self.coglet + '\n', 'b' * 64, None],
            'world': ['unknown', '', [], None],
            'seed': [True, -1, 2**64, 1.0, '1'],
            'max_steps': [True, 0, 1025, 1.0, None],
            'minimum_actions': [False, 0, -1, 1.0, None],
            'daemon': ['tool', '', '/nonexistent/native-tool', str(self.base), None, '/a\0b'],
            'proof': ['tool', '', '/nonexistent/native-tool', None],
            'code_files': [None, [], {}, {'bin/step.wasm': 'AA'}, {'/bad': '00'}],
        }
        for key, values in bad.items():
            for value in values:
                with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                    operator.validate_request(self.raw(dict(self.request, **{key: value})))
        self.tool.chmod(0o600)
        with self.assertRaises(ValueError):
            operator.validate_request(self.raw())

    def test_reject_missing_unknown_duplicate_and_non_json(self):
        for field in self.request:
            request = dict(self.request)
            del request[field]
            with self.subTest(missing=field), self.assertRaises(ValueError):
                operator.validate_request(self.raw(request))
        for extra in ['result', 'passed', 'archive', 'request_sha256']:
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                operator.validate_request(self.raw(dict(self.request, **{extra: True})))
        raw = self.raw()
        for invalid in [b'[]', b'null', b'{}', b'\xff', raw + b'{}',
                        b'{"version":1,' + raw[1:],
                        raw.replace(b'"seed": 0', b'"seed": NaN'),
                        raw.replace(b'"seed": 0', b'"seed": Infinity'),
                        raw.replace(b'"aux/data": "00ff"',
                                    b'"aux/data": "00ff", "aux/data": "00ff"')]:
            with self.subTest(raw=invalid), self.assertRaises(ValueError):
                operator.validate_request(invalid)

    def test_reject_bundle_mutations_and_identity_mismatch(self):
        for key, value in [('aux/data', 'FF'), ('aux/data', '0'), ('../evil', '00'),
                           ('bin', '00'), ('bin/step.wasm', '0000')]:
            request = deepcopy(self.request)
            request['code_files'][key] = value
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                operator.validate_request(self.raw(request))
        with self.assertRaises(ValueError):
            operator.validate_request(self.raw(dict(self.request, coglet='coglet:' + 'a' * 64)))

    def test_exact_invocation_and_byte_hashes(self):
        raw = b' \n' + self.raw() + b'\n'
        self.request_path.write_bytes(raw)
        archive_bytes = b'{"independent": "archive bytes"}\n'
        unsigned = {'passed': False, 'failure': 'minimum_actions'}
        def evaluator(*args, **kwargs):
            self.assertEqual(args, (self.output, operator.evaluation.NativeTools(self.tool, self.tool),
                                    bytes.fromhex(self.files['bin/step.wasm'])))
            self.assertEqual(kwargs, dict(world='gridbot', seed=0, max_steps=16,
                             minimum_actions=1, coglet=self.coglet,
                             archive=self.output / 'archive.json', code_files=self.files))
            kwargs['archive'].write_bytes(archive_bytes)
            return unsigned
        env = dict(os.environ)
        with patch.object(operator.evaluation, 'evaluate', side_effect=evaluator) as evaluate:
            self.assertEqual(operator.main([str(self.request_path), str(self.output)]), 0)
        evaluate.assert_called_once()
        self.assertEqual(dict(os.environ), env)
        report = json.loads((self.output / 'result.json').read_bytes())
        self.assertEqual(report, dict(version=1, request_sha256=sha256(raw).hexdigest(),
                         result=unsigned, archive_sha256=sha256(archive_bytes).hexdigest()))

    def test_invalid_output_never_evaluates(self):
        self.request_path.write_bytes(self.raw())
        (self.output / '.hidden').touch()
        for output in [self.output, self.base / 'missing', self.request_path]:
            with self.subTest(output=output), patch.object(operator.evaluation, 'evaluate') as evaluate:
                with self.assertRaises(ValueError):
                    operator.acquire(self.request_path, output)
                evaluate.assert_not_called()

    def test_failure_has_no_retry_or_report(self):
        self.request_path.write_bytes(self.raw())
        for failure in [RuntimeError('native failed'), None]:
            with self.subTest(failure=failure), patch.object(operator.evaluation, 'evaluate',
                     side_effect=failure, return_value={'passed': True}) as evaluate:
                self.assertEqual(operator.main([str(self.request_path), str(self.output)]), 1)
                evaluate.assert_called_once()
                self.assertFalse((self.output / 'result.json').exists())

    def test_isolated_cli_validation_and_usage(self):
        script = ROOT / 'sim/coglet_sim/native_operator.py'
        self.request_path.write_bytes(self.raw(dict(self.request, result={'passed': True})))
        for args, expected in [([], 2), ([str(self.request_path), str(self.output)], 1)]:
            completed = subprocess.run([sys.executable, '-I', str(script), *args],
                                       capture_output=True, text=True)
            self.assertEqual(completed.returncode, expected, completed.stderr)
            self.assertFalse((self.output / 'result.json').exists())


if __name__ == '__main__':
    unittest.main()
