#!/usr/bin/env python3
"""Fail-closed report controls. Synthetic text only, not native qualification."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("memory_check", Path(__file__).with_name("check.py"))
assert spec is not None and spec.loader is not None
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)


class InventoryControls(unittest.TestCase):
    expected = {"a", "b"}
    report = ("test a ... ok\ntest b ... ok\n"
              "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n")
    listing = "a: test\nb: test\n\n2 tests, 0 benchmarks\n"

    def test_positive_controls(self):
        check.validate_list(self.listing, self.expected)
        check.validate_report(self.report, self.expected)

    def test_zero_execution(self):
        with self.assertRaises(ValueError):
            check.validate_report("test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out", self.expected)

    def test_missing_renamed_and_extra(self):
        for text in (self.report.replace("test b ... ok\n", ""),
                     self.report.replace("test b", "test c"),
                     self.report + "test c ... ok\n"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                check.validate_report(text, self.expected)

    def test_duplicate_cannot_hide_missing(self):
        with self.assertRaises(ValueError):
            check.validate_report(self.report.replace("test b", "test a"), self.expected)

    def test_ignored_and_failed(self):
        for outcome in ("ignored", "FAILED"):
            with self.subTest(outcome=outcome), self.assertRaises(ValueError):
                check.validate_report(self.report.replace("b ... ok", f"b ... {outcome}"), self.expected)

    def test_nonzero_filtered_or_ignored_summary(self):
        for text in (self.report.replace("0 ignored", "1 ignored"),
                     self.report.replace("0 filtered", "1 filtered")):
            with self.subTest(text=text), self.assertRaises(ValueError):
                check.validate_report(text, self.expected)

    def test_missing_or_repeated_summary(self):
        for text in ("test a ... ok\ntest b ... ok\n", self.report + self.report):
            with self.subTest(text=text), self.assertRaises(ValueError):
                check.validate_report(text, self.expected)

    def test_list_missing_extra_and_duplicate(self):
        for text in (self.listing.replace("b: test", "c: test"),
                     self.listing.replace("b: test", "a: test"),
                     self.listing + "c: test\n", "0 tests, 0 benchmarks\n"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                check.validate_list(text, self.expected)

    def test_singular_inventory(self):
        check.validate_list("a: test\n\n1 test, 0 benchmarks\n", {"a"})


if __name__ == "__main__":
    unittest.main()
