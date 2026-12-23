"""Guard native crate workspace ownership and shared build outputs."""
import json
from pathlib import Path
import re
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[2]
NATIVE = (
    "hosted-memory",
    "coglets/memory/runner",
    "coglets/factory/host",
    "apps/softmax-mac/HubTransport",
    "sim/native",
    "conformance/iroh-driver",
    "tools/visualizer/native",
)
WAMR_APPLE_UNSAFE = frozenset({"coglet-engine-wamr", "coglet-hub"})


def _direct_deps(package):
    names = set()
    for dep in package["dependencies"]:
        if dep.get("kind") in ("dev", "build") or dep.get("optional"):
            continue
        names.add(dep["name"])
        if dep["name"] == "coglet-runtime" and "native-engine" in dep.get("features", []):
            names.add("coglet-engine-wamr")
    return names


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

    def test_docs_job_has_a_single_toolchain_installer(self):
        workflow = (ROOT / ".github/workflows/docs.yml").read_text()
        self.assertIn("RUSTUP_AUTO_INSTALL: '0'", workflow)
        self.assertLess(workflow.index("rustup toolchain install --no-self-update"),
                        workflow.index("test_native_workspace.py"))

    def test_apple_check_excludes_wamr_native_hosts(self):
        script = (ROOT / "scripts/ci/apple-check").read_text()
        excluded = set(re.findall(r"^  \[([A-Za-z0-9_-]+)\]=", script, re.M))
        metadata = json.loads(subprocess.check_output([
            "cargo", "metadata", "--no-deps", "--locked", "--format-version", "1",
        ], cwd=ROOT))
        by_manifest = {p["manifest_path"]: p for p in metadata["packages"]}
        matched = []
        for relative in NATIVE:
            package = by_manifest[str(ROOT / relative / "Cargo.toml")]
            if _direct_deps(package) & WAMR_APPLE_UNSAFE:
                matched.append(package["name"])
                with self.subTest(crate=package["name"]):
                    self.assertIn(package["name"], excluded)
        # The former memory host proof now lives in the runner package.
        self.assertGreaterEqual(len(matched), 4)
        self.assertTrue(excluded <= {p["name"] for p in metadata["packages"]})

    def test_visualizer_clippy_lints_only_the_folded_crate(self):
        script = (ROOT / "tools/visualizer/check-native.sh").read_text()
        self.assertIn("clippy --release --locked --no-deps -p coglet-visualizer-native", script)


if __name__ == "__main__":
    unittest.main()
