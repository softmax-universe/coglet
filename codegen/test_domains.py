"""Layout-only regressions: ownership, references and declaration preservation."""
from collections import Counter
import unittest

from cddl import parse, parse_files
from domains import domain_rules
from emit_go import Emitter, generate as generate_go
from generate import generate, RUST_GENERATED_DIR


class DomainLayoutTests(unittest.TestCase):
    def test_swift_ownership_and_cross_domain_references(self):
        rules = parse_files({'common': 'id = tstr', 'a': 'wire = {id: id}',
                             'b': 'wire = [* id]'})
        self.assertEqual(domain_rules(rules), {
            'a': ['a::wire'], 'b': ['b::wire'], 'common': ['common::id', 'id']})
        outputs = generate(rules)
        a = outputs[f'{RUST_GENERATED_DIR}/types_a.rs']
        self.assertIn('pub id: CommonId', a)
        self.assertIn('include!("types_a.rs");', outputs[f'{RUST_GENERATED_DIR}/mod.rs'])
        self.assertNotIn('mod types_', outputs[f'{RUST_GENERATED_DIR}/mod.rs'])
        self.assertIn('Id ', outputs['sdk/surface-go/types/generated_a_types.go'])
        self.assertIn('type CommonId = Id', outputs['sdk/surface-go/types/generated_common_types.go'])
        reversed_outputs = generate(dict(reversed(list(rules.items()))))
        # Python retains its existing declaration order; only the split targets
        # promise an input-order-independent file layout.
        for path, text in outputs.items():
            if path.startswith((RUST_GENERATED_DIR, 'sdk/surface-go/')):
                self.assertEqual(text, reversed_outputs[path])

    def test_unqualified_and_alias_only_imports(self):
        self.assertEqual(domain_rules(parse('item = tstr')), {'unqualified': ['item']})
        rules = parse_files({'base': 'item = tstr', 'test': 'other = item',
                             'linux': 'third = other'})
        outputs = generate_go(rules)
        # No unused codec import for a domain containing only reference aliases.
        for domain in ('test', 'linux'):
            text = outputs[f'sdk/surface-go/types/generated_{domain}_types.go']
            self.assertNotIn('import ', text)
        # Never end with a platform suffix or _test.go (Go would skip the file).
        self.assertTrue(all(path.endswith('_types.go') or path.endswith('_schema.go')
                            for path in outputs))

    def test_filename_collisions_fail_closed(self):
        for domains in (('a-b', 'a_b'), ('Example', 'example'), ('unqualified', 'x')):
            rules = {f'{domains[0]}::one': {'op': 'primitive', 'name': 'tstr'},
                     f'{domains[1]}::two': {'op': 'primitive', 'name': 'bool'}}
            if domains[0] == 'unqualified':
                rules['standalone'] = {'op': 'primitive', 'name': 'tstr'}
            with self.subTest(domains=domains), self.assertRaisesRegex(ValueError, 'filename collision'):
                domain_rules(rules)

    def test_go_declarations_are_unchanged_by_split(self):
        rules = parse_files({'base': 'id = tstr',
                             'a': 'wire = {id: id} / {other: bool}',
                             'b': 'wire = [* id]'})
        emitter = Emitter(rules)

        def lines(text):
            return Counter(line for line in text.splitlines()
                           if line and not line.startswith(('// Code generated', 'package ', 'import ')))

        single = lines(emitter.generate())
        split = Counter()
        for text in emitter.generate_files().values():
            split.update(lines(text))
        self.assertEqual(single, split)


if __name__ == '__main__':
    unittest.main()
