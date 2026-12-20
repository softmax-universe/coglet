"""Exercise sign-dev.sh with a fixture bundle and fake system signing tools."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from test_release import app_fixture, macho, sparkle_fixture


SCRIPT = Path(__file__).resolve().parents[1] / "sign-dev.sh"
FAKE_CODESIGN = """import json, os, plistlib, sys
from pathlib import Path
args = sys.argv[1:]
target = Path(args[-1])
with open(os.environ['SIGN_TEST_LOG'], 'a') as log:
    log.write(json.dumps(args) + '\\n')
if '--force' in args:
    identifier = args[args.index('--identifier') + 1] if '--identifier' in args else target.name
    values = (plistlib.loads(Path(args[args.index('--entitlements') + 1]).read_bytes())
              if '--entitlements' in args else {})
    records = Path(os.environ['SIGN_TEST_STATE'])
    with records.open('a') as state:
        state.write(json.dumps([str(target), identifier, values]) + '\\n')
elif '--entitlements' in args:
    records = Path(os.environ['SIGN_TEST_STATE'])
    signatures = {path: (identifier, values)
                  for path, identifier, values in map(json.loads, records.read_text().splitlines())}
    identifier, values = signatures[str(target)]
    if os.environ.get('SIGN_TEST_MUTANT') == target.name:
        values['com.apple.security.cs.allow-jit'] = True
    sys.stdout.buffer.write(plistlib.dumps(values))
    print(f'Identifier={identifier}\\nSignature=adhoc\\nCodeDirectory v=20500 flags=0x10000(runtime)',
          file=sys.stderr)
"""


class DevelopmentSigningTests(unittest.TestCase):
    def test_signs_and_verifies_nested_sparkle_and_every_helper(self):
        with tempfile.TemporaryDirectory(prefix="softmax-sign-dev-") as directory:
            root = Path(directory).resolve()
            commands = root / "bin"
            commands.mkdir()
            log = root / "calls.jsonl"
            state = root / "signatures.jsonl"
            for name, source in {
                "security": "print('')\n",
                "lipo": "print('arm64')\n",
                "codesign": FAKE_CODESIGN,
            }.items():
                path = commands / name
                path.write_text("#!" + sys.executable + "\n" + source)
                path.chmod(0o700)
            app = app_fixture(root)
            framework, _, installer, _, autoupdate = sparkle_fixture(app)
            dylib = macho(app / "Contents/Frameworks/libfixture.dylib")
            helpers = [
                macho(app / "Contents/Helpers" / name)
                for name in ("softmax-hub-link", "cogletd", "coglet-router-receiver", "coglet-hub", "coglet-browser-host", "SoftmaxMCPHost",
                             "SoftmaxBrowserHost", "SoftmaxOverlayWorker", "FutureHelper")
            ]
            environment = dict(os.environ, PATH=str(commands) + os.pathsep + os.environ["PATH"],
                               SOFTMAX_DEV_SIGNING_IDENTITY="-", SOFTMAX_DEV_IDENTITY_FILE=str(root / "identity"),
                               SIGN_TEST_LOG=str(log), SIGN_TEST_STATE=str(state))
            command = ["bash", str(SCRIPT), str(app)]
            result = subprocess.run(command, env=environment, capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stderr.decode())
            calls = [json.loads(line) for line in log.read_text().splitlines()]
            signing = [call for call in calls if "--force" in call]
            paths = [Path(call[-1]) for call in signing]
            self.assertCountEqual(paths, [framework, installer, autoupdate, dylib, *helpers, app])
            for call in signing:
                self.assertEqual(call[call.index("--options") + 1], "runtime")
                self.assertEqual(
                    "--entitlements" in call,
                    Path(call[-1]).name in ("SoftmaxOverlayWorker", "Softmax.app"),
                )
                self.assertNotIn("--deep", call)
            self.assertLess(paths.index(installer), paths.index(framework))
            self.assertLess(paths.index(autoupdate), paths.index(framework))
            browser = next(call for call in signing if Path(call[-1]).name == "coglet-browser-host")
            self.assertEqual(browser[browser.index("--identifier") + 1], "com.softmax.coglet-browser-host")
            receiver = next(call for call in signing if Path(call[-1]).name == "coglet-router-receiver")
            self.assertEqual(receiver[receiver.index("--identifier") + 1], "com.softmax.coglet-router-receiver")
            self.assertEqual(paths[-1], app)
            display = [Path(call[-1]) for call in calls if call[:1] == ["-d"] and "--entitlements" in call]
            self.assertCountEqual(display, paths)

            for name in ("coglet-router-receiver", "coglet-browser-host", "FutureHelper", "Installer.xpc", "Softmax.app"):
                with self.subTest(name=name):
                    result = subprocess.run(command, env=dict(environment, SIGN_TEST_MUTANT=name),
                                            capture_output=True, timeout=10)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(f"{name} (arm64)", result.stderr.decode())


if __name__ == "__main__":
    unittest.main()
