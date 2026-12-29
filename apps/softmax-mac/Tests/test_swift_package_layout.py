#!/usr/bin/env python3
"""Guard the single app package and its existing module/source boundaries.

On Swift-equipped hosts also validate the manifest through SwiftPM itself.
"""
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

APP = Path(__file__).resolve().parents[1]
REPO = APP.parents[1]
# Xcode/SwiftPM caches restore vendor manifests under these trees.
GENERATED_MANIFEST_ROOTS = frozenset({".build", "build", ".swiftpm"})


def source_package_manifests(root: Path) -> list[Path]:
    return sorted(
        path
        for path in root.glob("**/Package.swift")
        if not any(part in GENERATED_MANIFEST_ROOTS for part in path.relative_to(root).parts)
    )


TARGETS = {
    "SoftmaxCore": "Sources/SoftmaxCore",
    "SoftmaxCoreTests": "Tests/SoftmaxCoreTests",
    "MCPHostPlatform": "MCPHost/Sources/MCPHostPlatform",
    "MCPHostCore": "MCPHost/Sources/MCPHostCore",
    "SoftmaxMCPHost": "MCPHost/Sources/SoftmaxMCPHost",
    "MCPAdapterTests": "MCPHost/Tests/MCPAdapterTests",
    "SoftmaxAppSurface": "Surface/Sources/SoftmaxAppSurface",
    "SoftmaxAppSurfaceTests": "Surface/Tests/SoftmaxAppSurfaceTests",
}
MAC_TARGETS = {
    "BearKit": "BearKit",
    "BearKitTests": "BearKit/Tests/BearKitTests",
    "BabybearFace": "BabybearFace/Sources/BabybearFace",
    "BabybearFaceTests": "BabybearFace/Tests/BabybearFaceTests",
    "SoftmaxRuntime": "Runtime/Sources/SoftmaxRuntime",
    "RuntimeHostTests": "Runtime/Tests/RuntimeHostTests",
    "SpeechCallbackFixture": "Tests/SpeechCallbackFixture",
    "LocalSpeechInputTests": "Tests/LocalSpeechInputTests",
    "SoftmaxScreen": "Sources/SoftmaxApp/Screen",
    "ScreenCaptureExclusionTests": "Tests/ScreenCaptureExclusionTests",
    "SoftmaxBrowserKit": "BrowserHost/Sources/SoftmaxBrowserKit",
    "SoftmaxBrowserHost": "BrowserHost/Sources/SoftmaxBrowserHost",
    "SoftmaxBrowser": "Sources/SoftmaxApp/Browser",
    "SoftmaxBrowserRuntime": "Sources/SoftmaxApp/BrowserRuntime",
    "BrowserBridgeProtocolTests": "Tests/BrowserBridgeProtocolTests",
    "OverlayWorkerSupport": "OverlayWorkerSupport",
    "SoftmaxOverlay": "Sources/SoftmaxApp/Overlay",
    "SoftmaxOverlayWorker": "OverlayWorker",
    "OverlayCoreTests": "Tests/OverlayCoreTests",
}


