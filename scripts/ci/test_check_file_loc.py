#!/usr/bin/env python3
"""Unit and real-Git CLI regression coverage for the source-size ratchet."""
import contextlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

import check_file_loc as loc


class PolicyTests(unittest.TestCase):
    def test_language_and_new_root_coverage(self):
        for path in (
            "crates/new/src/module.rs", "new-product/main.swift", "sdk/package/a.py",
            "apps/browser/background.js", "tools/server.go", "new/client.tsx",
            "native/bridge.c", "native/interface.h", "skills/core.mjs", "codegen/run",
            "scripts/ci/cargo_test_parallel.py", "sdk/surface-rust/src/testing.rs",
            "apps/softmax-mac/Resources/Overlay/three-parts.js",
        ):
            with self.subTest(path=path):
                self.assertTrue(loc.is_source(path))

    def test_non_production_and_generated_exclusions(self):
        for path in (
            "Cargo.lock", "package-lock.json", "data.json", "snapshots/a.js",
            "crates/a/tests/long.rs", "apps/Tests/Foo.swift", "test_thing.py",
            "sdk/a_test.go", "crates/a/src/long_tests.rs", "ui/thing.test.js",
            "vendor/code.c", "deps/third_party/a.cpp", "node_modules/a.js",
            "conformance/fixtures/hub0/a.py", "docs/evidence/check.py", "spikes/attempt.rs",
            *loc.GENERATED_FILES,
            "sdk/surface-swift/Sources/CogletTypes/Generated/Surface.swift",
            "crates/coglet-types/src/generated/mod.rs",
            "crates/coglet-types/src/generated/schema.rs",
            "crates/coglet-types/src/generated/types_abi.rs",
            "sdk/surface-go/types/generated_schema.go",
            "sdk/surface-go/types/generated_abi_types.go",
        ):
            with self.subTest(path=path):
                self.assertFalse(loc.is_source(path))

    def test_generated_exclusions_do_not_cover_neighboring_source(self):
        for path in (
            "crates/coglet-types/src/generated.rs",
            "sdk/surface-go/types/generated.go",
            "crates/coglet-types/src/generated_extra/source.rs",
            "sdk/surface-swift/Sources/CogletTypes/GeneratedExtra/Surface.swift",
            "sdk/surface-go/types/generatedextra.go",
            "sdk/surface-go/types/codec.go",
        ):
            with self.subTest(path=path):
                self.assertTrue(loc.is_source(path))

    def test_physical_line_boundaries(self):
        for data, count in ((b"", 0), (b"a", 1), (b"a\n", 1), (b"\n\n", 2),
                            (b"a\r\nb\r\n", 2), (b"a\nb", 2), (b"a\rb", 1)):
            self.assertEqual(loc.line_count(data), count)
        self.assertFalse(loc.check({"a.rs": 1000}, {}, {}))
        self.assertTrue(loc.check({"a.rs": 1001}, {}, {}))

    def test_extensionless_candidates_require_shebang(self):
        self.assertTrue(loc.is_source("tools/new/run", b"#!/bin/sh\nexit 0\n"))
        self.assertTrue(loc.is_source("tools/new/run", b"#!/usr/bin/env python3\n"))
        self.assertFalse(loc.is_source("NOTICE", b"not source\n"))
        self.assertFalse(loc.is_source("tools/empty", b""))

    def test_existing_ceiling_cannot_grow(self):
        self.assertFalse(loc.check({"a.rs": 1100}, {"a.rs": 1100}, {"a.rs": 1100}))
        self.assertTrue(loc.check({"a.rs": 1101}, {"a.rs": 1100}, {"a.rs": 1100}))
        self.assertTrue(loc.check({"a.rs": 1101}, {"a.rs": 1101}, {"a.rs": 1100}))
        self.assertTrue(loc.check({"new.rs": 1100}, {"new.rs": 1100}, {}))

    def test_shrink_must_lower_ceiling_and_remove_small_or_deleted_entries(self):
        self.assertFalse(loc.check({"a.rs": 1050}, {"a.rs": 1050}, {"a.rs": 1100}))
        self.assertTrue(loc.check({"a.rs": 1050}, {"a.rs": 1100}, {"a.rs": 1100}))
        self.assertTrue(loc.check({}, {"a.rs": 1100}, {"a.rs": 1100}))
        self.assertFalse(loc.check({}, {}, {"a.rs": 1100}))
        self.assertFalse(loc.check({"a.rs": 1000}, {}, {"a.rs": 1100}))

    def test_baseline_validation(self):
        for data in (b"[]", b'{"b.rs":1001,"a.rs":1001}', b'{"a.rs":1001,"a.rs":1002}',
                     b'{"a.rs":true}', b'{"a.rs":1000}', b'{"a.rs":1001.5}',
                     b'{"tests/a.rs":1001}', b'{"a.rs":"1001"}', b"not json"):
            with self.subTest(data=data), self.assertRaises(ValueError):
                loc.load_baseline(data)
        self.assertEqual(loc.load_baseline(b'{"a.rs":1001}'), {"a.rs": 1001})


class GitCliTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.git("init", "-q")
        self.git("config", "user.email", "test@example.invalid")
        self.git("config", "user.name", "LOC test")
        self.put("src/old.rs", 1100)
        self.commit()
        self.base = self.git("rev-parse", "HEAD").strip()

    def git(self, *args):
        return subprocess.check_output(["git", "-C", str(self.root), *args],
                                       stderr=subprocess.PIPE).decode()

    def put(self, path, lines):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(b"// line\n" * lines)

    def baseline(self, entries):
        target = self.root / loc.BASELINE
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(json.dumps(entries, sort_keys=True) + "\n")

    def commit(self):
        self.git("add", ".")
        self.git("commit", "-qm", "fixture")

    def run_check(self, *extra, base=None):
        self.git("add", ".")
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            return loc.main(["--root", str(self.root), "--base", base or self.base, *extra])

    def test_bootstrap_and_new_file_cannot_be_blessed(self):
        self.assertEqual(self.run_check("--write-baseline"), 0)
        self.put("new product/a.py", 1001)
        self.assertEqual(self.run_check("--write-baseline"), 1)
        self.put("new product/a.py", 1000)
        self.assertEqual(self.run_check("--write-baseline"), 0)

    def test_baseline_edit_cannot_raise_committed_ceiling(self):
        self.baseline({"src/old.rs": 1100})
        self.commit()
        base = self.git("rev-parse", "HEAD").strip()
        self.put("src/old.rs", 1101)
        self.assertEqual(self.run_check("--write-baseline", base=base), 1)

    def test_lowered_ceiling_prevents_regrowth(self):
        self.put("src/old.rs", 1050)
        self.assertEqual(self.run_check("--write-baseline"), 0)
        self.commit()
        base = self.git("rev-parse", "HEAD").strip()
        self.put("src/old.rs", 1051)
        self.assertEqual(self.run_check(base=base), 1)
        self.assertEqual(self.run_check("--write-baseline", base=base), 1)

    def test_removed_exception_cannot_be_reintroduced(self):
        self.put("src/old.rs", 1000)
        self.baseline({})
        self.commit()
        base = self.git("rev-parse", "HEAD").strip()
        self.put("src/old.rs", 1001)
        self.assertEqual(self.run_check("--write-baseline", base=base), 1)

    def test_generated_marker_does_not_exempt_source(self):
        self.baseline({"src/old.rs": 1100})
        self.put("src/generated.rs", 1001)
        self.assertEqual(self.run_check(), 1)

    def test_missing_invalid_baseline_and_invalid_base_fail_closed(self):
        self.assertEqual(self.run_check(), 1)
        self.baseline({})
        self.assertEqual(self.run_check(base="no-such-ref"), 1)
        (self.root / loc.BASELINE).write_text("[]")
        self.assertEqual(self.run_check(), 1)

    def test_source_symlink_is_rejected(self):
        self.baseline({"src/old.rs": 1100})
        (self.root / "src/link.rs").symlink_to("old.rs")
        self.assertEqual(self.run_check(), 1)

    def test_deleted_and_untracked_files(self):
        self.baseline({})
        (self.root / "src/old.rs").unlink()
        self.put("scratch.rs", 2000)
        # Untracked scratch files do not enter CI; staged new files do.
        self.assertEqual(loc.source_counts(self.root), {})
        self.assertEqual(self.run_check(), 1)

    def test_new_script_entrypoints_obey_boundary_and_cannot_be_blessed(self):
        for path in ("tools/new/run", "tools/new/run.release", "tools/new/test_connection"):
            with self.subTest(path=path):
                self.baseline({"src/old.rs": 1100})
                target = self.root / path
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(b"#!/bin/sh\n" + b"# line\n" * 999)
                target.chmod(0o755)
                self.assertEqual(self.run_check(), 0)
                target.write_bytes(target.read_bytes() + b"exit 0\n")
                self.assertEqual(self.run_check(), 1)
                self.assertEqual(self.run_check("--write-baseline"), 1)
                target.unlink()


if __name__ == "__main__":
    unittest.main()
