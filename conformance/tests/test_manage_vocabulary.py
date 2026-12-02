"""ADR-0031: current cases use manage; retired transfers stay out of discovery.

Historical signed bytes and alias acceptance tests are intentionally not rewritten.
"""
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]


class ManageVocabulary(unittest.TestCase):
    def test_current_hub_cases_emit_canonical_management_methods(self):
        cases = list((ROOT / 'conformance/hub').glob('*.json'))
        self.assertTrue(cases)
        allowed = set(json.loads((ROOT / 'spec/messages/hub.schema.json').read_text())['$defs']['hub-method']['enum'])
        seen = set()
        for path in cases:
            case = json.loads(path.read_text())
            self.assertEqual(case['name'], path.stem)
            def check_events(value):
                if isinstance(value, dict):
                    self.assertNotEqual(value.get('kind'), 'runtime.debug_step', path)
                    for child in value.values():
                        check_events(child)
                elif isinstance(value, list):
                    for child in value:
                        check_events(child)
            check_events(case)
            for step in case['steps']:
                frame = step.get('send', {})
                method = frame.get('method', '')
                if method:
                    self.assertIn(method, allowed, (path, method))
                seen.add(method)
                for event in frame.get('events', []):
                    self.assertNotEqual(event.get('kind'), 'runtime.debug_step', path)
        self.assertTrue({'manage.read', 'manage.write', 'manage.pause', 'manage.step'} <= seen)

    def test_retired_transfers_are_preserved_outside_current_suite(self):
        archive = ROOT / 'archive/hub0/conformance'
        paths = sorted(archive.glob('*.json'))
        self.assertEqual(len(paths), 16)
        allowed = set(json.loads((ROOT / 'spec/messages/hub.schema.json').read_text())['$defs']['hub-method']['enum'])
        for path in paths:
            self.assertFalse((ROOT / 'conformance/hub' / path.name).exists())
            case = json.loads(path.read_text())
            self.assertEqual(case['name'], path.stem)
            methods = {s.get(action, {}).get('method') for s in case['steps']
                       for action in ('send', 'match')} - {None}
            self.assertTrue(methods - allowed, path)

    def test_current_display_traces_use_manage_wakes(self):
        path = ROOT / 'tools/visualizer/tests/fixtures/native-cli-wamr-trace.json'
        records = json.loads(path.read_text())['records']
        kinds = [e['kind'] for r in records for e in r['events']]
        self.assertIn('runtime.manage_step', kinds)
        self.assertNotIn('runtime.debug_step', kinds)


if __name__ == '__main__':
    unittest.main()