class SwiftPackageLayoutTests(unittest.TestCase):
    def test_generated_checkout_manifests_are_ignored(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            (root / "Package.swift").write_text("// app")
            sparkle = root / "build" / "SourcePackages" / "checkouts" / "Sparkle"
            sparkle.mkdir(parents=True)
            (sparkle / "Package.swift").write_text("// sparkle")
            nested = root / "Runtime"
            nested.mkdir()
            (nested / "Package.swift").write_text("// nested source package")
            swiftpm = root / ".build" / "checkouts" / "foo"
            swiftpm.mkdir(parents=True)
            (swiftpm / "Package.swift").write_text("// swiftpm")
            self.assertEqual(
                source_package_manifests(root),
                [root / "Package.swift", root / "Runtime" / "Package.swift"],
            )

    def test_only_one_manifest_and_existing_source_boundaries(self):
        self.assertEqual(source_package_manifests(APP), [APP / "Package.swift"])
        source = (APP / "Package.swift").read_text()
        for name, path in (TARGETS | MAC_TARGETS).items():
            self.assertTrue((APP / path).is_dir(), path)
            self.assertRegex(source, r'name: "' + name + r'"')
        self.assertNotRegex(source, r'\.package\(path: "(?:Runtime|Surface|MCPHost)"')
        self.assertIn('exclude: ["Fixtures"]', source)

    def test_xcode_references_one_local_app_package(self):
        project = (APP / "project.yml").read_text()
        packages = project.split("packages:\n", 1)[1].split("targets:\n", 1)[0]
        self.assertNotRegex(packages, r'path: (?:Runtime|Surface|MCPHost)\b')
        self.assertEqual(len(re.findall(r'^    path: \.$', packages, re.M)), 1)
        for product in ("SoftmaxRuntime", "SoftmaxAppSurface", "MCPHostCore"):
            self.assertIn("package: SoftmaxCore\n        product: " + product, project)

<<<<<<< 6348d5c627effc0cf4c8a0940eff741e3c5ce8a9
    def test_browser_tests_support_the_xcode_source_compiled_target(self):
        # Xcode compiles these sources into the test bundle, whereas SwiftPM
        # supplies separate modules. Guard imports, never the test classes.
        for path in (APP / "Tests/BrowserBridgeProtocolTests").glob("*.swift"):
            lines = path.read_text().splitlines()
            for index, line in enumerate(lines):
                match = re.fullmatch(r'(?:@testable )?import (SoftmaxBrowser(?:Kit)?)', line)
                if match:
                    self.assertEqual(lines[index - 1], f"#if canImport({match[1]})", str(path))
                    self.assertEqual(lines[index + 1], "#endif", str(path))
=======
    def test_browser_tests_support_xcode_same_module_sources(self):
        # SwiftPM supplies these as modules; Xcode compiles their sources into
        # BrowserBridgeProtocolTests itself, so those imports must be optional.
        project = (APP / "project.yml").read_text()
        target = project.split("  BrowserBridgeProtocolTests:\n", 1)[1].split("  SoftmaxCoreTests:\n", 1)[0]
        self.assertIn("path: BrowserHost/Sources/SoftmaxBrowserKit", target)
        self.assertIn("path: Sources/SoftmaxApp/Browser", target)
        for path in sorted((APP / "Tests/BrowserBridgeProtocolTests").glob("*.swift")):
            source = path.read_text()
            for module in ("SoftmaxBrowserKit", "SoftmaxBrowser"):
                if re.search(r"^import " + module + r"$", source, re.M):
                    self.assertIn(
                        f"#if canImport({module})\nimport {module}\n#endif",
                        source, str(path),
                    )
>>>>>>> 96d26b9702534da38f0d68c91c0e2f4533d633c3

    def test_ci_and_helper_do_not_resolve_removed_packages(self):
        workflow = "\n".join(
            (REPO / ".github/workflows" / name).read_text()
            for name in ("softmax-mac.yml", "softmax-mac-deep.yml")
        )
        self.assertNotRegex(workflow, r'--package-path apps/softmax-mac/(?:Runtime|Surface|MCPHost)\b')
        self.assertNotIn("SWIFT_RUNTIME_SCRATCH_PATH", workflow)
        helper = (APP / "scripts/build-mcp-helper.sh").read_text()
        self.assertNotIn('$root/MCPHost', helper)
        self.assertIn('--package-path "$root"', helper)

    @unittest.skipUnless(shutil.which("swift"), "Swift toolchain unavailable")
    def test_swiftpm_manifest_target_paths_and_products(self):
        result = subprocess.run(["swift", "package", "--package-path", str(APP), "dump-package"],
                                check=True, capture_output=True, text=True, timeout=120)
        package = json.loads(result.stdout)
        targets = {target["name"]: target for target in package["targets"]}
        expected = TARGETS | MAC_TARGETS if "SoftmaxRuntime" in targets else TARGETS
        self.assertEqual(set(targets), set(expected))
        for name, path in expected.items():
            self.assertEqual(targets[name].get("path") or
                             ("Tests/" if name.endswith("Tests") else "Sources/") + name, path)
        products = {product["name"] for product in package["products"]}
        self.assertTrue({"SoftmaxCore", "SoftmaxAppSurface", "MCPHostCore", "SoftmaxMCPHost"} <= products)
        if "SoftmaxRuntime" in targets:
            self.assertIn("SoftmaxRuntime", products)


if __name__ == "__main__":
    unittest.main()
