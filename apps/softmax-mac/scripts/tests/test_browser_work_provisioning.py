"""Portable installer validation, not native execution or registration proof."""
import copy
import importlib.util
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from jsonschema import Draft202012Validator
from referencing import Registry, Resource
from referencing.jsonschema import DRAFT202012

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
        registry = Registry()
        for path in (installer.ROOT / "spec").rglob("*.schema.json"):
            schema = json.loads(path.read_text())
            resource = Resource.from_contents(schema, default_specification=DRAFT202012)
            registry = registry.with_resource(path.as_uri(), resource)
            if "$id" in schema:
                registry = registry.with_resource(schema["$id"], resource)
        schema_path = APP / "tools/runtime-config.schema.json"
        schema = {"$id": schema_path.as_uri(), **json.loads(schema_path.read_text())}
        Draft202012Validator.check_schema(schema)
        validator = Draft202012Validator(schema, registry=registry)
        validator.validate(runtime)
        for operation in ["browser.commit", "browser.sensitive", "browser.extract", "speech.speak_chunk"]:
            tampered = copy.deepcopy(runtime)
            tampered["setup"]["manifest"]["required_capabilities"].append(operation)
            self.assertFalse(validator.is_valid(tampered), operation)
        for pin in ["0" * 64, (installer.ROOT / "spec/catalogs/intent.catalog.v1.sha256").read_text().strip()]:
            tampered = copy.deepcopy(runtime); tampered["trusted_extension_catalogs"][0]["sha256"] = pin
            self.assertFalse(validator.is_valid(tampered), pin)
        tampered = copy.deepcopy(runtime); tampered["setup"]["initial_files"]["/code/face/work.json"] = "7b7d"
        self.assertFalse(validator.is_valid(tampered))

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
