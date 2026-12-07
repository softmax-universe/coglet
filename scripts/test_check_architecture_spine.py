"""Isolated fixture tests for the bounded architecture map contract."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import check_architecture_spine as checker


class ArchitectureSpineTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.manifest = self.root / checker.MANIFEST
        self.spine = self.root / checker.SPINE
        self.manifest.parent.mkdir(parents=True)
        self.spine.parent.mkdir(parents=True)
        (self.root / "code").mkdir()
        self.command = "echo check && (false || true)"
        self.manifest_text = (
            "version: 2\nsubsystems:\n  example:\n"
            '    paths: ["code/"]\n'
            f"    fast_check: {json.dumps(self.command)}\n"
            "verification:\n  blind_first: true\n"
        )
        self.row = "| example | [code](../../code/) | `" + self.command.replace("|", r"\|") + "` |\n"
        self.text = (
            "# Cogent\n\n" + checker.MAP_HEADING + "\n\n"
            "| Subsystem | Canonical docs / implementation roots | Fast check (from repository root) |\n"
            "| --- | --- | --- |\n" + self.row + "\n## Adapter\n"
        )
        self.manifest.write_text(self.manifest_text)
        self.spine.write_text(self.text)

    def findings(self, text=None, manifest=None):
        if text is not None:
            self.spine.write_text(text)
        if manifest is not None:
            self.manifest.write_text(manifest)
        return checker.inspect(self.root)

    def test_valid_with_escaped_pipes_and_unrelated_sections(self):
        self.assertEqual(self.findings(), [])

    def test_line_cap_inclusive_and_overflow(self):
        count = len(self.text.splitlines())
        bounded = self.text + "\n" * (2000 - count)
        self.assertEqual(self.findings(bounded), [])
        self.assertTrue(any("exceeds cap 2000" in s for s in self.findings(bounded + "\n")))

    def test_missing_and_duplicate_rows(self):
        for replacement, count in [("", 0), (self.row * 2, 2)]:
            with self.subTest(count=count):
                self.assertTrue(any(f"expected one row, found {count}" in s for s in self.findings(self.text.replace(self.row, replacement))))

    def test_unknown_and_new_manifest_subsystems(self):
        self.assertTrue(any("unknown subsystem row alien" in s for s in self.findings(self.text.replace("| example |", "| alien |"))))
        self.spine.write_text(self.text)
        extra = '  another:\n    paths: ["code/"]\n    fast_check: "true"\n'
        self.assertTrue(any("another: expected one row, found 0" in s for s in self.findings(manifest=self.manifest_text.replace("verification:", extra + "verification:"))))

    def test_missing_local_target(self):
        self.assertTrue(any("missing map target" in s for s in self.findings(self.text.replace("../../code/", "../../missing/"))))

    def test_refuse_remote_anchor_absolute_and_escape_targets(self):
        for target in ["https://example.com", "#adapter", "/etc", "../../../outside", "../../code/#anchor", "../../code/?q=1"]:
            with self.subTest(target=target):
                self.assertTrue(any("not a local map target" in s for s in self.findings(self.text.replace("../../code/", target))))

    def test_symlink_escape(self):
        (self.root / "outside").symlink_to(self.root.parent, target_is_directory=True)
        self.assertTrue(any("not a local map target" in s for s in self.findings(self.text.replace("../../code/", "../../outside/"))))

    def test_missing_or_unsupported_link_syntax(self):
        for links in ["no links", "[code][ref]", "[code](../../code/) trailing"]:
            with self.subTest(links=links):
                self.assertTrue(any("expected inline local path links" in s for s in self.findings(self.text.replace("[code](../../code/)", links))))

    def test_command_drift_and_malformed_table(self):
        self.assertTrue(any("fast_check differs" in s for s in self.findings(self.text.replace("echo check", "echo drift"))))
        self.assertTrue(any("malformed map row" in s for s in self.findings(self.text.replace(self.row, self.row.rstrip("\n|") + "\n"))))
        self.assertTrue(any("unsupported map table header" in s for s in self.findings(self.text.replace("| Subsystem |", "| Renamed |"))))

    def test_missing_and_duplicate_section(self):
        for text in [self.text.replace(checker.MAP_HEADING, "## Elsewhere"), self.text + checker.MAP_HEADING + "\n"]:
            self.assertTrue(any("expected one" in s for s in self.findings(text)))

    def test_conservative_manifest_parser(self):
        variants = [
            self.manifest_text.replace('paths: ["code/"]', 'paths:\n      - code/'),
            self.manifest_text.replace('paths: ["code/"]', "paths: ['code/']"),
            self.manifest_text.replace('paths: ["code/"]', 'paths: []'),
            self.manifest_text.replace('paths: ["code/"]', 'paths: [42]'),
            self.manifest_text.replace('paths: ["code/"]', 'paths: &alias ["code/"]'),
            self.manifest_text.replace('    paths:', '    unknown:'),
            self.manifest_text.replace('    paths:', '   paths:'),
            self.manifest_text.replace('  example:', '  example:\n  example:'),
            self.manifest_text.replace('    paths:', '    fast_check: "true"\n    paths:'),
            self.manifest_text.replace('subsystems:', 'subsystems: {}'),
            self.manifest_text + '\nsubsystems:\n',
            self.manifest_text + '\nsubsystems: {}\n',
            self.manifest_text + '\nsubsystems: null\n',
            self.manifest_text + '\n"subsystems": {}\n',
            self.manifest_text + "\n'subsystems': {}\n",
            self.manifest_text + '\n"sub\\u0073ystems": {}\n',
            self.manifest_text + '\n? subsystems\n: {}\n',
            self.manifest_text + '\nsubsystems: # duplicate\n  alien:\n',
            'subsystems:\n',
            'subsystems:\n  example:\n    paths: ["code/"]\n',
            self.manifest_text.replace(json.dumps(self.command), '""'),
        ]
        for manifest in variants:
            with self.subTest(manifest=manifest):
                self.assertTrue(self.findings(manifest=manifest))

    def test_missing_and_invalid_utf8_files(self):
        self.manifest.unlink()
        self.assertTrue(self.findings())
        self.manifest.write_text(self.manifest_text)
        self.spine.write_bytes(b"\xff")
        self.assertTrue(self.findings())
        self.spine.unlink()
        self.assertTrue(self.findings())

    def test_diagnostics_sorted_and_read_only(self):
        self.spine.write_text(self.text.replace(self.row, self.row.replace("example", "alien").replace("../../code/", "../../absent/")))
        before = {p.relative_to(self.root): p.read_bytes() for p in self.root.rglob("*") if p.is_file()}
        findings = self.findings()
        self.assertEqual(findings, sorted(findings))
        self.assertGreater(len(findings), 1)
        after = {p.relative_to(self.root): p.read_bytes() for p in self.root.rglob("*") if p.is_file()}
        self.assertEqual(before, after)

    def test_cli_status_and_cwd_independence(self):
        script = Path(checker.__file__).resolve()
        def run(*args):
            return subprocess.run([sys.executable, str(script), *args], cwd=self.root, capture_output=True, text=True)
        self.assertEqual(run("--root", str(self.root)).returncode, 0)
        self.spine.unlink()
        result = run("--root", str(self.root))
        self.assertEqual(result.returncode, 1)
        self.assertIn("cannot read", result.stderr)
        self.assertEqual(run("--unsupported").returncode, 2)


if __name__ == "__main__":
    unittest.main()
