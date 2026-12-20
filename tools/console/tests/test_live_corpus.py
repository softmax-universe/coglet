"""Live-export contract parity (Python side).

Drives tests/live_export_corpus.json through LiveExport.snapshot (the real
read path: private temp file, strict JSON, freshness, project, schema parse)
with time.time patched to the corpus `now`. The same corpus is driven through
consoleToSnapshot by surfaces/observability-ui/test/console-adapter-corpus.test.mjs,
so any drift between the two hand-written validators fails one of them.
Test-only: no production behavior is asserted beyond accept/reject.
"""
import copy
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from live import LiveExport

CORPUS = json.loads((Path(__file__).resolve().parent / 'live_export_corpus.json').read_text())
NOW = CORPUS['now']


def _at(doc, path):
    cur = doc
    for seg in path:
        cur = cur[seg]
    return cur


def _target(i):
    return {'coglet': 'coglet:' + '%064x' % i, 'device': 'bb' * 32, 'connected': True, 'events': []}


def _event(i):
    return {'source': 'surface:' + 'd' * 64, 'target': 'coglet:' + 'cc' * 32, 'seq': str(i),
            'kind': 'k', 'correlation_id': '11' * 16}


def resolve(doc, value):
    if isinstance(value, dict):
        if '$now' in value:
            n = value['$now']
            return NOW + n
        if '$targets' in value:
            return [_target(i) for i in range(1, value['$targets'] + 1)]
        if '$events' in value:
            return [_event(i) for i in range(value['$events'])]
        if '$clone' in value:
            return copy.deepcopy(_at(doc, value['$clone']))
    return value


def build(ops):
    doc = copy.deepcopy(CORPUS['base'])
    doc['published_at'] = NOW  # base's {"$now": 0} placeholder
    for o in ops:
        parent = _at(doc, o['path'][:-1])
        last = o['path'][-1]
        if o['op'] == 'set':
            parent[last] = resolve(doc, o['value'])
        elif o['op'] == 'append':
            parent[last].append(resolve(doc, o['value']))
        elif o['op'] == 'delete':
            del parent[last]
        else:
            raise AssertionError(o['op'])
    return doc


def decide(text, now=NOW):
    """'accept' or 'reject' for the exact JSON text, via the real file reader."""
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / 'console.json'
        path.write_text(text)
        path.chmod(0o600)
        with patch('live.time.time', return_value=now):
            try:
                LiveExport(path).snapshot()
            except (ValueError, TypeError, AttributeError, KeyError):
                return 'reject'
    return 'accept'


class LiveCorpusTests(unittest.TestCase):
    def test_corpus_has_expected_breadth(self):
        self.assertGreaterEqual(len(CORPUS['valid']), 8)
        self.assertGreaterEqual(len(CORPUS['invalid']), 60)
        self.assertGreaterEqual(len(CORPUS['known_divergence']), 1)
        names = [c['name'] for k in ('valid', 'invalid', 'known_divergence', 'raw') for c in CORPUS[k]]
        self.assertEqual(len(names), len(set(names)), 'case names must be unique')

    def test_valid_documents_accepted(self):
        for c in CORPUS['valid']:
            with self.subTest(case=c['name']):
                self.assertEqual(decide(json.dumps(build(c['ops']))), 'accept')

    def test_invalid_documents_rejected(self):
        for c in CORPUS['invalid']:
            with self.subTest(case=c['name']):
                self.assertEqual(decide(json.dumps(build(c['ops']))), 'reject')

    def test_known_divergences_pin_python_decision(self):
        for c in CORPUS['known_divergence']:
            with self.subTest(case=c['name']):
                self.assertTrue(c['reason'])
                self.assertNotEqual(c['python'], c['js'], 'a divergence must actually differ')
                self.assertEqual(decide(json.dumps(build(c['ops']))), c['python'])

    def test_raw_texts(self):
        for c in CORPUS['raw']:
            with self.subTest(case=c['name']):
                self.assertTrue(c['reason'])
                self.assertEqual(decide(c['text'].replace('$NOW', str(NOW))), c['python'])

    def test_freshness_window_is_closed_minus2_to_plus8(self):
        text = json.dumps(build([]))
        for offset in range(-12, 13):
            with self.subTest(now_minus_published=offset):
                expected = 'accept' if -2 <= offset <= 8 else 'reject'
                self.assertEqual(decide(text, NOW + offset), expected)
        for c in CORPUS['freshness_fractional_now']:
            with self.subTest(case=c['name']):
                self.assertEqual(decide(text, NOW + c['now_offset']), c['expect'])


if __name__ == '__main__':
    unittest.main()
