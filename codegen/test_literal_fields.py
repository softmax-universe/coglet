"""Rust record unions must discriminate literal fields without changing APIs."""
import unittest

from cddl import parse
from generate import generate


class LiteralFieldTests(unittest.TestCase):
    def test_overlapping_union_fields_get_literal_readers(self):
        outputs = generate(parse('edit = {kind: "remove", ? label: tstr} / '
                                 '{kind: "undo", label: tstr}'))
        rust = '\n'.join(v for k, v in outputs.items() if k.endswith('.rs'))
        self.assertEqual(rust.count('#[serde(deserialize_with ='), 2)
        self.assertIn('pub kind: String,', rust)
        self.assertIn('mod literal_fields {', rust)
        self.assertIn('"remove", "undo"', rust)
        self.assertIn('if value == VALUES[N]', rust)

    def test_no_literals_needs_no_reader_module(self):
        outputs = generate(parse('sample = {text: tstr}'))
        self.assertFalse(any(k.endswith('literal_fields.rs') for k in outputs))
        self.assertNotIn('deserialize_with', '\n'.join(outputs.values()))
