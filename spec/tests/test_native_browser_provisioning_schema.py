"""Portable JSON Schema coverage; Mac release-policy discovery is stdlib-only.

This uses the explicitly mocked serializer fixture, never compiled execution.
"""
import copy
import hashlib
import importlib.util
import json
from pathlib import Path
import unittest
from jsonschema import Draft202012Validator
from referencing import Registry, Resource
from referencing.jsonschema import DRAFT202012

ROOT = Path(__file__).resolve().parents[2]
APP = ROOT / "apps/softmax-mac"
SPEC = importlib.util.spec_from_file_location("browser_provisioning_fixture", APP / "scripts/tests/test_browser_work_provisioning.py")
assert SPEC is not None and SPEC.loader is not None
fixture = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fixture)
installer = fixture.installer


class NativeBrowserProvisioningSchemaTests(unittest.TestCase):
    def test_all_browser_pin_consumers_match_distribution(self):
        pin = (ROOT / "spec/catalogs/browser.catalog.v1.sha256").read_text().strip()
        self.assertEqual(hashlib.sha256((ROOT / "spec/catalogs/browser.catalog.v1.json").read_bytes()).hexdigest(), pin)
        for path in [
            "crates/coglet-types/src/browser_work.rs",
            "apps/softmax-mac/Runtime/Sources/SoftmaxRuntime/BrowserSurfaceProvisioning.swift",
            "apps/softmax-mac/Surface/Sources/SoftmaxAppSurface/FaceWorkProvisioning.swift",
            "apps/softmax-mac/tools/install_speech_echo.py",
            "apps/softmax-mac/tools/runtime-config.schema.json",
        ]:
            with self.subTest(path=path):
                self.assertIn('"' + pin + '"', (ROOT / path).read_text())

    def test_independent_consumer_schema_and_tampering(self):
        case = fixture.BrowserWorkProvisioningTests("test_install_serializes_only_independent_consumer_selections")
        case.setUp()
        self.addCleanup(case.doCleanups)
        case.test_install_serializes_only_independent_consumer_selections()
        runtime = json.loads((case.root / "consumer/runtime.json").read_text())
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

if __name__ == "__main__":
    unittest.main()
