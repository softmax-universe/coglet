"""Independent Git SHA-256 oracle for managed source snapshots."""
import importlib.util
from pathlib import Path
import subprocess
import shutil
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location("compiled_source", Path(__file__).resolve().parents[2] / "tools/compiled_source.py")
assert SPEC is not None and SPEC.loader is not None
source = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(source)

class CompiledSourceTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("rustc"), "requires actual Rust compiler")
    def test_capture_excludes_untracked_compiler_inputs_and_refuses_tampered_retry(self):
        with tempfile.TemporaryDirectory(prefix="source-tree-") as directory:
            root = Path(directory) / "repo"
            root.mkdir()
            subprocess.run(["git", "init", "--quiet", str(root)], check=True)
            (root / "lib.rs").write_text("mod injected; pub use injected::value;")
            subprocess.run(["git", "add", "lib.rs"], cwd=root, check=True)
            (root / "injected.rs").write_text("pub fn value() -> u32 { 1 }")
            original = subprocess.run(["rustc", "--crate-type=lib", "lib.rs", "-o", str(root.parent / "live.rlib")], cwd=root, capture_output=True)
            self.assertEqual(original.returncode, 0, original.stderr)
            captured = root.parent / "capture"
            pin = source.capture(root, captured)
            self.assertFalse((captured / "injected.rs").exists())
            result = subprocess.run(["rustc", "--crate-type=lib", "lib.rs", "-o", str(root.parent / "captured.rlib")], cwd=captured, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(b"injected", result.stderr)
            self.assertEqual(source.capture(root, captured), pin)
            (captured / "injected.rs").write_text("pub fn value() -> u32 { 2 }")
            with self.assertRaisesRegex(ValueError, "capture differs"):
                source.capture(root, captured)

    def test_matches_real_git_sha256_tree_and_tracks_actual_bytes(self):
        with tempfile.TemporaryDirectory(prefix="source-tree-") as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "--quiet", "--object-format=sha256", directory], check=True)
            files = {"a": b"one", "foo.bar": b"two", "foo/z": b"three", "foo0": b"four"}
            for name, raw in files.items():
                path = root / "code" / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(raw)
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            expected = subprocess.check_output(["git", "write-tree"], cwd=root, text=True).strip()
            self.assertEqual(source.tree_id(files), expected)
            files["a"] = b"changed"
            self.assertNotEqual(source.tree_id(files), expected)

    def test_snapshot_materializes_internal_alias_and_refuses_escape(self):
        with tempfile.TemporaryDirectory(prefix="source-tree-") as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "--quiet", directory], check=True)
            (root / "source").write_bytes(b"actual")
            (root / "alias").symlink_to("source")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            self.assertEqual(source.snapshot(root), source.tree_id({"source":b"actual", "alias":b"actual"}))
            (root / "alias").unlink()
            (root / "alias").symlink_to(root.parent)
            with self.assertRaises(ValueError):
                source.snapshot(root)

    def test_snapshot_refuses_tracked_symlink(self):
        with tempfile.TemporaryDirectory(prefix="source-tree-") as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "--quiet", directory], check=True)
            (root / "link").symlink_to("missing")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            with self.assertRaises(ValueError):
                source.snapshot(root)
