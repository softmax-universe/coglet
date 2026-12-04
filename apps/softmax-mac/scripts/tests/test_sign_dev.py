"""Execute development signing orchestration with explicit fake commands.

This verifies argv/policy only, not a real signature or Keychain qualification.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "sign-dev.sh"


class DevelopmentSigningTests(unittest.TestCase):
    def test_every_component_and_outer_app_use_runtime_without_exception_entitlements(self):
        with tempfile.TemporaryDirectory(prefix="mcp-sign-dev-") as directory:
            root = Path(directory)
            commands = root / "bin"
            commands.mkdir()
            log = root / "calls.jsonl"
            for name, source in {
                "security": "print('')\n",
                "codesign": "import json,os,sys\nwith open(os.environ['SIGN_TEST_LOG'],'a') as f: f.write(json.dumps(sys.argv[1:])+'\\n')\n",
            }.items():
                path = commands / name
                path.write_text("#!" + sys.executable + "\n" + source)
                path.chmod(0o700)
            app = root / "Softmax.app"
            frameworks = app / "Contents" / "Frameworks"
            helpers = app / "Contents" / "Helpers"
            frameworks.mkdir(parents=True)
            helpers.mkdir()
            (frameworks / "Fixture.framework").mkdir()
            (frameworks / "libfixture.dylib").touch()
            for helper in ("softmax-hub-link", "cogletd", "coglet-hub", "SoftmaxMCPHost"):
                (helpers / helper).touch()
            environment = dict(os.environ, PATH=str(commands) + os.pathsep + os.environ["PATH"],
                               SOFTMAX_DEV_SIGNING_IDENTITY="-", SOFTMAX_DEV_IDENTITY_FILE=str(root / "identity"),
                               SIGN_TEST_LOG=str(log))
            result = subprocess.run(["bash", str(SCRIPT), str(app)], env=environment, capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stderr.decode())
            calls = [json.loads(line) for line in log.read_text().splitlines()]
            signing = [call for call in calls if "--force" in call]
            expected = {str(path) for path in [*frameworks.iterdir(), *helpers.iterdir(), app]}
            self.assertEqual({call[-1] for call in signing}, expected)
            self.assertEqual(len(signing), len(expected))
            for call in signing:
                self.assertEqual(call[call.index("--options") + 1], "runtime")
                self.assertNotIn("--entitlements", call)
                self.assertNotIn("--deep", call)
            self.assertEqual(signing[-1][-1], str(app))


if __name__ == "__main__":
    unittest.main()
