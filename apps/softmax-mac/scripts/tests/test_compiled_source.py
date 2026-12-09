"""Independent Git SHA-256 oracle for managed source snapshots."""
import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location("compiled_source", Path(__file__).resolve().parents[2] / "tools/compiled_source.py")
assert SPEC is not None and SPEC.loader is not None
source = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(source)

class CompiledSourceTests(unittest.TestCase):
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
