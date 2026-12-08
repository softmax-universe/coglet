"""Draft ticket shape reconciliation, not scheduler or authorization proof."""
import copy
import json
import re
import unittest

import cbor2
from jsonschema import Draft202012Validator
from referencing import Registry, Resource
from reference_cddl import Schema, ValidationError
from test_control import IMPORTS, SPEC


class TicketReconciliation(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.schema = json.loads((SPEC / 'messages/tickets.schema.json').read_text())
        schemas = [json.loads((SPEC / ('messages/' + name + '.schema.json')).read_text())
                   for name in ('common', 'promotion', 'tickets')]
        cls.registry = Registry().with_resources(
            (s['$id'], Resource.from_contents(s)) for s in schemas)
        cls.source = '\n'.join((SPEC / p).read_text() for p in IMPORTS['tickets'])
        cls.cases = {c['name']: c['value'] for c in json.loads(
            (SPEC / 'fixtures/tickets/cases.json').read_text()) if c['valid']}

    def shape(self, rule, value, valid):
        # Fresh selected/root validators: no failed-alternative state may leak.
        for entry in (rule, None):
            with self.subTest(rule=rule, root=entry is None, value=value):
                selected = {'$ref': self.schema['$id'] + (
                    '#/$defs/' + entry if entry else '')}
                self.assertEqual(Draft202012Validator(
                    selected, registry=self.registry).is_valid(value), valid)
                cddl = Schema('fixture = ' + ('ticket-' + entry if entry else 'tickets')
                              + '\n' + self.source)
                if valid:
                    cddl.validate_cbor(cbor2.dumps(value, canonical=True))
                else:
                    with self.assertRaises(ValidationError):
                        cddl.validate_cbor(cbor2.dumps(value, canonical=True))

    def test_tree_candidate_and_base_not_legacy_git_objects(self):
        submit = self.cases['submit']
        done = self.cases['done']
        self.shape('request', submit, True)
        self.shape('result', done, True)
        for field in ('base', 'candidate', 'gate_base', 'gate_candidate'):
            for bad in ('a' * 40, 'A' * 64, 'a' * 63, 'a' * 65, 'a' * 64 + '\n', None):
                v = copy.deepcopy(submit if field == 'base' else done)
                if field == 'base':
                    v['ticket']['target']['base'] = bad
                elif field == 'candidate':
                    v['candidate']['revision'] = bad
                else:
                    v['gates'][0][field.removeprefix('gate_')] = bad
                self.shape('request' if field == 'base' else 'result', v, False)
        legacy = copy.deepcopy(done)
        legacy['candidate']['commit'] = legacy['candidate'].pop('revision')
        self.shape('result', legacy, False)
        for bad in ({}, {'journal_replay': done['gates'][0]}, [], [1], [[1]]):
            v = copy.deepcopy(done)
            v['gates'] = bad
            self.shape('result', v, False)
        for path in ('candidate', 'gate'):
            v = copy.deepcopy(done)
            (v['candidate'] if path == 'candidate' else v['gates'][0])['extra'] = 1
            self.shape('result', v, False)

    def test_six_requests_no_routing_or_scheduler_escape_hatch(self):
        for name in ('submit', 'update', 'answer', 'amend', 'cancel', 'result'):
            request = self.cases[name]
            self.shape('request', request, True)
            for key in ('to', 'provider', 'model', 'board', 'worker_profile', 'metadata'):
                v = copy.deepcopy(request)
                v[key] = 'forbidden'
                self.shape('request', v, False)
            if name in ('submit', 'amend'):
                for key in ('provider', 'model', 'board', 'worker_profile', 'metadata'):
                    v = copy.deepcopy(request)
                    v['ticket'][key] = 'forbidden'
                    self.shape('request', v, False)
        legacy = copy.deepcopy(self.cases['update'])
        legacy['op'] = 'replay'
        self.shape('request', legacy, False)

    def test_architecture_names_match_schema_requests(self):
        design = (SPEC.parent / 'docs/cogent-design/cognitive-architecture.md').read_text()
        factory = design.split('### `FactoryCoglet`', 1)[1].split('### `Ticket`', 1)[0]
        optimizer = design.split('### `OptimizerCoglet`', 1)[1].split('## MemoryCoglet', 1)[0]
        operations = {r['properties']['op']['const']
                      for r in self.schema['$defs']['request']['oneOf']}
        for projection, verb in ((factory, 'provides'), (optimizer, 'calls')):
            actual = set(re.findall(r'\b' + verb + r'\s+ticket\.(\w+)', projection))
            self.assertEqual(actual, operations)
        self.assertNotIn('ticket.replay', design)
        self.assertIn('revision       TreeHash', design)
        self.assertIn('gates      [GateReport]?', design)


if __name__ == '__main__':
    unittest.main()
