import copy
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

APP = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("companion_installer", APP / "tools/install_companion_acceptance.py")
installer = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(installer)


def config():
    return {"profile": installer.PROFILE, "coglet": "coglet:" + "a" * 64, "surface": "surface:" + "b" * 64,
            "operations": ["overlay.clear"],
            "commands": {"acceptance clear": {"capability": "overlay.clear", "args": {"id": "all"}}}}


class AcceptanceInstallerTests(unittest.TestCase):
    def test_explicit_exact_operations_no_wildcards_or_inferred_write(self):
        c = config()
        self.assertTrue(installer.validate(c, ["overlay.clear"]))
        for grants in [[], ["overlay.*"], ["overlay.clear", "mcp.write_call"], ["overlay.clear", "overlay.clear"]]:
            with self.assertRaises(ValueError):
                installer.validate(c, grants)
        c["commands"]["acceptance clear"]["capability"] = "mcp.write_call"
        with self.assertRaises(ValueError):
            installer.validate(c, ["overlay.clear"])

    def test_closed_schema_and_strict_identifiers(self):
        for key, value in [("profile", "default"), ("coglet", "coglet:" + "A" * 64), ("surface", "surface:" + "b" * 63), ("extra", True)]:
            c = config(); c[key] = value
            with self.assertRaises(ValueError):
                installer.validate(c, ["overlay.clear"])
        with self.assertRaises(ValueError):
            installer.closed([("x", 1), ("x", 2)])

    def test_literal_commands_bounded_and_float_free(self):
        for phrase in ["clear", "Acceptance clear", "acceptance clear ", "acceptance " + "x" * 97, "acceptance 世界"]:
            c = config(); c["commands"] = {phrase: c["commands"]["acceptance clear"]}
            with self.assertRaises(ValueError):
                installer.validate(c, ["overlay.clear"])
        c = config(); c["commands"]["acceptance clear"]["args"] = {"x": 1.5}
        with self.assertRaises(ValueError):
            installer.validate(c, ["overlay.clear"])

    def test_every_selected_operation_is_separate_and_opt_in(self):
        c = config(); c["operations"] = installer.OPERATIONS
        self.assertTrue(installer.validate(c, list(installer.OPERATIONS)))
        self.assertIn("overlay.sketch", installer.OPERATIONS)
        self.assertIn("overlay.figure", installer.OPERATIONS)
        self.assertIn("mcp.call", installer.OPERATIONS)
        self.assertIn("mcp.write_call", installer.OPERATIONS)
        self.assertIn("macos.step", installer.OPERATIONS)

    def test_cli_never_defaults_to_acceptance(self):
        p = subprocess.run([sys.executable, str(APP / "tools/install_companion_acceptance.py")], capture_output=True)
        self.assertNotEqual(p.returncode, 0)
        self.assertIn(b"explicit --guest", p.stderr)

    @unittest.skipUnless(os.environ.get("COGLET_ACCEPTANCE_BUNDLE"), "set COGLET_ACCEPTANCE_BUNDLE to a real built guest bundle")
    def test_real_bundle_installs_fresh_only_private_and_independent(self):
        bundle = Path(os.environ["COGLET_ACCEPTANCE_BUNDLE"])
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as temp:
            base = Path(temp); output = base / "acceptance"
            runtime = installer.install(bundle, output, output / "runtime.wal", config(), ["overlay.clear"])
            self.assertEqual(runtime["setup"]["manifest"]["required_capabilities"], ["overlay.clear"])
            self.assertEqual(len(runtime["trusted_extension_catalogs"]), 5)
            self.assertNotIn("macos.gui", runtime["setup"]["manifest"]["exclusive_outputs"])
            self.assertFalse((output / "runtime.wal").exists())
            self.assertEqual(output.stat().st_mode & 0o777, 0o700)
            for name in ["runtime.json", "binding.json", "build.json", "surface/ledger.cbor"]:
                self.assertEqual((output / name).stat().st_mode & 0o777, 0o600)
            original = (output / "runtime.json").read_bytes()
            with self.assertRaises(FileExistsError):
                installer.install(bundle, output, output / "runtime.wal", config(), ["overlay.clear"])
            self.assertEqual((output / "runtime.json").read_bytes(), original)
            link = base / "link"; link.symlink_to(output)
            with self.assertRaises(FileExistsError):
                installer.install(bundle, link, link / "runtime.wal", config(), ["overlay.clear"])
            with self.assertRaises(ValueError):
                installer.install(bundle, base / "other", Path("relative.wal"), config(), ["overlay.clear"])

    @unittest.skipUnless(os.environ.get("COGLET_ACCEPTANCE_BUNDLE"), "requires real bundle")
    def test_mcp_selection_requires_independent_identities_and_fenced_history(self):
        bundle = Path(os.environ["COGLET_ACCEPTANCE_BUNDLE"])
        c = config(); c["operations"] = ["mcp.call"]
        c["commands"] = {"acceptance read": {"capability": "mcp.call", "args": {"server": "reviewed", "tool": "read", "account": "reviewed", "args_json": "{}"}}}
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as temp:
            output = Path(temp) / "runtime"
            for identities in [{}, {"router_surface": c["surface"], "mcp_surface": "surface:" + "d" * 64}]:
                with self.assertRaises(ValueError):
                    installer.install(bundle, output, output / "runtime.wal", c, ["mcp.call"], **identities)
                self.assertFalse(output.exists())
            installer.install(bundle, output, output / "runtime.wal", c, ["mcp.call"],
                              router_surface="surface:" + "c" * 64, mcp_surface="surface:" + "d" * 64)
            self.assertEqual(installer.load(output / "mcp-binding.json")["surface"], "surface:" + "d" * 64)
            spec = importlib.util.spec_from_file_location("acceptance_wire", bundle / "acceptance_wire.py")
            codec = importlib.util.module_from_spec(spec); spec.loader.exec_module(codec)
            history = codec.decode((output / "mcp-surface/ledger.cbor").read_bytes())
            self.assertEqual(history["identity"], "surface:" + "d" * 64)
            self.assertEqual(history["contract_profile"], "surface-0.2")
            self.assertEqual(history["records"], {})
            self.assertFalse(history["running"])
            self.assertNotIn("grants", history)
            self.assertLess((output / "runtime.json").stat().st_size, 4_194_304)

    @unittest.skipUnless(os.environ.get("COGLET_ACCEPTANCE_BUNDLE"), "requires real bundle")
    def test_release_bundled_installer_runs_without_checkout(self):
        bundle = Path(os.environ["COGLET_ACCEPTANCE_BUNDLE"])
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as temp:
            base = Path(temp); plan = base / "plan.json"; plan.write_text(json.dumps(config()))
            output = base / "runtime"
            subprocess.run([sys.executable, str(bundle / "install_companion_acceptance.py"),
                            "--guest", installer.PROFILE, "--config", str(plan), "--output-dir", str(output),
                            "--wal", str(output / "runtime.wal"), "--grant", "overlay.clear"], cwd=base, check=True)
            self.assertTrue((output / "runtime.json").exists())

if __name__ == "__main__":
    unittest.main()
