#!/usr/bin/env python3
"""Portable overlay build policy tests; fake tools do not qualify native Mach-O."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class OverlayPackagingTests(unittest.TestCase):
    def fixture(self, host_only=None, host="arm64", failure=""):
        with tempfile.TemporaryDirectory(prefix="overlay-package-") as temporary:
            root = Path(temporary)
            tools = root / "tools"
            tools.mkdir()
            log = root / "calls.jsonl"
            script = Path(__file__).resolve().parents[1] / "scripts/build-overlay-helper.sh"
            app = root / "app with spaces"
            (app / "scripts").mkdir(parents=True)
            shutil.copy2(script, app / "scripts" / script.name)
            tool_source = '''#!/usr/bin/env python3
import json, os, pathlib, sys
name = pathlib.Path(sys.argv[0]).name
args = sys.argv[1:]
with open(os.environ["CALL_LOG"], "a") as log:
    log.write(json.dumps([name] + args) + "\\n")
if name == "uname":
    print(os.environ["HOST_ARCH"])
elif name == "xcrun":
    if os.environ.get("FAILURE") == "compile": sys.exit(17)
    arch = args[args.index("-target") + 1].split("-")[0]
    pathlib.Path(args[args.index("-o") + 1]).write_text(arch)
elif args[0] == "-create":
    at = args.index("-output")
    pathlib.Path(args[at + 1]).write_text("|".join(pathlib.Path(p).read_text() for p in args[1:at]))
else:
    assert args[1] == "-verify_arch"
    if os.environ.get("FAILURE") == "verify": sys.exit(18)
    assert args[2] in pathlib.Path(args[0]).read_text().split("|")
'''
            for name in ("xcrun", "lipo", "uname"):
                tool = tools / name
                tool.write_text(tool_source)
                tool.chmod(0o755)
            destination = root / "bundle with spaces/Contents/Helpers/SoftmaxOverlayWorker"
            destination.parent.mkdir(parents=True)
            destination.write_text("previous-helper")
            env = dict(os.environ, PATH=str(tools) + os.pathsep + os.environ["PATH"],
                       CALL_LOG=str(log), HOST_ARCH=host, FAILURE=failure)
            env.pop("SOFTMAX_HUB_HELPER_HOST_ONLY", None)
            if host_only is not None:
                env["SOFTMAX_HUB_HELPER_HOST_ONLY"] = host_only
            result = subprocess.run(["bash", str(app / "scripts" / script.name), str(destination)],
                                    env=env, capture_output=True, timeout=20)
            calls = [json.loads(line) for line in log.read_text().splitlines()]
            if failure:
                self.assertEqual(result.returncode, 17 if failure == "compile" else 18, result.stderr)
                self.assertEqual(destination.read_text(), "previous-helper")
            else:
                self.assertEqual(result.returncode, 0, result.stderr)
                arches = [host] if host_only == "1" else ["arm64", "x86_64"]
                self.assertEqual(destination.read_text(), "|".join(arches))
                self.assertEqual(destination.stat().st_mode & 0o777, 0o755)
                compiles = [c for c in calls if c[0] == "xcrun"]
                self.assertEqual([c[c.index("-target") + 1] for c in compiles],
                                 [a + "-apple-macos14.0" for a in arches])
                verifies = [c[-1] for c in calls if c[0] == "lipo" and "-verify_arch" in c]
                self.assertEqual(verifies, arches)
                self.assertEqual(sum(c[:2] == ["lipo", "-create"] for c in calls),
                                 0 if host_only == "1" else 1)
            self.assertEqual(list(destination.parent.glob(".overlay-build.*")), [])

    def test_default_and_zero_are_universal(self):
        for value in (None, "0"):
            with self.subTest(value=value):
                self.fixture(value)

    def test_host_only_on_both_architectures(self):
        for arch in ("arm64", "x86_64"):
            with self.subTest(arch=arch):
                self.fixture("1", host=arch)

    def test_compile_failure_preserves_previous_helper(self):
        self.fixture(failure="compile")

    def test_verification_failure_preserves_previous_helper(self):
        self.fixture("1", failure="verify")


if __name__ == "__main__":
    unittest.main()
