"""Boundary unit tests for tail.Tail.read driven by a fake CLI executable.

The fake CLI is a real executable script, so the production subprocess/tempfile
path runs unmodified. Its behaviour is chosen per test via a JSON spec file whose
path is baked into the script; the script echoes back the --operation-id it
received (unless the spec overrides it) and records its argv for inspection.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from tail import Tail

C = 'coglet:' + 'cc' * 32
D = 'bb' * 32
MAX = 2**64 - 1

SCRIPT = '''#!{python}
import json, sys
spec = json.load(open({spec!r}))
args = sys.argv[1:]
json.dump(args, open({argv!r}, 'w'))
op_id = args[args.index('--operation-id') + 1]
if 'raw' in spec:
    sys.stdout.buffer.write(spec['raw'].encode('latin-1'))
else:
    body = spec['body']
    if spec.get('echo_operation_id', True):
        body['operation_id'] = op_id
    sys.stdout.write(json.dumps(body))
sys.exit(spec.get('exit', 0))
'''


def good(hex_='', next_offset=0, **over):
    value = {'version': 'local-2', 'op': 'manage.tail_log', 'receipt': {'state': 'applied'},
             'result': {'hex': hex_, 'next_offset': next_offset}}
    value.update(over)
    return value


class TailTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.dir = Path(self.temp.name)
        self.spec = self.dir / 'spec.json'
        self.argv = self.dir / 'argv.json'
        self.cli = self.dir / 'cli'
        self.cli.write_text(SCRIPT.format(python=sys.executable, spec=str(self.spec), argv=str(self.argv)))
        self.cli.chmod(0o700)
        self.socket = self.dir / 'operator.sock'
        self.tail = Tail(self.cli, self.socket)

    def tearDown(self):
        self.temp.cleanup()

    def run_cli(self, offset='0', **spec):
        self.spec.write_text(json.dumps(spec))
        return self.tail.read(C, D, offset)

    def body(self, body, offset='0', **spec):
        return self.run_cli(offset, body=body, **spec)

    # --- constructor ---------------------------------------------------
    def test_constructor_requires_absolute_executable_regular_file(self):
        with self.assertRaises(ValueError):
            Tail('relative/cli', self.socket)
        with self.assertRaises(FileNotFoundError):
            Tail(self.dir / 'missing', self.socket)
        plain = self.dir / 'plain'
        plain.write_text('x'); plain.chmod(0o600)
        with self.assertRaises(ValueError):
            Tail(plain, self.socket)
        with self.assertRaises(ValueError):
            Tail(self.dir, self.socket)  # directory, though traversable

    def test_constructor_resolves_symlink_and_absolutizes_socket(self):
        link = self.dir / 'link'
        link.symlink_to(self.cli)
        self.assertEqual(Tail(link, self.socket).executable, self.cli.resolve())
        relative = Tail(self.cli, 'rel.sock').socket
        self.assertTrue(relative.is_absolute())
        self.assertEqual(relative, Path('rel.sock').absolute())

    # --- cursor grammar ------------------------------------------------
    def test_cursor_grammar_rejects_before_spawning_cli(self):
        bad = ['', '-1', '+1', '01', '00', ' 1', '1 ', '1\n', '1.0', '0x10', '1e3', '١',
               str(2**64), '9' * 21, '9' * 25, None, 1, 0, b'0', 1.0, [], ['0']]
        with patch('tail.subprocess.run') as run:
            for offset in bad:
                with self.subTest(offset=offset), self.assertRaises(ValueError):
                    self.tail.read(C, D, offset)
            run.assert_not_called()

    def test_cursor_grammar_accepts_bounds_and_passes_verbatim(self):
        for offset in ['0', '1', '10', '123456789', str(2**63), str(MAX)]:
            with self.subTest(offset=offset):
                r = self.body(good('', int(offset)), offset)
                self.assertEqual(r, {'hex': '', 'next_offset': offset, 'from_offset': offset})
                args = json.loads(self.argv.read_text())
                self.assertEqual(args[args.index('--from-offset') + 1], offset)

    # --- argv construction --------------------------------------------
    def test_argv_shape_and_fresh_operation_ids(self):
        ids = []
        for _ in range(3):
            self.body(good())
            args = json.loads(self.argv.read_text())
            self.assertEqual(args[:2], ['attach', 'tail'])
            pairs = dict(zip(args[2::2], args[3::2]))
            self.assertEqual(pairs, {
                '--operator-socket': str(self.socket), '--operation-id': pairs['--operation-id'],
                '--device': D, '--target': C, '--from-offset': '0', '--timeout-ms': '1000'})
            self.assertRegex(pairs['--operation-id'], r'^[0-9a-f]{32}$')
            ids.append(pairs['--operation-id'])
        self.assertEqual(len(set(ids)), 3)

    def test_subprocess_is_not_shelled_and_has_no_stdin_and_timeout(self):
        captured = {}

        def fake(args, **kwargs):
            captured['args'], captured['kwargs'] = args, kwargs
            op = args[args.index('--operation-id') + 1]
            kwargs['stdout'].write(json.dumps(good(operation_id=op)).encode())
            return type('R', (), {'returncode': 0})()
        with patch('tail.subprocess.run', side_effect=fake):
            self.tail.read(C, D, '0')
        self.assertEqual(captured['args'][0], str(self.cli.resolve()))
        kw = captured['kwargs']
        self.assertFalse(kw.get('shell', False))
        self.assertEqual(kw['stdin'], subprocess.DEVNULL)
        self.assertEqual(kw['stderr'], subprocess.DEVNULL)
        self.assertEqual(kw['timeout'], 5)
        self.assertFalse(kw['check'])

    # --- receipt / op / version / operation_id ------------------------
    def test_success_returns_hex_and_string_cursors(self):
        r = self.body(good('6174746163680a', 7), '0')
        self.assertEqual(r, {'hex': '6174746163680a', 'next_offset': '7', 'from_offset': '0'})

    def test_rejects_wrong_version_op_or_receipt_state(self):
        cases = {
            'version': good(version='local-1'),
            'version_missing': {k: v for k, v in good().items() if k != 'version'},
            'op': good(op='manage.other'),
            'op_missing': {k: v for k, v in good().items() if k != 'op'},
            'state_pending': good(receipt={'state': 'pending'}),
            'state_rejected': good(receipt={'state': 'rejected'}),
            'state_case': good(receipt={'state': 'Applied'}),
            'receipt_empty': good(receipt={}),
            'receipt_missing': {k: v for k, v in good().items() if k != 'receipt'},
        }
        for name, body in cases.items():
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, 'not disclosed'):
                self.body(body)

    def test_rejects_operation_id_mismatch_or_absence(self):
        with self.assertRaisesRegex(ValueError, 'not disclosed'):
            self.body(good(operation_id='0' * 32), echo_operation_id=False)
        with self.assertRaisesRegex(ValueError, 'not disclosed'):
            self.body(good(), echo_operation_id=False)

    def test_rejects_nonzero_exit_even_with_valid_body(self):
        with self.assertRaisesRegex(ValueError, 'not disclosed'):
            self.body(good(), exit=1)

    def test_non_dict_receipt_is_not_silently_accepted(self):
        for receipt in [None, 'applied', ['applied'], 1]:
            with self.subTest(receipt=receipt), self.assertRaises((ValueError, AttributeError)):
                self.body(good(receipt=receipt))

    # --- strict JSON parsing ------------------------------------------
    def test_rejects_duplicate_keys_nonfinite_and_malformed_json(self):
        for raw in ['{"version":"local-2","version":"local-2"}', '{"a":NaN}', '{"a":Infinity}', '{"a":-Infinity}',
                    '', 'not json', '{"version":']:
            with self.subTest(raw=raw), self.assertRaises(ValueError):
                self.run_cli(raw=raw)

    # --- 1 MiB response bound -----------------------------------------
    def test_response_bound_exactly_1mib_passes_parse_and_one_more_fails(self):
        # Whitespace padding keeps the JSON valid, so only the size check can reject it.
        def emit(total):
            def fake(args, **kwargs):
                op = args[args.index('--operation-id') + 1]
                text = json.dumps(good(operation_id=op))
                kwargs['stdout'].write(text.encode() + b' ' * (total - len(text)))
                return type('R', (), {'returncode': 0})()
            return fake
        with patch('tail.subprocess.run', side_effect=emit(1048576)):
            self.assertEqual(self.tail.read(C, D, '0')['next_offset'], '0')
        with patch('tail.subprocess.run', side_effect=emit(1048577)), \
                self.assertRaisesRegex(ValueError, 'exceeds bound'):
            self.tail.read(C, D, '0')
        with patch('tail.subprocess.run', side_effect=emit(4 * 1048576)), \
                self.assertRaisesRegex(ValueError, 'exceeds bound'):
            self.tail.read(C, D, '0')

    def test_oversized_real_cli_output_is_rejected(self):
        with self.assertRaisesRegex(ValueError, 'exceeds bound'):
            self.run_cli(raw=' ' * 1048577)

    # --- hex / next_offset consistency --------------------------------
    def test_hex_grammar(self):
        bad = ['0', 'abc', 'AB', 'zz', '0x00', 'aa ', 'a\n', 'ａａ', None, 1, ['aa']]
        for data in bad:
            with self.subTest(hex=data), self.assertRaisesRegex(ValueError, 'Invalid disclosed'):
                self.body(good(data, 0))
        missing = good(); del missing['result']['hex']
        with self.assertRaisesRegex(ValueError, 'Invalid disclosed'):
            self.body(missing)

    def test_hex_over_65536_bytes_rejected_even_with_consistent_cursor(self):
        with self.assertRaisesRegex(ValueError, 'Invalid disclosed'):
            self.body(good('ab' * 65537, 65537), '0')

    def test_hex_maximum_of_65536_bytes_is_accepted(self):
        data = 'ab' * 65536
        r = self.body(good(data, 65536), '0')
        self.assertEqual(len(r['hex']), 131072)
        self.assertEqual(r['next_offset'], '65536')

    def test_next_offset_type_range_and_consistency(self):
        cases = [
            ('string', '2'), ('float', 2.0), ('bool_true', True), ('none', None), ('list', [2]),
            ('negative', -1), ('over_max', 2**64), ('short', 1), ('long', 3), ('unchanged', 0),
        ]
        for name, value in cases:
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, 'Invalid disclosed'):
                self.body(good('6869', value), '0')
        missing = good('6869'); del missing['result']['next_offset']
        with self.assertRaisesRegex(ValueError, 'Invalid disclosed'):
            self.body(missing)

    def test_next_offset_is_relative_to_from_offset(self):
        self.assertEqual(self.body(good('6869', 12), '10')['next_offset'], '12')
        with self.assertRaisesRegex(ValueError, 'Invalid disclosed'):
            self.body(good('6869', 2), '10')
        with self.assertRaisesRegex(ValueError, 'Invalid disclosed'):
            self.body(good('6869', 12), '11')

    def test_cursor_cannot_advance_past_uint64(self):
        with self.assertRaisesRegex(ValueError, 'Invalid disclosed'):
            self.body(good('6869', 2**64 + 1), str(MAX - 1))
        with self.assertRaisesRegex(ValueError, 'Invalid disclosed'):
            self.body(good('6869', 1), str(MAX))  # would need MAX+2
        self.assertEqual(self.body(good('', MAX), str(MAX))['next_offset'], str(MAX))
        self.assertEqual(self.body(good('68', MAX), str(MAX - 1))['next_offset'], str(MAX))

    def test_missing_or_non_dict_result_is_rejected(self):
        absent = good(); del absent['result']
        with self.assertRaises(ValueError):
            self.body(absent)
        with self.assertRaises((ValueError, AttributeError)):
            self.body(good(result=[]))

    def test_non_object_top_level_is_rejected(self):
        for raw in ['[]', 'null', '"x"', '1']:
            with self.subTest(raw=raw), self.assertRaises((ValueError, AttributeError)):
                self.run_cli(raw=raw)


if __name__ == '__main__':
    unittest.main()
