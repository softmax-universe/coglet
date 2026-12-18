#!/usr/bin/env python3
"""Synthetic custody/configuration controls, never native execution evidence."""
import contextlib
import fnmatch
import importlib.util
import io
import json
from pathlib import Path
import re
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
ATTEMPT = "${{ github.run_attempt }}"
SUFFIX = f"-attempt-{ATTEMPT}"


def artifact_steps(text):
    return [step for step in text.split("\n      - ")
            if re.search(r"^(?:        )?uses: actions/(?:upload|download)-artifact@v4$", step, re.M)]


def field(step, key):
    matches = re.findall(rf"^          {key}: (.+)$", step, re.M)
    if len(matches) != 1:
        raise AssertionError(f"exactly one {key} required: {step}")
    return matches[0]


def expand(name, attempt, arch="x86_64", suffix=""):
    return name.replace(ATTEMPT, str(attempt)).replace("${{ matrix.arch }}", arch).replace("${{ matrix.platform-suffix }}", suffix)


def load(name, relative):
    spec = importlib.util.spec_from_file_location(name, ROOT / relative)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class WorkflowCustody(unittest.TestCase):
    def setUp(self):
        self.text = (ROOT / ".github/workflows/rust-deep.yml").read_text()
        self.steps = artifact_steps(self.text.split("\n  rust-deep:\n", 1)[0])
        self.uploads = [s for s in self.steps if "uses: actions/upload" in s]
        self.downloads = [s for s in self.steps if "uses: actions/download" in s]

    def test_every_upload_and_download_is_current_attempt_only(self):
        uploads = [field(s, "name") for s in self.uploads]
        expected = ["transform-native-${{ matrix.arch }}${{ matrix.platform-suffix }}", "r3-publication",
                    "r3-publication-diagnostics", "r3-runtime-x86_64", "r3-diagnostics-x86_64",
                    "r3-runtime-aarch64", "r3-diagnostics-aarch64",
                    "memory-native", "private-foundation", "m3-handoff",
                    "reference-coglets-wasm", "simulator-native-diagnostics",
                    "runtime-surface02", "visualizer-native-proof", "visualizer-browser-proof"]
        self.assertEqual(uploads, [name + SUFFIX for name in expected])
        self.assertEqual([field(s, "pattern" if "pattern:" in s else "name")
                          for s in self.downloads],
                         [name + SUFFIX for name in
                          ("r3-publication", "r3-publication", "transform-native-x86_64",
                           "transform-native-aarch64", "r3-runtime-*")])
        for step in self.downloads:
            # Default same-run custody, no foreign run, token, ID or merged dirs.
            keys = re.findall(r"^          ([\w-]+):", step, re.M)
            self.assertEqual(set(keys), {"path", "pattern" if "pattern:" in step else "name"})

    def test_attempt_names_avoid_collisions_and_isolate_attempts(self):
        # A synthetic namespace containing both attempts tests collisions and
        # selectors only. It does not model GitHub retention: full reruns can
        # remove prior artifacts regardless of their names. See
        # docs/ci-artifact-custody.md for the pre-rerun archival prerequisite.
        self.assertNotRegex(self.text, r"(?i)overwrite:|delete-artifact|gh .*artifact.*delete|DELETE.*artifacts")
        store = {}
        for attempt in (1, 2):
            before = dict(store)
            for step in self.uploads:
                template = field(step, "name")
                legs = ((("x86_64", ""), ("aarch64", ""), ("aarch64", "-macos"))
                        if "matrix.arch" in template else (("x86_64", ""),))
                for arch, suffix in legs:
                    name = expand(template, attempt, arch, suffix)
                    self.assertNotIn(name, store, "v4 upload would collide")
                    store[name] = f"synthetic {name}".encode()
            self.assertEqual({name: store[name] for name in before}, before)
            for step in self.downloads:
                pattern = expand(field(step, "pattern" if "pattern:" in step else "name"), attempt)
                selected = [name for name in store if fnmatch.fnmatchcase(name, pattern)]
                self.assertEqual(len(selected), 2 if "*" in pattern else 1)
                self.assertTrue(all(name.endswith(f"-attempt-{attempt}") for name in selected))
                self.assertFalse(any("diagnostics" in name for name in selected))


class PayloadAttemptBinding(unittest.TestCase):
    def test_current_pair_passes_stale_and_mixed_attempts_still_refused(self):
        native = load("artifact_native_controls", "crates/coglet-transform/tests/check_runner.py")
        runtime = load("artifact_runtime_controls", "crates/coglet-hub/test_check_r3.py")
        for family, fixture, verifier, key in (
            ("native", native.PairGuard().fixtures, native.runner.verify_pair, "github_attempt"),
            ("runtime", runtime.PairTests().pair, runtime.check.verify_runtime_pair, "run_attempt"),
        ):
            for attempts in (("2", "2"), ("1", "1"), ("2", "1")):
                with self.subTest(family=family, attempts=attempts), tempfile.TemporaryDirectory() as temp:
                    root = Path(temp)
                    fixture(root)
                    for arch, attempt in zip(("x86_64", "aarch64"), attempts):
                        path = root / arch / "manifest.json"
                        manifest = json.loads(path.read_text())
                        manifest[key] = attempt
                        path.write_text(json.dumps(manifest))
                    identity = ("unit-head", "unit-run") if family == "native" else ("a" * 40, "123")
                    with contextlib.redirect_stdout(io.StringIO()):
                        if attempts == ("2", "2"):
                            verifier(root, *identity, "2")
                        else:
                            with self.assertRaises(AssertionError):
                                verifier(root, *identity, "2")


if __name__ == "__main__":
    unittest.main()
