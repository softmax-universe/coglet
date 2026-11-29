"""Distribution checks over synthetic archives, not native build or product execution proof."""
import importlib.util
import json
from pathlib import Path
import plistlib
import tempfile
import unittest
import zipfile

SPEC = importlib.util.spec_from_file_location("macos_framework", Path(__file__).with_name("macos_framework.py"))
assert SPEC is not None and SPEC.loader is not None
TAG = "macos-runtime-v0.0.0-rc1"


class DistributionTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.framework = self.root / "CogletRuntime.xcframework"
        self.framework.mkdir()
        self.entry = {"LibraryIdentifier": "macos-arm64_x86_64", "LibraryPath": "libCogletRuntime.a", "HeadersPath": "Headers", "SupportedArchitectures": ["arm64", "x86_64"], "SupportedPlatform": "macos"}
        folder = self.framework / "macos-arm64_x86_64"
        (folder / "Headers").mkdir(parents=True)
        self.lib = folder / "libCogletRuntime.a"
        self.lib.write_bytes(b"!<arch>\nfixture only")
        (folder / "Headers/coglet_runtime.h").write_text("fixture header")
        (folder / "Headers/module.modulemap").write_text("fixture module")
        self.save_plist()

    def save_plist(self):
        (self.framework / "Info.plist").write_bytes(plistlib.dumps({"AvailableLibraries": [self.entry], "XCFrameworkFormatVersion": "1.0"}))

    def module(self):
        module = importlib.util.module_from_spec(SPEC)
        SPEC.loader.exec_module(module)
        return module

    def seal(self, tag=TAG):
        return self.module().seal(self.framework, self.root / "out", tag, "a" * 40, "fixture rust", "fixture Xcode")

    def test_sealed_inventory_and_zip_are_bound(self):
        manifest = self.seal()
        data = json.loads(manifest.read_text())
        self.assertEqual(data["source_sha"], "a" * 40)
        self.assertEqual(data["platforms"], ["arm64", "x86_64"])
        self.assertEqual(data["minimum_macos"], "14.0")
        self.assertEqual(data["archive"]["name"], f"CogletRuntime-{TAG}.macos.xcframework.zip")
        self.module().verify(manifest.parent)
        archive = manifest.parent / data["archive"]["name"]
        with zipfile.ZipFile(archive) as z:
            self.assertEqual(len(z.namelist()), 4)
        archive.write_bytes(archive.read_bytes() + b"corruption")
        with self.assertRaises(ValueError):
            self.module().verify(manifest.parent)

    def test_tampered_manifest_and_sums_are_refused(self):
        manifest = self.seal()
        original = manifest.read_text()
        manifest.write_text(original.replace("a" * 40, "b" * 40))
        with self.assertRaises(ValueError):
            self.module().verify(manifest.parent)
        manifest.write_text(original)
        (manifest.parent / "SHA256SUMS").write_text("0" * 64 + "  x\n")
        with self.assertRaises(ValueError):
            self.module().verify(manifest.parent)

    def test_wrong_architectures_or_platform_are_refused(self):
        for key, value in [("SupportedArchitectures", ["arm64"]), ("SupportedPlatform", "ios"), ("SupportedPlatformVariant", "maccatalyst")]:
            saved = dict(self.entry)
            self.entry[key] = value
            self.save_plist()
            with self.assertRaises(ValueError, msg=key):
                self.seal()
            self.entry = saved
        self.entry["LibraryIdentifier"] = "../outside"
        self.save_plist()
        with self.assertRaises(ValueError):
            self.seal()

    def test_symlink_is_refused(self):
        (self.framework / "external").symlink_to(self.root)
        with self.assertRaises(ValueError):
            self.seal()

    def test_fault_injection_symbols_are_refused(self):
        for marker in (b"_coglet_surface_test_hold", b"_coglet_runtime_test_panic"):
            self.lib.write_bytes(b"!<arch>\n" + marker)
            with self.assertRaises(ValueError, msg=marker):
                self.seal()

    def test_existing_output_and_invalid_identity_are_refused(self):
        self.seal()
        with self.assertRaises(FileExistsError):
            self.seal()
        for tag in ("v0.0.0-rc1", "ios-runtime-v0.0.0-rc1", "macos-runtime-v0.0.0-rc0"):
            with self.assertRaises(ValueError, msg=tag):
                self.module().seal(self.framework, self.root / tag, tag, "a" * 40, "r", "x")
        with self.assertRaises(ValueError):
            self.module().seal(self.framework, self.root / "sha", TAG, "A" * 40, "r", "x")


if __name__ == "__main__":
    unittest.main()
