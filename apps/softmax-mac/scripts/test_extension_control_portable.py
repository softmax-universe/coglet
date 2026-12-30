#!/usr/bin/env python3
"""Run the native envelope/disabled-state value tests on Linux without Apple APIs.

Copy only the platform-independent portion of the real protocol and its tests
into a temporary Swift package. No source or assertion is rewritten. Socket,
consent actor and installed-extension tests still require native qualification.
"""
import pathlib
import subprocess
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[1]
KIT = ROOT / "BrowserHost/Sources/SoftmaxBrowserKit"
TEST = ROOT / "Tests/BrowserBridgeProtocolTests/BrowserExtensionControlTests.swift"

with tempfile.TemporaryDirectory(prefix="extension-contract-") as temporary:
    package = pathlib.Path(temporary)
    source = package / "Sources/SoftmaxBrowserKit"
    tests = package / "Tests/ContractTests"
    source.mkdir(parents=True)
    tests.mkdir(parents=True)
    (package / "Package.swift").write_text('''// swift-tools-version: 6.0
import PackageDescription
let package = Package(name: "Contract", targets: [
    .target(name: "SoftmaxBrowserKit"),
    .testTarget(name: "ContractTests", dependencies: ["SoftmaxBrowserKit"])
])
''')
    for name in ["BrowserJSON.swift", "BrowserExtensionControl.swift"]:
        (source / name).write_text((KIT / name).read_text())
    protocol = (KIT / "BrowserBridgeProtocol.swift").read_text()
    # Security is used only by BrowserRandom, which is not part of these value tests.
    protocol = protocol.split("public enum BrowserRandom {")[0].replace("import Security\n", "")
    (source / "BrowserBridgeProtocol.swift").write_text(protocol)
    test = TEST.read_text().split("    private final class Peer:")[0]
    test = test.replace("import SoftmaxBrowser\n", "") + "}\n"
    (tests / TEST.name).write_text(test)
    subprocess.run(["swift", "test", "--quiet", "--package-path", temporary], check=True)
