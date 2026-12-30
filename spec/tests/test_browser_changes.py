"""Named-edit contract oracles, not qualification of any browser adapter.

Consumers must exercise the same lifecycle/refusal vectors on their real DOM.
"""
from copy import deepcopy
import json
from pathlib import Path
import unittest

import cbor2
from jsonschema import Draft202012Validator
from reference_cddl import Schema, ValidationError

ROOT = Path(__file__).resolve().parents[2]


class BrowserChangeSchemaTests(unittest.TestCase):
    def check(self, rule, value, valid=True):
        schema = json.loads((ROOT / 'spec/messages/browser.schema.json').read_text())
        validator = Draft202012Validator(dict(schema, **{'$ref': '#/$defs/' + rule}))
        self.assertEqual(validator.is_valid(value), valid, value)
        oracle = Schema(f'root = {rule}\n' + (ROOT / 'spec/messages/browser.cddl').read_text())
        try:
            oracle.validate_cbor(cbor2.dumps(value))
            accepted = True
        except ValidationError:
            accepted = False
        self.assertEqual(accepted, valid, value)

    def test_labels_and_ids(self):
        for label in ('A', 'Dark page', 'a' * 64, 'Grey_2-small'):
            self.check('browser-edit-label', label)
        for label in ('', 'a' * 65, ' leading', 'a\n', '<b>', 'é', 'a/b'):
            self.check('browser-edit-label', label, False)
        self.check('browser-change-id', '0' * 32)
        for value in ('0' * 31, '0' * 33, 'A' * 32, 'g' * 32, '0' * 32 + '\n', 1):
            self.check('browser-change-id', value, False)

    def test_old_callers_and_exclusive_targets(self):
        for edit in ({'kind': 'undo'}, {'kind': 'undo', 'steps': 3},
                     {'kind': 'css', 'css': 'p{color:grey}'},
                     {'kind': 'css', 'css': 'p{color:grey}', 'label': 'Grey'},
                     {'kind': 'undo', 'label': 'Grey'},
                     {'kind': 'undo', 'change_id': '0' * 32}):
            self.check('browser-edit', edit)
        for edit in ({'kind': 'undo', 'label': 'Grey', 'steps': 1},
                     {'kind': 'undo', 'label': 'Grey', 'change_id': '0' * 32},
                     {'kind': 'undo', 'change_id': '0' * 32, 'steps': 1},
                     {'kind': 'keep', 'for': 'page', 'name': 'X', 'label': 'X'}):
            self.check('browser-edit', edit, False)

    def test_snapshot_shape_and_bounds(self):
        snapshot = dict(tab_id=1, nav_seq=2, url='https://example.com', title='',
                        nodes=[], truncated=False)
        self.check('browser-snapshot-result', snapshot)
        self.check('browser-snapshot-result', dict(snapshot, changes=[]))
        change = {'id': '0' * 32, 'label': 'Grey'}
        self.check('browser-snapshot-result', dict(snapshot, changes=[change]))
        # Uniqueness is a semantic invariant, not an array shape constraint.
        self.check('browser-snapshot-result', dict(snapshot, changes=[change] * 1000))
        self.check('browser-snapshot-result', dict(snapshot, changes=[change] * 1001), False)
        self.check('browser-page-change', dict(change, text='page content'), False)


def undo_contract(changes, nav_seq, request_seq, *, change_id=None, label=None):
    """Pure contract oracle: no DOM, authority or adapter implementation.

    Each vector supplies a dependency set and restoration-safety fact that a real
    adapter must establish independently. Never use this oracle to actuate.
    """
    if nav_seq != request_seq:
        return 'conflict', deepcopy(changes)
    matches = [c for c in changes if c['id'] == change_id] if change_id is not None else [
        c for c in changes if c.get('label') == label]
    if not matches:
        return 'not_found', deepcopy(changes)
    if len(matches) != 1:
        return 'ambiguous_target', deepcopy(changes)
    target = matches[0]
    later = changes[changes.index(target) + 1:]
    if any(target['id'] in c['depends_on'] for c in later):
        return 'dependent_change', deepcopy(changes)
    if not target['safe']:
        return 'conflict', deepcopy(changes)
    return 'done', [deepcopy(c) for c in changes if c is not target]


class BrowserChangeLifecycleContractTests(unittest.TestCase):
    def setUp(self):
        self.changes = [dict(id=f'{i:032x}', label='Grey', depends_on=[], safe=True)
                        for i in range(3)]

    def test_independent_later_changes_keep_identity_and_order(self):
        reason, remaining = undo_contract(self.changes, 1, 1, change_id=self.changes[0]['id'])
        self.assertEqual(reason, 'done')
        self.assertEqual(remaining, self.changes[1:])

    def test_ambiguous_dependency_and_unsafe_refusals_are_atomic(self):
        self.assertEqual(undo_contract(self.changes, 1, 1, label='Grey'),
                         ('ambiguous_target', self.changes))
        self.changes[2]['depends_on'] = [self.changes[0]['id']]
        self.assertEqual(undo_contract(self.changes, 1, 1, change_id=self.changes[0]['id']),
                         ('dependent_change', self.changes))
        self.changes[1]['safe'] = False
        self.assertEqual(undo_contract(self.changes, 1, 1, change_id=self.changes[1]['id']),
                         ('conflict', self.changes))

    def test_missing_foreign_removed_and_reload_targets(self):
        old_id = self.changes[0]['id']
        self.assertEqual(undo_contract(self.changes, 2, 1, change_id=old_id),
                         ('conflict', self.changes))
        # Reload clears the document; reapplied kept edits must use fresh IDs.
        for target in (old_id, 'f' * 32):
            self.assertEqual(undo_contract([], 2, 2, change_id=target), ('not_found', []))
        reason, remaining = undo_contract(self.changes, 1, 1, change_id=old_id)
        self.assertEqual(reason, 'done')
        self.assertEqual(undo_contract(remaining, 1, 1, change_id=old_id),
                         ('not_found', remaining))
        self.changes[2]['label'] = 'Sepia'
        self.assertEqual(undo_contract(self.changes, 1, 1, label='Sepia'),
                         ('done', self.changes[:2]))


if __name__ == '__main__':
    unittest.main()
