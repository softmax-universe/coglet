"""Guard native crate workspace ownership and shared build outputs."""
import json
from pathlib import Path
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[2]
NATIVE = (
    "hosted-memory",
    "coglets/memory/host",
    "coglets/memory/runner",
    "coglets/factory/host",
    "apps/softmax-mac/HubTransport",
    "sim/native",
    "conformance/iroh-driver",
    "tools/visualizer/native",
)


class NativeWorkspaceTests(unittest.TestCase):
    def test_native_manifests_share_root_workspace_and_target(self):
        root = json.loads(subprocess.check_output([
            "cargo", "metadata", "--no-deps", "--locked", "--format-version", "1",
        ], cwd=ROOT))
        packages = {p["manifest_path"]: p["id"] for p in root["packages"]}
        for relative in (*NATIVE, "coglets/factory"):
            with self.subTest(crate=relative):
                manifest = ROOT / relative / "Cargo.toml"
                package_id = packages[str(manifest)]
                self.assertIn(package_id, root["workspace_members"])
                self.assertNotIn(package_id, root["workspace_default_members"])
                nested = json.loads(subprocess.check_output([
                    "cargo", "metadata", "--no-deps", "--locked", "--format-version", "1",
                    "--manifest-path", str(manifest),
                ], cwd=ROOT))
                self.assertEqual(nested["workspace_root"], str(ROOT))
                self.assertEqual(nested["target_directory"], root["target_directory"])
                self.assertFalse(manifest.with_name("Cargo.lock").exists())


if __name__ == "__main__":
    unittest.main()
