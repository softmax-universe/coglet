"""Exact-inventory report admission; synthetic reports are validator tests only."""
from pathlib import Path
import tempfile
import unittest
import xml.etree.ElementTree as ET
from run_conformance import CASES, validate_report


class ReportTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.path = Path(self.temp.name) / 'report.xml'
        self.root = ET.Element('testsuite')
        for name in CASES:
            ET.SubElement(self.root, 'testcase',
                          classname='coglet-hub-event-kernel-real-iroh.hub', name=name)

    def validate(self):
        ET.ElementTree(self.root).write(self.path)
        return validate_report(self.path)

    def test_complete_exact_inventory(self):
        self.assertEqual(self.validate(), 10)

    def test_duplicate_replacing_missing_case_at_same_count(self):
        self.root[-1].set('name', CASES[0])
        with self.assertRaises(RuntimeError):
            self.validate()

    def test_foreign_implementation(self):
        self.root[0].set('classname', 'loopback.hub')
        with self.assertRaises(RuntimeError):
            self.validate()

    def test_missing_or_extra_case(self):
        last = self.root[-1]
        self.root.remove(last)
        with self.assertRaises(RuntimeError):
            self.validate()
        self.root.append(last)
        ET.SubElement(self.root, 'testcase', name='extra')
        with self.assertRaises(RuntimeError):
            self.validate()

    def test_skip_failure_and_error(self):
        for tag in ('skipped', 'failure', 'error'):
            with self.subTest(tag=tag):
                entry = ET.SubElement(self.root[0], tag)
                with self.assertRaises(RuntimeError):
                    self.validate()
                self.root[0].remove(entry)

    def test_missing_or_malformed_report(self):
        with self.assertRaises(FileNotFoundError):
            validate_report(self.path)
        self.path.write_text('not xml')
        with self.assertRaises(ET.ParseError):
            validate_report(self.path)

    def test_empty_report(self):
        self.root.clear()
        with self.assertRaises(RuntimeError):
            self.validate()


if __name__ == '__main__':
    unittest.main()
