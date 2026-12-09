"""Portable installer validation, not native execution or registration proof."""
import copy
import importlib.util
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


APP = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("browser_installer", APP / "tools/install_speech_echo.py")
assert SPEC is not None and SPEC.loader is not None
installer = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(installer)


class BrowserWorkProvisioningTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="browser-provisioning-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.path = self.root / "browser.json"
        self.wasm = b"\0asm\x01\0\0\0"
        self.binding = {"role": "browser-work/v1", "browser_executor": "coglet:" + "4" * 64,
                        "wasm_sha256": installer.digest(self.wasm), "browser_adapter": "surface:" + "5" * 64,
                        "intent_catalog_sha256": installer.INTENT_V2_PIN, "browser_catalog_sha256": installer.BROWSER_PIN,
                        "generation": 1}
        self.config = {"binding": self.binding, "owner": "coglet:" + "1" * 64,
                       "router_source": "surface:" + "3" * 64, "origins": ["https://example.com"]}
        self.write()

    def write(self):
        self.path.write_text(json.dumps(self.config))

    def prepare(self, **overrides):
        arguments = dict(coglet=self.binding["browser_executor"], surface=self.binding["browser_adapter"],
                         grants=sorted(installer.BROWSER_GRANTS))
        arguments.update(overrides)
        return installer.prepare_browser_work(self.path, **arguments)

    def test_exact_bytes_pins_and_independent_manifest(self):
        raw, catalogs, binding = self.prepare()
        self.assertEqual(raw, self.path.read_bytes())
        self.assertEqual(binding, self.binding)
        self.assertEqual([c["sha256"] for c in catalogs], [installer.INTENT_V2_PIN, installer.BROWSER_PIN])
        for c in catalogs:
            self.assertEqual(installer.digest(c["json"].encode()), c["sha256"])

    def test_tampered_missing_or_extra_binding_fields(self):
        for key, value in [("role", "browser-work"), ("browser_executor", "*"), ("wasm_sha256", "bad"),
                           ("browser_adapter", "surface:bad"), ("intent_catalog_sha256", "0" * 64),
                           ("browser_catalog_sha256", "0" * 64), ("generation", 0), ("generation", True),
                           ("generation", 1.0), ("generation", 2**64), ("extra", "no")]:
            config = copy.deepcopy(self.config)
            self.config["binding"][key] = value
            self.write()
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                self.prepare()
            self.config = config
        for key in self.binding:
            config = copy.deepcopy(self.config)
            del self.config["binding"][key]
            self.write()
            with self.subTest(missing=key), self.assertRaises(ValueError):
                self.prepare()
            self.config = config
        self.write()
        self.path.write_text(self.path.read_text().replace('"generation": 1', '"generation": 0, "gener\\u0061tion": 1'))
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.prepare()

    def test_no_inferred_grants_keys_or_origins(self):
        for overrides in [{"coglet": None}, {"surface": "surface:" + "6" * 64}, {"grants": []},
                          {"grants": list(installer.BROWSER_GRANTS) + ["browser.commit"]},
                          {"grants": list(installer.BROWSER_GRANTS) + ["browser.extract"]}]:
            with self.subTest(overrides=overrides), self.assertRaises(ValueError):
                self.prepare(**overrides)
        for origin in ["https://127.0.0.1", "https://0x7f.1", "https://example.com/", "https://example.com?token=x", "*", "https://a\n.com"]:
            self.config["origins"] = [origin]; self.write()
            with self.subTest(origin=origin), self.assertRaises(ValueError):
                self.prepare()
        self.config["origins"] = ["https://0xfoo.0xbar"]; self.write()
        self.prepare()

    def test_face_v2_is_explicit_and_v1_is_not_upgraded(self):
        face = {"catalog_sha256": installer.INTENT_V2_PIN, "speech_source": "surface:" + "2" * 64,
                "router_source": self.config["router_source"], "executor": self.binding["browser_executor"],
                "timeout_us": 1_000_000, "browser": self.binding}
        self.path.write_text(json.dumps(face))
        arguments = dict(coglet=self.config["owner"], surface=face["speech_source"], grants=list(installer.WORK_GRANTS))
        raw, catalog = installer.prepare_face_work(self.path, **arguments)
        self.assertEqual(raw, self.path.read_bytes())
        self.assertEqual(catalog["sha256"], installer.INTENT_V2_PIN)
        del face["browser"]
        self.path.write_text(json.dumps(face))
        with self.assertRaises(ValueError):
            installer.prepare_face_work(self.path, **arguments)
        face["catalog_sha256"] = (installer.ROOT / "spec/catalogs/intent.catalog.v1.sha256").read_text().strip()
        self.path.write_text(json.dumps(face))
        _, catalog = installer.prepare_face_work(self.path, **arguments)
        self.assertEqual(catalog["sha256"], face["catalog_sha256"])

    def test_install_serializes_only_independent_consumer_selections(self):
        # Deliberately model the compiler/qualifier here; this is serializer proof,
        # not compiled guest qualification. Real native test evidence is separate.
        target = self.root / "target/wasm32-wasip1/release"
        target.mkdir(parents=True)
        (target / "coglet_browser_work.wasm").write_bytes(self.wasm)
        output = self.root / "consumer"
        with patch.dict(os.environ, CARGO_TARGET_DIR=str(self.root / "target")), patch.object(installer, "run"):
            binding, runtime = installer.install(output, self.root / "consumer.wal", browser_config=self.path,
                browser_grants=list(installer.BROWSER_GRANTS), coglet=self.binding["browser_executor"], surface=self.binding["browser_adapter"])
        self.assertEqual(binding, {"surface": self.binding["browser_adapter"], "permitted_coglets": [self.binding["browser_executor"]]})
        manifest = runtime["setup"]["manifest"]
        self.assertEqual(set(manifest["required_capabilities"]), {"intent.complete", "browser.open", "browser.keep"})
        self.assertEqual(set(manifest["subscriptions"]), {"intent.assign", "browser.stopped", "action.outcome"})
        self.assertEqual(manifest["exclusive_outputs"], [])
        self.assertNotIn("/code/face/identity.json", runtime["setup"]["initial_files"])
        self.assertEqual((output / "runtime.json").stat().st_mode & 0o777, 0o600)
        self.assertEqual(json.loads((output / "runtime.json").read_bytes()), runtime)
        self.assertFalse((self.root / "consumer.wal").exists())


    def test_managed_preparation_never_uses_echo_fixture_principals(self):
        with patch.object(installer, "run") as run:
            with self.assertRaisesRegex(ValueError, "explicit Face or browser-work"):
                installer.install(self.root / "managed", self.root / "managed.wal", managed_preparation=True)
        run.assert_not_called()
        self.assertFalse((self.root / "managed").exists())

    def test_managed_preparation_exports_exact_plain_code_for_router_recipe(self):
        # Serializer-only test; compiled publication tests exercise real signing.
        target = self.root / "target/wasm32-wasip1/release"
        target.mkdir(parents=True)
        (target / "coglet_browser_work.wasm").write_bytes(self.wasm)
        output = self.root / "managed"
        source_tree = "17" * 32
        executable = self.root / "qualifier"
        executable.write_bytes(b"TEST ONLY transform artifact")
        with patch.dict(os.environ, CARGO_TARGET_DIR=str(self.root / "target")), patch.object(installer, "run"), patch.object(installer, "capture", return_value=source_tree), patch.object(installer, "captured_snapshot", return_value=source_tree), patch.object(installer, "snapshot", return_value=source_tree), patch.object(installer.compiled_inputs, "qualifier", return_value=(executable, executable.read_bytes())), patch.object(installer.compiled_inputs, "recipe", return_value=b"TEST ONLY recipe and lock bytes"):
            (output / "source/docs/adr").mkdir(parents=True)
            (output / "source/docs/adr/0003-determinism-rules.md").write_bytes(b"TEST ONLY policy")
            _, runtime = installer.install(output, self.root / "managed.wal", browser_config=self.path,
                browser_grants=list(installer.BROWSER_GRANTS), coglet=self.binding["browser_executor"],
                surface=self.binding["browser_adapter"], managed_preparation=True)
        self.assertEqual(json.loads((output / "build.json").read_text())["source_tree"], source_tree)
        self.assertEqual(json.loads((output / "build.json").read_text())["version"], "2.0")
        self.assertEqual(json.loads((output / "code/manifest.json").read_bytes()), runtime["setup"]["manifest"])
        for path, raw in runtime["setup"]["initial_files"].items():
            exported = output / "code" / path.removeprefix("/code/")
            self.assertEqual(exported.read_bytes(), bytes.fromhex(raw))
            self.assertEqual(exported.stat().st_mode & 0o777, 0o600)
        self.assertFalse((self.root / "managed.wal").exists())
        self.assertFalse(list(output.rglob("*.key")))
        provenance = json.loads((output / "build.json").read_bytes())
        inputs = json.loads((output / "evidence/inputs.json").read_bytes())
        for name in ["recipe", "policy", "transform", "original", "rewritten"]:
            retained = (output / "evidence/inputs" / inputs[name]).read_bytes()
            self.assertEqual(installer.digest(retained), provenance[name + "_sha256"])
        self.assertEqual((output / "evidence/inputs" / inputs["transform"]).read_bytes(), executable.read_bytes())

    def test_mismatched_compiled_artifact_is_not_re_pinned(self):
        target = self.root / "target/wasm32-wasip1/release"
        target.mkdir(parents=True)
        (target / "coglet_browser_work.wasm").write_bytes(self.wasm + b"\0")
        with patch.dict(os.environ, CARGO_TARGET_DIR=str(self.root / "target")), patch.object(installer, "run"):
            with self.assertRaisesRegex(ValueError, "explicitly reviewed binding"):
                installer.install(self.root / "bad", self.root / "bad.wal", browser_config=self.path,
                    browser_grants=list(installer.BROWSER_GRANTS), coglet=self.binding["browser_executor"], surface=self.binding["browser_adapter"])
        self.assertFalse((self.root / "bad/runtime.json").exists())


if __name__ == "__main__":
    unittest.main()
