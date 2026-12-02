"""Coverage accounting controls. Run: python3 -m unittest discover -s crates/coglet-mock/tests -p 'test_router2*.py'."""
from pathlib import Path
import copy
import sys
from typing import Any
import json
import tempfile
import unittest
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parents[1]
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import run_router2_conformance as gate


class Router2GateTests(unittest.TestCase):
    def report(self, rows):
        f = tempfile.NamedTemporaryFile(suffix=".xml", delete=False)
        f.close()
        self.addCleanup(Path(f.name).unlink)
        suite = ET.Element("testsuite")
        for backend, name, result in rows:
            case = ET.SubElement(suite, "testcase", classname=backend + ".hub2", name=name)
            if result:
                ET.SubElement(case, result)
        ET.ElementTree(suite).write(f.name)
        return Path(f.name)

    def test_report_requires_exact_product_and_no_failure_or_skip(self):
        rows: list[tuple[str, str, str | None]] = [(b, n, None) for b in gate.BACKENDS for n in ("a", "b")]
        self.assertEqual(gate.verify_report(self.report(rows), ("a", "b")), 4)
        mutants = [rows[:-1], rows + [rows[0]], rows[:-1] + [rows[0]], [("foreign", n, s) for _, n, s in rows]]
        for tag in ("skipped", "failure", "error"):
            mutant = copy.deepcopy(rows)
            mutant[0] = (*mutant[0][:2], tag)
            mutants.append(mutant)
        for mutant in mutants:
            with self.subTest(rows=mutant), self.assertRaises(ValueError):
                gate.verify_report(self.report(mutant), ("a", "b"))

    def test_full_legacy_inventory_and_explicit_pending(self):
        active, pending = gate.inventory()
        self.assertEqual(len(active), 18)
        self.assertEqual(len(pending), 49)
        self.assertIn("git-push-activate", pending)
        self.assertIn("all-method-positive-relay-and-exact-grants", pending)
        self.assertNotIn("presence-2.1", pending)

    def test_inventory_rejects_status_replacement_and_group_identity_drift(self):
        from unittest.mock import patch
        original = json.loads((HERE / "router2-coverage.json").read_text())
        mutants = []
        for field, value in (("status", "skip"), ("replacement", "other")):
            mutant = copy.deepcopy(original)
            mutant["legacy_cases"]["enroll-reconnect"][field] = value
            mutants.append(mutant)
        for value in (["duplicate", "duplicate"], ["enroll-reconnect"], [None], "not-an-array"):
            mutant = copy.deepcopy(original)
            mutant["additional_pending"] = value
            mutants.append(mutant)
        for mutant in mutants:
            with self.subTest(mutant=mutant), patch.object(gate.json, "loads", return_value=mutant), self.assertRaises(ValueError):
                gate.inventory()

    def test_port_changes_only_explicit_protocol_differences(self):
        active, _ = gate.inventory()
        for name in active:
            original = json.loads((ROOT / f"conformance/hub/{name}.json").read_text())
            ported = json.loads((ROOT / f"conformance/hub2/{name}.json").read_text())
            def migrate(value: Any) -> Any:
                if isinstance(value, dict):
                    return {key: ("2.0" if key == "result.selection.version" and item == "0.1" else migrate(item)) for key, item in value.items()}
                if isinstance(value, list):
                    return ["2.0" if item == "0.1" else migrate(item) for item in value]
                return "runtime.manage_step" if value == "runtime.debug_step" else value
            wanted = migrate(original)
            wanted["fixtures"] = ["hub2." + name]
            self.assertEqual(ported, wanted, name)


if __name__ == "__main__":
    unittest.main()
