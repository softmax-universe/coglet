#!/usr/bin/env python3
"""Unit controls for the foundation evidence parser, not runtime proof."""
import unittest
from check_private_foundation import inventory, validate_run


class FoundationInventoryTests(unittest.TestCase):
    def test_inventory_requires_nonzero_unique_named_cases(self):
        self.assertEqual(inventory("a: test\nb: test\n", {"a"}), {"a", "b"})
        for text in ["", "a: test\na: test\n", "b: test\n"]:
            with self.subTest(text=text), self.assertRaises(ValueError):
                inventory(text, {"a"})

    def test_only_complete_zero_skip_execution_is_accepted(self):
        good = "test a ... ok\ntest b ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.1s\n"
        validate_run(good, {"a", "b"})
        bad = [
            good.replace("test b ... ok\n", ""),
            good.replace("test b ... ok", "test a ... ok"),
            good.replace("test b ... ok", "test b ... ignored"),
            good.replace("test b ... ok", "test b ... FAILED"),
            good.replace("0 ignored", "1 ignored"),
            good.replace("0 filtered out", "1 filtered out"),
            good.replace("2 passed", "0 passed"),
            good + "test c ... ok\n",
            good + good,
        ]
        for text in bad:
            with self.subTest(text=text), self.assertRaises(ValueError):
                validate_run(text, {"a", "b"})


if __name__ == "__main__":
    unittest.main()
