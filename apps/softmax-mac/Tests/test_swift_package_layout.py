#!/usr/bin/env python3
"""Guard the single app package and its existing module/source boundaries.

On Swift-equipped hosts also validate the manifest through SwiftPM itself.
"""
import json
from pathlib import Path
import re
import shutil
import subprocess
import unittest

APP = Path(__file__).resolve().parents[1]
REPO = APP.parents[1]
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
    def test_only_one_manifest_and_existing_source_boundaries(self):
        self.assertEqual(sorted(APP.glob("**/Package.swift")), [APP / "Package.swift"])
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

    def test_ci_and_helper_do_not_resolve_removed_packages(self):
        workflow = (REPO / ".github/workflows/softmax-mac.yml").read_text()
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
