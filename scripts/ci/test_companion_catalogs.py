#!/usr/bin/env python3
"""Fast pull request check of the counts and pins in companion_catalogs.rs, which only runs after a merge to main."""
import hashlib
import json
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
CATALOGS = ROOT / "spec/catalogs"
RUST_TEST = ROOT / "crates/coglet-runtime/tests/integration/companion_catalogs.rs"


class CompanionCatalogTests(unittest.TestCase):
    def test_rust_test_expects_the_operations_each_catalog_has(self):
        families = re.search(r"const FAMILIES: [^=]*= \[(.*?)\n\];", RUST_TEST.read_text(), re.S)
        self.assertIsNotNone(families, f"FAMILIES not found in {RUST_TEST}")
        expected = {name: int(count) for name, count in re.findall(r'\("(\w+)", (\d+)\)', families[1])}
        actual = {path.name.split(".")[0]: len(json.loads(path.read_bytes())["operations"])
                  for path in CATALOGS.glob("*.catalog.v1.json")
                  if not path.name.startswith(("intent.", "interaction_session."))}  # not ADR-0049 companions; see intent_catalog.rs / test_interaction_session.py
        self.assertEqual(expected, actual, "update FAMILIES in companion_catalogs.rs")

    def test_pins_match_the_exact_bytes(self):
        for path in CATALOGS.glob("*.catalog.v1.json"):
            with self.subTest(catalog=path.name):
                pin = path.with_suffix(".sha256").read_text().strip()
                self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), pin)


if __name__ == "__main__":
    unittest.main()
