"""Portable provisioning tests; native Swift suites remain required on macOS."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

APP = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("face_work_installer", APP / "tools/install_speech_echo.py")
assert SPEC is not None and SPEC.loader is not None
installer = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(installer)


class FaceWorkProvisioningTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="face-work-provisioning-")
        self.addCleanup(self.temp.cleanup)
        self.path = Path(self.temp.name) / "work.json"
        self.coglet = "coglet:" + "1" * 64
        self.surface = "surface:" + "2" * 64
        self.config = {"catalog_sha256": (installer.ROOT / "spec/catalogs/intent.catalog.v1.sha256").read_text().strip(),
                       "speech_source": self.surface, "router_source": "surface:" + "3" * 64,
                       "executor": "coglet:" + "4" * 64, "timeout_us": 1_000_000}
        self.write()

    def write(self):
        self.path.write_text(json.dumps(self.config))

    def prepare(self, **overrides):
        arguments = dict(coglet=self.coglet, surface=self.surface, grants=sorted(installer.WORK_GRANTS))
        arguments.update(overrides)
        return installer.prepare_face_work(self.path, **arguments)

    def test_preserves_exact_bytes_and_reads_release_pin(self):
        raw, catalog = self.prepare()
        self.assertEqual(raw, self.path.read_bytes())
        self.assertEqual(catalog["sha256"], installer.digest(catalog["json"].encode()))
        self.assertEqual(catalog["sha256"], self.config["catalog_sha256"])

    def test_no_inferred_grants_or_identities(self):
        for values in ({"grants": []}, {"grants": ["intent.request"]}, {"coglet": None}, {"surface": None},
                       {"grants": list(installer.WORK_GRANTS) + ["intent.request"]}):
            with self.subTest(values=values), self.assertRaises(ValueError):
                self.prepare(**values)

    def test_closed_schema_sources_timeout_and_pin(self):
        for key, value in [("router_source", self.surface), ("speech_source", "surface:" + "5" * 64),
                           ("router_source", "hub:bad"), ("executor", self.coglet),
                           ("executor", "surface:" + "4" * 64), ("catalog_sha256", "0" * 64),
                           ("timeout_us", True), ("timeout_us", 1.5), ("timeout_us", 0),
                           ("timeout_us", 30_000_001), ("unexpected", "authority")]:
            original = self.config.copy()
            self.config[key] = value
            self.write()
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                self.prepare()
            self.config = original
        self.path.write_text(json.dumps(self.config)[:-1] + ', "timeout_us": 1}')
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.prepare()

    def test_invalid_options_fail_before_compile_or_install(self):
        for options in ({"work_config": self.path}, {"work_grants": ["intent.request"]},
                        {"coglet": self.coglet},
                        {"work_config": self.path, "realtime_route": "openai_realtime"}):
            with patch.object(installer, "run") as run:
                with self.assertRaises(ValueError):
                    installer.install(Path(self.temp.name) / "output", Path(self.temp.name) / "runtime.wal", **options)
                run.assert_not_called()
                self.assertFalse((Path(self.temp.name) / "output").exists())

    def test_swift_pin_matches_distributed_catalog(self):
        source = (APP / "Surface/Sources/SoftmaxAppSurface/FaceWorkProvisioning.swift").read_text()
        self.assertIn('catalogPin = "' + self.config["catalog_sha256"] + '"', source)


if __name__ == "__main__":
    unittest.main()
