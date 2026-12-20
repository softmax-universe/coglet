"""Exercise the real Swift PATH helper when a Swift toolchain is installed."""
from pathlib import Path
import json
import shutil
import subprocess
import tempfile
import unittest

APP = Path(__file__).resolve().parents[2]
SOURCE = APP / 'Sources/SoftmaxApp/CogentHubSupervisor.swift'


class HubChildEnvironmentTests(unittest.TestCase):
    def test_config_has_empty_grants(self):
        source = SOURCE.read_text()
        start = source.index('            let config: [String: Any] = ')
        end = source.index('\n            let url = ', start)
        config = source[start:end]
        self.assertIn('"grants": [] as [Any]', config)
        self.assertNotIn('"conversation"', config)

    @unittest.skipUnless(shutil.which('swift'), 'Swift toolchain not installed')
    def test_actual_swift_config_serialization(self):
        source = SOURCE.read_text()
        start = source.index('            let config: [String: Any] = ')
        end = source.index('\n            let url = ', start)
        program = ('import Foundation\nlet device = "fixture-device"\n'
                   'let face = "coglet:fixture-face"\n' + source[start:end] +
                   '\nlet data = try JSONSerialization.data(withJSONObject: config)\n'
                   'print(String(decoding: data, as: UTF8.self))\n')
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'config.swift'
            path.write_text(program)
            result = subprocess.run(['swift', str(path)], check=True,
                                    capture_output=True, text=True, timeout=90)
        config = json.loads(result.stdout)
        self.assertEqual(config['peers'], [{'device': 'fixture-device', 'grants': []}])
        self.assertEqual(config['app_presence']['paired_device'], 'fixture-device')

    def test_launch_uses_child_environment_and_overlay_module_is_independent(self):
        source = SOURCE.read_text()
        self.assertIn('process.environment = Self.childEnvironment(', source)
        overlay = APP / 'Sources/SoftmaxApp/Overlay/OverlayImageCardView.swift'
        self.assertNotIn('ValidatedWorkspaceFile', overlay.read_text())
        self.assertTrue((APP / 'Sources/SoftmaxApp/OverlayImageDecoder.swift').exists())

    @unittest.skipUnless(shutil.which('swift'), 'Swift toolchain not installed')
    def test_actual_swift_bootstrap(self):
        source = SOURCE.read_text()
        start = source.index('    static func bootstrap(')
        end = source.index('\n    private func exited(', start)
        pairing = (APP / 'Sources/SoftmaxCore/HubPairing.swift').read_text()
        # Use the production parser and pairing type, not a Python reimplementation.
        pairing = pairing.replace('import Darwin', '#if canImport(Darwin)\nimport Darwin\n#else\nimport Glibc\n#endif')
        program = pairing + '\nenum HubError: Error { case pairing, unavailable }\n'
        program += 'struct Supervisor {\n' + source[start:end] + '\n}\n' + r'''
let device = String(repeating: "b", count: 64)
let hub = String(repeating: "a", count: 64)
let invite = String(repeating: "c", count: 64)
func bootstrap(_ invites: Any?) throws -> HubPairing {
    var object: [String: Any] = ["hub": hub, "direct_addresses": ["127.0.0.1:4242"]]
    if let invites { object["invites"] = invites }
    return try Supervisor.bootstrap(JSONSerialization.data(withJSONObject: object), device: device)
}
for invites in [[device: invite], [:]] {
    let pairing = try bootstrap(invites)
    precondition(pairing.hub == hub && pairing.device == device)
    precondition(pairing.addresses == ["127.0.0.1:4242"])
    precondition(pairing.invite == invites[device])
}
for invites: Any? in [[device: "not-hex"], [device: String(repeating: "g", count: 64)],
                      [device: ""], [device: 42], NSNull(), nil] {
    do {
        _ = try bootstrap(invites)
        fatalError("Malformed invites must fail")
    } catch HubError.unavailable {} // Other errors fail the test.
}
'''
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'bootstrap.swift'
            path.write_text(program)
            subprocess.run(['swift', str(path)], check=True, capture_output=True, text=True, timeout=90)

    @unittest.skipUnless(shutil.which('swift'), 'Swift toolchain not installed')
    def test_actual_swift_helper(self):
        source = SOURCE.read_text()
        start = source.index('    static func childEnvironment(')
        end = source.index('\n    static func bootstrap(', start)
        helper = source[start:end]
        program = 'import Foundation\nstruct Supervisor {\n' + helper + '\n}\n' + r'''
let home = URL(fileURLWithPath: "/Users/test")
let system = "/usr/bin:/bin:/usr/sbin:/sbin"
let tools = "/Users/test/.local/bin:/opt/homebrew/bin:/usr/local/bin"
for input in [["PATH": system], [:], ["PATH": ""]] {
    let actual = Supervisor.childEnvironment(input, home: home)
    precondition(actual["PATH"] == tools + ":" + system)
    precondition(Supervisor.childEnvironment(actual, home: home) == actual)
}
let fixture = Supervisor.childEnvironment(["PATH": "/fixture:" + system, "KEEP": "yes"], home: home)
precondition(fixture["PATH"] == "/fixture:" + tools + ":" + system)
precondition(fixture["KEEP"] == "yes")
'''
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'environment.swift'
            path.write_text(program)
            subprocess.run(['swift', str(path)], check=True, capture_output=True, text=True, timeout=90)
