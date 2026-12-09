"""Measured input custody tests, not transform/policy qualification."""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

APP = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("compiled_inputs", APP / "tools/compiled_inputs.py")
assert SPEC is not None and SPEC.loader is not None
inputs = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(inputs)


class CompiledInputsTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def test_retains_original_output_and_actual_input_bytes_without_replacement(self):
        blobs = {"recipe": b"recipe", "policy": b"policy", "transform": b"tool",
                 "original": b"original", "rewritten": b"rewritten"}
        index = inputs.finish(self.root, blobs)
        self.assertEqual(json.loads((self.root / "inputs.json").read_bytes()), index)
        for name, raw in blobs.items():
            path = self.root / "inputs" / index[name]
            self.assertEqual(path.read_bytes(), raw)
            self.assertEqual(path.stat().st_mode & 0o777, 0o400)
        self.assertEqual(inputs.retain(self.root, blobs), index)
        with self.assertRaises(FileExistsError):
            inputs.finish(self.root, blobs)
        for raw in [b"", b"x" * 5]:
            with patch.object(inputs, "MAX_BLOB", 4), self.assertRaises(ValueError):
                inputs.retain(self.root, {"bad": raw})

    def test_changed_or_aliased_digest_address_is_refused(self):
        directory = self.root / "inputs"
        directory.mkdir()
        raw = b"original"
        path = directory / inputs.digest(raw)
        path.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "conflict"):
            inputs.retain(self.root, {"original": raw})
        path.unlink()
        outside = self.root / "outside"
        outside.write_bytes(raw)
        path.symlink_to(outside)
        with self.assertRaises(OSError):
            inputs.retain(self.root, {"original": raw})
        alias = self.root / "alias"
        alias.symlink_to(self.root, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "root is an alias"):
            inputs.retain(alias, {"original": raw})

    def test_executes_retained_copy_after_source_changes(self):
        # Actual subprocess/ELF execution, but /usr/bin/true is NOT a qualifier.
        source = self.root / "original-tool"
        source.write_bytes(Path("/usr/bin/true").read_bytes())
        output = self.root / "preparation"
        output.mkdir()
        with patch.dict(os.environ, COGLET_QUALIFY_APPLE_GUEST=str(source)):
            executable, raw = inputs.qualifier(output, self.root, self.root, {}, subprocess.run)
        source.write_bytes(b"replaced after capture")
        subprocess.run([str(executable)], check=True)
        self.assertEqual(executable.read_bytes(), raw)
        self.assertEqual((output / "evidence/inputs" / inputs.digest(raw)).read_bytes(), raw)
        source.unlink()
        source.symlink_to("/usr/bin/true")
        with patch.dict(os.environ, COGLET_QUALIFY_APPLE_GUEST=str(source)), self.assertRaises(OSError):
            inputs.qualifier(output, self.root, self.root, {}, subprocess.run)
        with patch.dict(os.environ, COGLET_QUALIFY_APPLE_GUEST="relative"), self.assertRaises(ValueError):
            inputs.qualifier(output, self.root, self.root, {}, subprocess.run)

    def test_recipe_retains_selected_guest_lock_and_toolchain_bytes(self):
        manifest = self.root / "coglets/browser-work/Cargo.toml"
        manifest.parent.mkdir(parents=True)
        manifest.with_name("Cargo.lock").write_bytes(b"selected browser lock")
        toolchain = (APP.parents[1] / "rust-toolchain.toml").read_bytes()
        (self.root / "rust-toolchain.toml").write_bytes(toolchain)
        # Versions below come from the actual installed tools.
        recipe = json.loads(inputs.recipe(["cargo", "rustc"], self.root, manifest))
        self.assertEqual(bytes.fromhex(recipe["dependency_lock_hex"]), b"selected browser lock")
        self.assertEqual(bytes.fromhex(recipe["toolchain_lock_hex"]), toolchain)
        self.assertTrue(recipe["cargo_version"].startswith("cargo "))
        self.assertTrue(recipe["rustc_version"].startswith("rustc "))


if __name__ == "__main__":
    unittest.main()
