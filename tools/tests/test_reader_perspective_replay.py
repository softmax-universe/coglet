"""Subprocess acceptance for the offline reader-perspective command."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
CLI = ROOT / 'tools/reader_perspective_replay.py'
SDK = ROOT / 'sdk/surface-python/coglet_surface/reader_perspective.py'
FILE_LIMIT = 1_048_576


def record(text='{r}', reader='r', bindings=None):
    return dict(text=text, reader=reader, bindings=[] if bindings is None else bindings)


def recording(*records):
    return dict(version=1, records=list(records))


class ReplayTests(unittest.TestCase):
    def run_cli(self, value=None, raw=None):
        if raw is None:
            raw = json.dumps(value, ensure_ascii=False).encode('utf-8')
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'recording.json'
            path.write_bytes(raw)
            before = hashlib.sha256(raw).digest()
            env = {key: value for key, value in os.environ.items()
                   if key not in ('PYTHONPATH', 'PYTHONHOME')}
            # -I proves no installed package, user site or PYTHONPATH is needed.
            result = subprocess.run([sys.executable, '-I', str(CLI), str(path)],
                                    cwd=directory, env=env, capture_output=True,
                                    timeout=10)
            self.assertEqual(hashlib.sha256(path.read_bytes()).digest(), before)
            return result

    def renders(self, records, expected):
        result = self.run_cli(recording(*records))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b'')
        self.assertEqual(json.loads(result.stdout), {'rendered': expected})
        return result.stdout

    def refuses(self, reason, value=None, raw=None):
        result = self.run_cli(value, raw)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(result.stdout, b'')
        self.assertEqual(result.stderr, ('{"error":"' + reason + '"}\n').encode())

    def test_ordinary_references_and_explicit_readers(self):
        self.renders([record('{r} met {s} and {unknown}.', bindings=[['s', 'Sam']]),
                      record('{r} met {s}.', reader='s', bindings=[['r', 'Rae']])],
                     ['You met Sam and unknown.', 'Rae met you.'])

    def test_quotes_and_malformed_references(self):
        cases = [
            ('"{r}" {r}', '"{r}" you'),
            ('"{r}', '"{r}'),
            ('{} {{r}} {unfinished', '{} {you} {unfinished'),
            ('{a"{r}"} {r}', '{a"{r}"} you'),
            ('\\"{r}', '\\"you'),
            ('\\\\"{r}', '\\\\"{r}'),
        ]
        self.renders([record(text) for text, _ in cases], [out for _, out in cases])

    def test_sentence_casing_and_opaque_names(self):
        self.renders([record('{r}. {r}! {r}? {r}; {r}\n{r}'),
                      record('{s}{r}', bindings=[['s', '{r}. ']]),
                      record('{s} {r}', bindings=[['s', '"<b>\\']])],
                     ['You. You! You? You; you\nyou', '{r}. You', '"<b>\\ you'])

    def test_unicode_exact_bytes_no_normalization_or_casefold(self):
        self.renders([record('{é} {e\u0301} {R} {r} {猫}', reader='é',
                             bindings=[['e\u0301', 'decomposed'], ['R', 'upper'],
                                       ['r', 'lower'], ['猫', '🐈']])],
                     ['You decomposed upper lower 🐈'])

    def test_deterministic_rerun_and_unchanged_source(self):
        before = SDK.read_bytes()
        value = recording(record('{é} "{é}" {s}', 'é', [['s', '{opaque}']]))
        first = self.run_cli(value)
        second = self.run_cli(value)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual((first.stdout, first.stderr), (second.stdout, second.stderr))
        self.assertEqual(SDK.read_bytes(), before)

    def test_no_membership_or_authorization_inference(self):
        self.renders([record('{stranger}', reader='not-in-bindings')], ['stranger'])
        self.refuses('invalid_fields', recording(dict(record(), known_by=['r'])))

    def test_empty_records_and_empty_names(self):
        self.renders([], [])
        self.renders([record('{s}', bindings=[['s', '']])], [''])

    def test_duplicate_keys_and_trailing_data(self):
        self.refuses('duplicate_key', raw=b'{"version":1,"version":1,"records":[]}')
        self.refuses('duplicate_key', raw=b'{"version":1,"records":[{"text":"", "te\\u0078t":"", "reader":"r","bindings":[]}]}')
        self.refuses('invalid_json', raw=b'{"version":1,"records":[]} {}')

    def test_strict_fields_types_and_nonfinite_numbers(self):
        cases = [('invalid_fields', {}), ('invalid_version', dict(version=True, records=[])),
                 ('invalid_records', dict(version=1, records={})),
                 ('invalid_record', recording(record(text=3))),
                 ('invalid_record', recording(record(reader=None))),
                 ('invalid_binding', recording(record(bindings={}))),
                 ('invalid_binding', recording(record(bindings=[['a', 3]]))),
                 ('invalid_binding', recording(record(bindings=[['a']]))),
                 ('invalid_fields', recording(dict(record(), extra=True)))]
        for reason, value in cases:
            with self.subTest(value=value):
                self.refuses(reason, value)
        for raw in (b'NaN', b'Infinity', b'-Infinity', b'1' * 100):
            self.refuses('invalid_json', raw=raw)
        for raw in (b'', b'{]', b'['):
            self.refuses('invalid_json', raw=raw)

    def test_unicode_refusals(self):
        self.refuses('invalid_unicode', raw=b'\xff')
        for field in ('text', 'reader', 'bindings'):
            value = record()
            value[field] = [['s', '\ud800']] if field == 'bindings' else '\udfff'
            self.refuses('invalid_unicode', raw=json.dumps(recording(value)).encode())
        self.refuses('invalid_unicode', raw=b'{"\\ud800":1}')

    def test_duplicate_binding_and_no_partial_output(self):
        self.refuses('duplicate_id', recording(record('valid first'),
                     record(bindings=[['s', 'one'], ['s', 'two']])))
        self.refuses('invalid_reader', recording(record('valid'), record(reader='')))

    def test_record_count_boundary(self):
        self.renders([record('') for _ in range(256)], [''] * 256)
        self.refuses('too_many_items', recording(*[record('') for _ in range(257)]))

    def test_binding_count_boundary(self):
        bindings = [[str(i), str(i)] for i in range(256)]
        self.renders([record('{255}', bindings=bindings)], ['255'])
        self.refuses('too_many_items', recording(record(bindings=bindings + [['more', 'x']])))

    def test_id_name_and_input_byte_boundaries(self):
        self.renders([record('{s}', reader='é' * 64, bindings=[['s', '🐈' * 64]]),
                      record('é' * 8192), record('{' + 'é' * 64 + '}', reader='é' * 64)],
                     ['🐈' * 64, 'é' * 8192, 'You'])
        self.refuses('invalid_reader', recording(record(reader='é' * 64 + 'a')))
        self.refuses('invalid_id', recording(record(bindings=[['é' * 64 + 'a', 'n']])))
        self.refuses('invalid_id', recording(record('{' + 'a' * 129 + '}')))
        self.refuses('name_too_large', recording(record(bindings=[['s', '🐈' * 64 + 'a']])))
        self.refuses('input_too_large', recording(record('é' * 8192 + 'a')))

    def test_sdk_output_boundary(self):
        name = 'n' * 256
        self.renders([record('{s}' * 256, bindings=[['s', name]])], [name * 256])
        self.refuses('output_too_large', recording(record('{s}' * 256 + 'a',
                                                        bindings=[['s', name]])))

    def test_file_byte_boundary(self):
        base = b'{"version":1,"records":[]}'
        self.renders([], [])
        result = self.run_cli(raw=base + b' ' * (FILE_LIMIT - len(base)))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.refuses('file_too_large', raw=base + b' ' * (FILE_LIMIT + 1 - len(base)))

    def test_depth_boundary_and_quoted_delimiters(self):
        # Invalid schema, but eight levels pass the resource scan.
        self.refuses('invalid_fields', raw=b'[' * 8 + b']' * 8)
        self.refuses('too_deep', raw=b'[' * 9 + b']' * 9)
        self.renders([record('[' * 100 + '"' + '}' * 100)],
                     ['[' * 100 + '"' + '}' * 100])

    def test_total_report_limit_includes_json_escaping(self):
        # 16 outputs at 65536 bytes each already exceed the 1 MiB report
        # once framing is included. All individual renders are valid.
        r = record('{s}' * 256, bindings=[['s', 'n' * 256]])
        self.renders([r] * 15, ['n' * 65536] * 15)
        self.refuses('report_too_large', recording(*[r] * 16))
        escaped = record('{s}' * 256, bindings=[['s', '\x00' * 256]])
        self.refuses('report_too_large', recording(*[escaped] * 3))

    def test_missing_file_refusal(self):
        result = subprocess.run([sys.executable, str(CLI), '/does-not-exist/recording'],
                                capture_output=True, timeout=10)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b'')
        self.assertEqual(result.stderr, b'{"error":"input_io"}\n')


if __name__ == '__main__':
    unittest.main()
