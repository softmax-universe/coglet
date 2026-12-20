"""Per-target roots, stable aliases and reference closure."""
import unittest
from cddl import parse_files
from contracts import entries, schema_paths, fixture_paths
from generate import target_rules


class TargetTests(unittest.TestCase):
    def test_real_graph(self):
        rules = parse_files({p.stem: p.read_text() for p in schema_paths()})
        registry = entries()
        self.assertEqual(target_rules(rules, 'rust', registry), rules)
        for target in ('python', 'swift', 'go'):
            selected = target_rules(rules, target, registry)
            for domain in ('hub', 'guest_read12', 'database'):
                self.assertFalse(any(k.startswith(domain + '::') for k in selected), domain)
            # The Python simulator is a real consumer; Swift/Go have no sandbox use.
            self.assertEqual('sandbox::gridbot-move' in selected, target == 'python')
            self.assertFalse(any(k.split('::')[-1].startswith(('s02-db-', 'db-')) for k in selected))
            self.assertNotIn('s02-db-manifest', selected)
            self.assertNotIn('surface02::surface02', selected)
            self.assertIn('surface02::s02-surface-message', selected)
            self.assertNotIn('abi::abi', selected)
            self.assertEqual('macos::macos' in selected, target == 'swift')
            self.assertEqual('mcp::mcp' in selected, target == 'swift')
            self.assertIn('surface::surface-message', selected)
            self.assertEqual(selected['event'], rules['event'])
            self.assertFalse(any(p.parent.name == 'hub' for p in fixture_paths(target=target)))

    def test_closure_and_no_new_aliases(self):
        rules = parse_files({'common': 'id = tstr', 'adapter': 'request = {x: internal}',
                             'private': 'internal = {id: id}\nduplicate = tstr',
                             'other': 'duplicate = bool'})
        registry = {k: {'mode': 'generated', 'targets': ['rust'] if k in ('private', 'other') else ['swift']}
                    for k in ('common', 'adapter', 'private', 'other')}
        selected = target_rules(rules, 'swift', registry)
        self.assertIn('private::internal', selected)
        self.assertNotIn('private::duplicate', selected)
        self.assertNotIn('duplicate', selected)
        self.assertNotIn('internal', selected)
        self.assertEqual(selected['request'], rules['request'])
