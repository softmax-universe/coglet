"""Isolated checkout fixtures: never depend on repository idea contents."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import check_checkout as checker

SCRIPT = Path(checker.__file__).resolve()
VALID = """---
status: idea
priority: medium
issue: 335
source: example/repo
created: 2024-02-29
---
# An idea
"""


class CheckoutTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for path in checker.REQUIRED_FILES:
            self.write(path, "fixture\n")
        self.write("docs/ideas/a.md", VALID)
        self.write("docs/ideas/README.md", "| Idea | Status |\n| --- | --- |\n| [A](a.md) | idea |\n")

    def write(self, path, text):
        dest = self.root / path
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(text, encoding="utf-8")

    def findings(self):
        return checker.check(self.root)

    def cli(self, *args):
        return subprocess.run([sys.executable, "-B", str(SCRIPT), *args],
                              cwd=self.root, text=True, capture_output=True, timeout=5,
                              env={**os.environ, "PYTHONPATH": ""})

    def test_valid_and_cli_read_only(self):
        before = {p.relative_to(self.root): (p.read_bytes(), p.stat().st_mtime_ns)
                  for p in self.root.rglob('*') if p.is_file()}
        result = self.cli("--root", str(self.root))
        self.assertEqual((result.returncode, result.stdout, result.stderr),
                         (0, "Checkout health: OK\n", ""))
        after = {p.relative_to(self.root): (p.read_bytes(), p.stat().st_mtime_ns)
                 for p in self.root.rglob('*') if p.is_file()}
        self.assertEqual(before, after)

    def test_all_statuses_including_negative_records(self):
        for status in sorted(checker.STATUSES):
            with self.subTest(status=status):
                self.write("docs/ideas/a.md", VALID.replace("status: idea", f"status: {status}"))
                self.assertEqual([], self.findings())

    def test_missing_each_required_field(self):
        for field in checker.FIELDS:
            with self.subTest(field=field):
                self.write("docs/ideas/a.md", '\n'.join(
                    line for line in VALID.splitlines() if not line.startswith(field + ':')))
                self.assertTrue(any(f": {field}: missing" in f for f in self.findings()))

    def test_duplicate_keys_even_when_first_is_malformed(self):
        for line in ("issue: 999", "issue: []\nissue: 999", "extra: x\nextra: y"):
            with self.subTest(line=line):
                self.write("docs/ideas/a.md", VALID.replace("---\n#", line + "\n---\n#"))
                self.assertTrue(any("duplicate key" in f for f in self.findings()))

    def test_malformed_fields(self):
        cases = {
            "status": ["no-result", "unknown"], "priority": ["urgent"],
            "issue": ["0", "-1", "1.5", "1e2", "true", "01"],
            "created": ["2023-02-29", "2024-13-01", "2024-04-31", "2024-2-1", "20240229", "0000-01-01"],
            "source": ["", "[]", "{}", "&alias x", "*alias", "!tag x", "|", ">", "null",
                       '"unterminated', "'unterminated", "repo: value", '"x" garbage', '"x\\nline"'],
        }
        for key, values in cases.items():
            old = next(line for line in VALID.splitlines() if line.startswith(key + ':'))
            for value in values:
                with self.subTest(key=key, value=value):
                    self.write("docs/ideas/a.md", VALID.replace(old, f"{key}: {value}"))
                    self.assertTrue(any(f": {key}:" in f for f in self.findings()))

    def test_supported_quotes_and_comments(self):
        text = VALID.replace("status: idea", 'status: "idea" # comment').replace(
            "priority: medium", "priority: 'medium' # comment").replace(
            "source: example/repo", "source: 'example''s repo # hash'").replace(
            "issue: 335", "issue: 335 # issue number")
        self.write("docs/ideas/a.md", text)
        self.assertEqual([], self.findings())

    def test_frontmatter_boundaries_and_nested_fields(self):
        for text in (VALID[4:], VALID.replace("---\n#", "#"),
                     VALID.replace("source: example/repo", "source:\n  nested: value"),
                     VALID.replace("source: example/repo", " source: example/repo")):
            with self.subTest(text=text):
                self.write("docs/ideas/a.md", text)
                self.assertTrue(self.findings())

    def test_body_is_not_frontmatter(self):
        self.write("docs/ideas/a.md", VALID + "status: no-result\nissue: []\n")
        self.assertEqual([], self.findings())

    def test_missing_and_duplicate_index_links(self):
        for index, count in (("# no rows\n[A](a.md)\n", 0),
                             ("| [A](a.md) |\n| [A again](./a.md) |", 2),
                             ("| [A](a.md) [Again](a.md) |", 2),
                             ("```md\n| [A](a.md) |\n```\n", 0),
                             ("~~~md\n| [A](a.md) |\n~~~\n", 0)):
            with self.subTest(index=index):
                self.write("docs/ideas/README.md", index)
                self.assertTrue(any(f"found {count}" in f for f in self.findings()))

    def test_index_missing_target_and_external_links(self):
        self.write("docs/ideas/README.md", "| [A](./a.md#heading) | [web](https://example.invalid/a.md) |\n"
                   "| [Gone](gone.md) |\n")
        self.assertEqual(["docs/ideas/README.md: index: missing target gone.md"], self.findings())

    def test_missing_each_manifest(self):
        for path in checker.REQUIRED_FILES:
            with self.subTest(path=path):
                (self.root / path).unlink()
                self.assertEqual([f"{path}: file: missing required file"], self.findings())
                self.write(path, "fixture\n")

    def test_missing_index_directory_and_bad_utf8_are_findings(self):
        (self.root / "docs/ideas/README.md").unlink()
        self.assertTrue(any("README.md: file:" in f for f in self.findings()))
        (self.root / "docs/ideas/a.md").write_bytes(b'\xff')
        self.assertTrue(any("a.md: file:" in f for f in self.findings()))
        (self.root / "docs/ideas/a.md").unlink()
        (self.root / "docs/ideas").rmdir()
        self.assertTrue(any("directory: missing" in f for f in self.findings()))

    def test_cli_exit_codes_and_sorted_stable_diagnostics(self):
        self.write("docs/ideas/z.md", "not frontmatter")
        self.write("docs/ideas/a.md", VALID.replace("issue: 335", "issue: 0"))
        result = self.cli("--root", str(self.root))
        self.assertEqual(1, result.returncode)
        self.assertEqual(result.stdout.splitlines(), sorted(self.findings()))
        self.assertEqual(result.stdout, self.cli("--root", str(self.root)).stdout)
        self.assertEqual(2, self.cli("--unknown").returncode)
        self.assertEqual(2, self.cli("--root").returncode)
        missing = self.cli("--root", str(self.root / "absent"))
        self.assertEqual(1, missing.returncode)
        self.assertNotIn("Traceback", missing.stderr)


if __name__ == "__main__":
    unittest.main()
