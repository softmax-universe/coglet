"""The chromelet copies: a deliberate difference fails the check, and sync repairs it."""

import json
import os
import shutil
import subprocess
import tempfile
import textwrap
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

    def test_removed_or_extra_copy_entries_fail(self):
        record = self.root / chromelet.LOCK
        original = json.loads(record.read_text())
        for path in original["copies"]:
            with self.subTest(missing=path):
                lock = json.loads(json.dumps(original))
                del lock["copies"][path]
                record.write_text(json.dumps(lock))
                self.assertEqual(chromelet.check(self.root), [f"{path}: missing from chromelet copy record"])
        record.write_text(json.dumps({**original, "copies": {}}))
        self.assertEqual(len(chromelet.check(self.root)), len(original["copies"]))
        lock = json.loads(json.dumps(original))
        lock["copies"]["extra.txt"] = chromelet.blob(b"extra")
        record.write_text(json.dumps(lock))
        self.assertEqual(chromelet.check(self.root), ["extra.txt: unexpected chromelet copy record"])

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


WORKFLOW = Path(chromelet.ROOT, ".github/workflows/chromelet-refresh.yml")
BOT = "bot@example.invalid"
# Before a push, someone else moves the branch to $RACE.
GIT = """#!/bin/sh
if [ "$1" = push ] && [ -n "$RACE" ]; then
  "$REAL_GIT" -C "$ORIGIN" update-ref "refs/heads/$BRANCH" "$RACE"
fi
exec "$REAL_GIT" "$@"
"""
# No pull request exists yet.
GH = """#!/bin/sh
case "$*" in *length*) echo 0 ;; esac
"""


class RefreshPushTest(unittest.TestCase):
    """The workflow's shell step, against local stand-ins for GitHub."""

    write = ChromeletTest.write
    commit = ChromeletTest.commit

    def setUp(self):
        ChromeletTest.setUp(self)
        base = self.root.parent
        self.origin = base / "origin.git"
        self.bin = base / "bin"
        self.bin.mkdir()
        for name, text in (("git", GIT), ("gh", GH)):
            (self.bin / name).write_text(text)
            (self.bin / name).chmod(0o755)
        self.env = dict(
            os.environ,
            HOME=str(base),
            GIT_CONFIG_GLOBAL=os.devnull,
            PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}",
            REAL_GIT=shutil.which("git"),
            ORIGIN=str(self.origin),
            BRANCH="chromelet-refresh",
            BOT=BOT,
        )
        script = self.root / "scripts/chromelet.py"
        script.write_text(Path(chromelet.__file__).read_text())
        self.run_git(base, "init", "-q", "--bare", "-b", "main", str(self.origin))
        self.run_git(self.root, "init", "-q", "-b", "main")
        self.run_git(self.root, "add", "-A")
        self.run_git(self.root, "commit", "-qm", "x")
        self.run_git(self.root, "push", "-q", str(self.origin), "main")
        self.runs = 0

    def run_git(self, folder, *args):
        who = ["-c", "user.name=t", "-c", "user.email=t@t"]
        done = subprocess.run(
            ["git", *who, *args], cwd=folder, env=self.env, check=True, capture_output=True, text=True
        )
        return done.stdout.strip()

    def by_hand(self):
        """A commit of a person's, ready to be put on the branch."""
        args = ("commit-tree", "main^{tree}", "-p", "main", "-m", "by hand")
        return self.run_git(self.origin, *args)

    def branch(self):
        return self.run_git(self.origin, "rev-parse", self.env["BRANCH"])

    def refresh(self, graph, race=""):
        self.write("coglets/chrome/graph.json", graph)
        self.commit()
        self.runs += 1
        work = self.root.parent / f"work{self.runs}"
        self.run_git(self.root.parent, "clone", "-q", str(self.origin), str(work))
        self.run_git(work, "clone", "-q", str(self.source), ".chromelet")
        step = textwrap.dedent(WORKFLOW.read_text().split("        run: |\n")[-1])
        env = dict(self.env, RACE=race)
        return subprocess.run(["bash", "-c", step], cwd=work, env=env, capture_output=True, text=True)

    def test_it_creates_and_updates_its_own_branch(self):
        for graph in ("one\n", "two\n"):
            done = self.refresh(graph)
            self.assertEqual(done.returncode, 0, done.stderr)
            copy = f"{self.env['BRANCH']}:{chromelet.CHROME}/graph.json"
            self.assertEqual(self.run_git(self.origin, "show", copy), graph.strip())

    def test_a_branch_that_appears_before_the_push_is_kept(self):
        hand = self.by_hand()
        done = self.refresh("one\n", race=hand)
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("rejected", done.stderr)
        self.assertEqual(self.branch(), hand)

    def test_a_commit_that_arrives_before_the_push_is_kept(self):
        self.assertEqual(self.refresh("one\n").returncode, 0)
        hand = self.by_hand()
        done = self.refresh("two\n", race=hand)
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("rejected", done.stderr)
        self.assertEqual(self.branch(), hand)


if __name__ == "__main__":
    unittest.main()
