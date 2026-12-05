"""Portable checks for the actual native probe's production-library manifest."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from native_runtime_connector import PROBE, probe_manifest


class NativeProbeManifestTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("cargo"), "Cargo required for workspace isolation proof")
    def test_nested_probe_is_independent_workspace_with_real_runtime_dependency(self):
        repo = Path(__file__).resolve().parents[4]
        runtime = repo / "crates/coglet-runtime"
        with tempfile.TemporaryDirectory(prefix=".mcp-probe-test-", dir=repo) as temporary:
            probe = Path(temporary)
            (probe / "src").mkdir()
            (probe / "Cargo.toml").write_text(probe_manifest(runtime))
            (probe / "src/main.rs").write_text(PROBE)
            result = subprocess.run(
                ["cargo", "metadata", "--offline", "--no-deps", "--format-version=1",
                 "--manifest-path", str(probe / "Cargo.toml")],
                capture_output=True, text=True, timeout=60, check=True,
            )
            metadata = json.loads(result.stdout)
            self.assertEqual(Path(metadata["workspace_root"]).resolve(), probe.resolve())
            package, = metadata["packages"]
            dependency, = [d for d in package["dependencies"] if d["name"] == "coglet-runtime"]
            self.assertEqual(Path(dependency["path"]).resolve(), runtime.resolve())
            self.assertFalse(dependency["uses_default_features"])
            self.assertEqual(package["targets"][0]["kind"], ["bin"])


if __name__ == "__main__":
    unittest.main()