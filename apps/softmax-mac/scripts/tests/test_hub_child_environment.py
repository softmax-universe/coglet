"""Exercise the real Swift PATH helper when a Swift toolchain is installed."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

APP = Path(__file__).resolve().parents[2]
SOURCE = APP / 'Sources/SoftmaxApp/CogentHubSupervisor.swift'


class HubChildEnvironmentTests(unittest.TestCase):
    def test_launch_uses_child_environment_and_overlay_module_is_independent(self):
        source = SOURCE.read_text()
        self.assertIn('process.environment = Self.childEnvironment(', source)
        overlay = APP / 'Sources/SoftmaxApp/Overlay/OverlayImageCardView.swift'
        self.assertNotIn('ValidatedWorkspaceFile', overlay.read_text())
        self.assertTrue((APP / 'Sources/SoftmaxApp/OverlayImageDecoder.swift').exists())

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
