"""Every method in the real hub registry has a closed request and a golden vector.

The hub generator pairs methods with params positionally, so a method added
without params gets no request rule, and per-rule fixture coverage cannot see a
rule that was never generated. This enumerates the registry itself.
"""
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]


class HubMethodRegistry(unittest.TestCase):
    def test_every_method_has_a_request_rule_and_golden_vector(self):
        defs = json.loads((ROOT / 'spec/messages/hub.schema.json').read_text())['$defs']
        methods = defs['hub-method']['enum']
        self.assertTrue(methods)
        rules = {method: method.replace('.', '-') + '-request' for method in methods}
        union = [branch['$ref'].removeprefix('#/$defs/') for branch in defs['hub-request']['anyOf']]
        self.assertEqual(sorted(union), sorted(rules.values()))
        golden = {(case['type'], case['value']['method'])
                  for case in json.loads((ROOT / 'spec/fixtures/hub/cases.json').read_text())
                  if case['valid'] and case['type'] in rules.values()}
        for method, rule in rules.items():
            with self.subTest(method=method):
                self.assertIn(rule, defs)
                self.assertIs(defs[rule]['additionalProperties'], False)
                self.assertEqual(defs[rule]['properties']['method'], {'$ref': f'#/$defs/{rule}-method'})
                self.assertEqual(defs[rule + '-method']['enum'], [method])
                self.assertIn((rule, method), golden)


if __name__ == '__main__':
    unittest.main()
