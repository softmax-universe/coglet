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
    @staticmethod
    def _configuration_source():
        source = SOURCE.read_text()
        start = source.index('    static func hubConfiguration(')
        end = source.rindex('}')  # the supervisor's closing brace
        return source, source[start:end]

    def test_configuration_anchors(self):
        source, _ = self._configuration_source()
        launch = source[source.index('func launch('):source.index('static func childEnvironment(')]
        self.assertIn('process.environment = Self.childEnvironment(ProcessInfo.processInfo.environment, '
                      'home: fm.homeDirectoryForCurrentUser)', launch)
        self.assertIn('Self.hubConfiguration(', launch)
        self.assertLess(source.index('func stop('), source.index('static func hubConfiguration('))
        self.assertLess(source.index('static func childEnvironment('), source.index('static func bootstrap('))
        self.assertLess(source.index('static func bootstrap('), source.index('private func exited('))
        self.assertNotIn('"conversation"', source)
        # Provider keys are never written into the hub configuration.
        self.assertNotIn('api_key', source)

    def _run_configuration(self, body):
        _, function = self._configuration_source()
        program = 'import Foundation\nstruct Supervisor {\n' + function + '\n}\n' + body
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'config.swift'
            path.write_text(program)
            result = subprocess.run(['swift', str(path)], check=True,
                                    capture_output=True, text=True, timeout=120)
        return [json.loads(line) for line in result.stdout.splitlines() if line.startswith('{')]

    @unittest.skipUnless(shutil.which('swift'), 'Swift toolchain not installed')
    def test_actual_swift_configuration(self):
        body = r'''
let home = URL(fileURLWithPath: "/Users/test")
func show(_ config: [String: Any]) {
    let data = try! JSONSerialization.data(withJSONObject: config, options: [.sortedKeys])
    print(String(decoding: data, as: UTF8.self))
}
func make(_ env: [String: String], _ executable: Set<String>, _ exists: Set<String>) -> [String: Any] {
    Supervisor.hubConfiguration(device: "fixture-device", face: "coglet:fixture-face", environment: env, home: home,
                                isExecutable: { executable.contains($0) }, pathExists: { exists.contains($0) })
}
// 0: nothing installed.  1: broker only.  2: broker + python only through unsafe /usr/bin shim.
show(make([:], [], []))
show(make([:], ["/opt/homebrew/bin/token-broker"], []))
show(make([:], ["/opt/homebrew/bin/token-broker", "/usr/bin/python3"], []))
// 3: /usr/bin/python3 accepted with developer tools. 4: Homebrew python and TOKEN_BROKER_BIN win.
show(make([:], ["/usr/local/bin/token-broker", "/usr/bin/python3"], ["/Library/Developer/CommandLineTools"]))
show(make(["TOKEN_BROKER_BIN": "/custom/token-broker"],
          ["/custom/token-broker", "/opt/homebrew/bin/token-broker", "/opt/homebrew/bin/python3", "/usr/bin/python3"],
          ["/Applications/Xcode.app"]))
// 5: the Mac's language reaches both transcription routes and the replies.
show(Supervisor.hubConfiguration(device: "fixture-device", face: "coglet:fixture-face", environment: [:], home: home,
                                 language: "en-US", isExecutable: { _ in true }, pathExists: { _ in true }))
// 6 and 7: the conversation is shared only if the person chose it and the sign-in tool is there.
show(Supervisor.hubConfiguration(device: "fixture-device", face: "coglet:fixture-face", environment: [:], home: home,
                                 sharesConversation: true, isExecutable: { $0 == "/Users/test/.local/bin/cloudflared" }, pathExists: { _ in false }))
show(Supervisor.hubConfiguration(device: "fixture-device", face: "coglet:fixture-face", environment: [:], home: home,
                                 sharesConversation: true, isExecutable: { _ in false }, pathExists: { _ in false }))
// 8 and 9: native Softmax OAuth tokenSocket works without cloudflared, and pairs with cloudflared fallback.
show(Supervisor.hubConfiguration(device: "fixture-device", face: "coglet:fixture-face", environment: [:], home: home,
                                 sharesConversation: true, tokenSocket: "/tmp/hub/auth.sock",
                                 isExecutable: { _ in false }, pathExists: { _ in false }))
show(Supervisor.hubConfiguration(device: "fixture-device", face: "coglet:fixture-face", environment: [:], home: home,
                                 sharesConversation: false, tokenSocket: "/tmp/hub/auth.sock",
                                 isExecutable: { $0 == "/opt/homebrew/bin/cloudflared" }, pathExists: { _ in false }))
'''
        configs = self._run_configuration(body)
        self.assertEqual(len(configs), 10)
        self.assertEqual(configs[6]['app_presence']['cogent'], {'cloudflared': '/Users/test/.local/bin/cloudflared'})
        self.assertEqual(configs[8]['app_presence']['cogent'], {'token_socket': '/tmp/hub/auth.sock'})
        self.assertEqual(configs[8]['app_presence']['web_presence'], {'token_socket': '/tmp/hub/auth.sock'})
        self.assertEqual(configs[9]['app_presence']['web_presence'],
                         {'token_socket': '/tmp/hub/auth.sock', 'cloudflared': '/opt/homebrew/bin/cloudflared'})
        self.assertNotIn('cogent', configs[9]['app_presence'])
        for config in configs[:6] + [configs[7]]:
            self.assertNotIn('cogent', config['app_presence'])
        self.assertEqual(configs[5]['app_presence']['web_presence'],
                         {'cloudflared': '/opt/homebrew/bin/cloudflared'})
        self.assertNotIn('cogent', configs[4]['app_presence'])
        self.assertNotIn('web_presence', configs[7]['app_presence'])
        configs = configs[:6]
        for config in configs[:3]:
            self.assertEqual(config['peers'], [{'device': 'fixture-device', 'grants': []}])
            self.assertNotIn('realtime', config)
            self.assertNotIn('conversation', config)
            self.assertEqual(config['app_presence']['paired_device'], 'fixture-device')
        for config in configs[3:]:
            self.assertEqual(config['peers'], [{'device': 'fixture-device', 'grants': [
                {'method': 'hub.realtime_token', 'target': None, 'expires': 4102444800, 'generation': 1}]}])
            self.assertEqual(config['app_presence']['openai_scope'], 'user/openai-bb-phone')
            realtime = config['realtime']
            self.assertEqual(realtime['broker']['timeout_secs'], 5)
            self.assertEqual(realtime['broker']['secrets'], {'openai': 'openai_bb_phone', 'gemini': 'gemini_live'})
            routes = {route['route']: route for route in realtime['routes']}
            self.assertEqual(routes['openai_realtime']['intent'], 'transcription')
            self.assertEqual(routes['openai_realtime']['endpoint'], 'https://api.openai.com/v1/realtime/client_secrets')
            self.assertEqual(routes['openai_realtime']['model'], 'gpt-4o-transcribe')
            self.assertEqual(routes['gemini_live']['secret_name'], 'gemini')
            self.assertEqual(routes['gemini_live']['endpoint'], 'https://generativelanguage.googleapis.com/v1beta/auth_tokens')
            self.assertEqual(routes['gemini_live']['ttl_secs'], 300)
            self.assertNotIn('conversation', config)
        for config, language in [(configs[4], None), (configs[5], 'en-US')]:
            self.assertEqual(config['app_presence'].get('language'), language)
            self.assertEqual([route.get('language') for route in config['realtime']['routes']], [language] * 2)
        self.assertEqual(configs[3]['realtime']['broker']['executable'], '/usr/local/bin/token-broker')
        self.assertEqual(configs[3]['realtime']['broker']['python_executable'], '/usr/bin/python3')
        self.assertEqual(configs[4]['realtime']['broker']['executable'], '/custom/token-broker')
        self.assertEqual(configs[4]['realtime']['broker']['python_executable'], '/opt/homebrew/bin/python3')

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
// LaunchServices launches may omit HOME: fall back to the resolved home, never override a real one.
precondition(Supervisor.childEnvironment([:], home: home)["HOME"] == "/Users/test")
precondition(Supervisor.childEnvironment(["HOME": "/Users/other"], home: home)["HOME"] == "/Users/other")
'''
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'environment.swift'
            path.write_text(program)
            subprocess.run(['swift', str(path)], check=True, capture_output=True, text=True, timeout=90)
