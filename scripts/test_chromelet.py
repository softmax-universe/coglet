"""The chromelet copies: a deliberate difference fails the check, and sync repairs it."""

import json
import subprocess
import tempfile
import unittest
from pathlib import Path

import chromelet

MODULE = '''pub const INSTRUCTIONS: &str = r#"
- For this, use add_script, and use edit for a new look."#;
fn tool() {
    (
        json!({
            "code": {"type": "string", "description": "The \\"body\\"."}
        }),
        json!(["code"]),
    )
}
'''


class ChromeletTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.source = Path(folder.name, "chromelet")
        self.root = Path(folder.name, "coglet")
        for path in chromelet.SOURCES:
            self.write(path, f"{path}\n")
        for path in chromelet.SHARED.values():
            self.write(path, MODULE)
        self.write(chromelet.MANIFEST, '{"key": "public", "version": "1"}')
        subprocess.run(["git", "init", "-q", str(self.source)], check=True)
        self.commit()
        self.assertTrue(chromelet.sync(self.root, self.source))

    def write(self, path, text):
        (self.source / path).parent.mkdir(parents=True, exist_ok=True)
        (self.source / path).write_text(text)

    def commit(self):
        who = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]
        chromelet.git(self.source, "add", "-A")
        chromelet.git(self.source, *who, "commit", "-qm", "x")

    def test_fresh_copies_pass(self):
        self.assertEqual(chromelet.check(self.root), [])
        self.assertEqual(chromelet.status(self.root, self.source), [])
        shared = self.root / chromelet.BROWSER / "browser/shared"
        self.assertEqual(
            (shared / "script.txt").read_text(),
            "\n- For this, use chrome_add_script, and use chrome_edit for a new look.",
        )
        self.assertEqual(
            json.loads((shared / "script.json").read_text())["code"]["description"], 'The "body".'
        )

    def test_a_deliberate_difference_fails_until_sync(self):
        copy = f"{chromelet.CHROME}/graph.json"
        (self.root / copy).write_text("edited by hand\n")
        self.assertIn(copy, chromelet.check(self.root)[0])
        self.assertIn(copy, chromelet.status(self.root, self.source)[0])
        self.assertTrue(chromelet.sync(self.root, self.source))
        self.assertEqual(chromelet.check(self.root), [])

    def test_a_hand_edit_of_the_record_does_not_hide_a_difference(self):
        copy = f"{chromelet.CHROME}/graph.json"
        (self.root / copy).write_text("edited by hand\n")
        lock = json.loads((self.root / chromelet.LOCK).read_text())
        lock["copies"][copy] = chromelet.blob(b"edited by hand\n")
        (self.root / chromelet.LOCK).write_text(json.dumps(lock))
        self.assertIn(copy, chromelet.status(self.root, self.source)[0])

    def test_a_change_upstream_shows_as_behind(self):
        self.write("README.md", "not a copied part\n")
        self.write(chromelet.MANIFEST, '{"key": "public", "version": "2"}')
        self.commit()
        self.assertEqual(chromelet.status(self.root, self.source), [])
        self.assertFalse(chromelet.sync(self.root, self.source))
        self.write("skills/browser.pack.json", "new skills\n")
        self.commit()
        self.assertEqual(
            chromelet.status(self.root, self.source),
            [f"behind: {chromelet.BROWSER}/browser.pack.json changed in chromelet"],
        )
        self.assertTrue(chromelet.sync(self.root, self.source))
        self.assertEqual(chromelet.status(self.root, self.source), [])


if __name__ == "__main__":
    unittest.main()
