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


def _needs_wamr(packages, name, features=(), default=True, seen=None):
    """Whether this workspace crate builds WAMR's C code with these features."""
    seen = set() if seen is None else seen
    key = (name, frozenset(features), default)
    if name not in packages or key in seen:
        return False
    if name == "coglet-engine-wamr":
        return True
    seen.add(key)
    package = packages[name]
    enabled, forwarded = set(), {}
    pending = [*features, *(["default"] if default else [])]
    while pending:
        feature = pending.pop()
        if feature in enabled:
            continue
        enabled.add(feature)
        if "/" in feature:
            dependency, wanted = feature.split("/")
            forwarded.setdefault(dependency.rstrip("?"), set()).add(wanted)
            if not dependency.endswith("?"):
                enabled.add(f"dep:{dependency}")
                if dependency in package["features"]:
                    pending.append(dependency)
        else:
            pending += package["features"].get(feature, [])
    for dep in package["dependencies"]:
        alias = dep["rename"] or dep["name"]
        if dep["kind"] == "dev" or (dep["optional"] and f"dep:{alias}" not in enabled):
            continue
        wanted = {*dep["features"], *forwarded.get(alias, ())}
        if _needs_wamr(packages, dep["name"], wanted, dep["uses_default_features"], seen):
            return True
    return False


def _names(script, table):
    body = re.search(rf"^declare -A {table}=\(\n(.*?)^\)", script, re.M | re.S).group(1)
    return set(re.findall(r"^  \[([A-Za-z0-9_-]+)\]=", body, re.M))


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

    def test_apple_check_leaves_out_every_crate_that_builds_wamr(self):
        # The per-crate Apple check runs only on request, so a new crate that
        # needs WAMR would otherwise break it unseen.
        script = (ROOT / "scripts/ci/apple-check").read_text()
        excluded, portable = _names(script, "EXCLUDE"), _names(script, "PORTABLE")
        metadata = json.loads(subprocess.check_output([
            "cargo", "metadata", "--no-deps", "--locked", "--format-version", "1",
        ], cwd=ROOT))
        packages = {p["name"]: p for p in metadata["packages"]}
        needing = {name for name in packages if _needs_wamr(packages, name)}
        self.assertGreaterEqual(len(needing), 4)
        self.assertEqual(needing - excluded - portable, set())
        self.assertTrue(excluded | portable <= set(packages))
        self.assertEqual(excluded & portable, set())
        for name in portable:
            with self.subTest(crate=name):
                self.assertFalse(_needs_wamr(packages, name, default=False))

    def test_visualizer_clippy_lints_only_the_folded_crate(self):
        script = (ROOT / "tools/visualizer/check-native.sh").read_text()
        self.assertIn("clippy --release --locked --no-deps -p coglet-visualizer-native", script)


if __name__ == "__main__":
    unittest.main()
