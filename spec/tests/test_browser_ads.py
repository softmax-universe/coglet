"""Contract-only ad reports and undo; does not qualify an executor's DOM behavior."""
import json
from pathlib import Path
import unittest

from jsonschema import Draft202012Validator

ROOT = Path(__file__).resolve().parents[2]


class BrowserAdsContractTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.schema = json.loads((ROOT / 'spec/messages/browser.schema.json').read_text())
        cls.cases = {c['name']: c['value'] for c in json.loads(
            (ROOT / 'spec/fixtures/browser/cases.json').read_text())}

    def valid(self, rule, value):
        validator = Draft202012Validator(dict(self.schema, **{'$ref': '#/$defs/' + rule}))
        self.assertEqual(list(validator.iter_errors(value)), [])

    def test_completed_zero_found_is_success_not_error(self):
        result = self.cases['browser-batch-ads-zero-success']
        self.valid('browser-batch-result', result)
        self.assertEqual((result['stop'], result['completed']), ('done', 1))
        self.assertEqual(result['ads'], [dict(step=0, count=0, locations=[], truncated=False)])

    def test_bounded_locations_are_data_not_selectors(self):
        for name in ('browser-batch-ads-found', 'browser-ads-report-max'):
            value = self.cases[name]
            report = value['ads'][0] if 'ads' in value else value
            self.assertEqual(len(report['locations']), min(report['count'], 32))
            self.assertEqual(report['truncated'], report['count'] > 32)
            for box in report['locations']:
                self.assertEqual(set(box), {'x_milli', 'y_milli', 'width_milli', 'height_milli'})
                self.assertLessEqual(box['x_milli'] + box['width_milli'], 10000)
                self.assertLessEqual(box['y_milli'] + box['height_milli'], 10000)

    def test_undo_uses_existing_single_change_operation(self):
        request = self.cases['browser-ads-undo-one-change']
        self.valid('browser-edit-args', request)
        self.assertEqual(request['edits'], [{'kind': 'undo', 'steps': 1}])
        # Normative temporal obligations cannot be expressed by structural CDDL.
        # Keep their explicit contract, without pretending this is a DOM undo proof.
        text = (ROOT / 'spec/capabilities/browser-mcp-macos.md').read_text()
        section = ' '.join(text.split('### Selector-free ad hiding')[1].split())
        for obligation in ('exactly one page change', 'restores every box of that step',
                           'adds no undo entry', 'without undoing earlier edits'):
            self.assertIn(obligation, section)

    def test_only_a_report_step_asks_for_the_new_field(self):
        self.valid('browser-batch', self.cases['browser-batch-hide-ads'])
        self.valid('browser-batch', self.cases['browser-batch-hide-ads-report'])
        self.assertNotIn('report', self.cases['browser-batch-hide-ads']['steps'][0])

    def test_legacy_results_remain_valid(self):
        legacy = self.cases['browser-batch-ads-legacy']
        self.assertNotIn('ads', legacy)
        self.valid('browser-batch-result', legacy)


if __name__ == '__main__':
    unittest.main()
