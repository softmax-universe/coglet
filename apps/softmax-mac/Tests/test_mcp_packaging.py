#!/usr/bin/env python3
"""Portable script contract tests with explicit fake build/lipo fixtures.

These tests do not qualify a Mach-O binary, signing, or a native build.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class MCPPackagingTests(unittest.TestCase):
    def run_fixture(self, host_only=False, fail_query=False, existing=False):
        with tempfile.TemporaryDirectory(prefix="mcp-package-") as temporary:
            root = Path(temporary)
            app = root / "app with spaces"
            scripts = app / "scripts"
            scripts.mkdir(parents=True)
            original = Path(__file__).resolve().parents[1] / "scripts/build-mcp-helper.sh"
            script = scripts / original.name
            shutil.copy2(original, script)
            tools = root / "tools"
            tools.mkdir()
            log = root / "calls.jsonl"
            swift = tools / "swift"
            swift.write_text('''#!/usr/bin/env python3
import json, os, pathlib, sys
args = sys.argv[1:]
with open(os.environ["FIXTURE_LOG"], "a") as log: log.write(json.dumps(args)+"\\n")
arch = args[args.index("--arch")+1]
binary_dir = pathlib.Path(os.environ["FIXTURE_ROOT"]) / ("native output " + arch) / "Products/Release"
if "--show-bin-path" in args:
    if os.environ.get("FAIL_QUERY") == "1": sys.exit(19)
    print(binary_dir)
else:
    binary_dir.mkdir(parents=True, exist_ok=True)
    binary = binary_dir / "SoftmaxMCPHost"
    binary.write_text("fixture-"+arch)
    binary.chmod(0o755)
''')
            swift.chmod(0o755)
            lipo = tools / "lipo"
            lipo.write_text('''#!/usr/bin/env python3
import pathlib, sys
args = sys.argv[1:]
if args[0] == "-create":
    at = args.index("-output")
    pathlib.Path(args[at+1]).write_text("|".join(pathlib.Path(p).read_text() for p in args[1:at]))
else:
    assert args[1] == "-verify_arch"
    assert "fixture-" + args[2] in pathlib.Path(args[0]).read_text()
''')
            lipo.chmod(0o755)
            destination = root / "bundle with spaces/Contents/Helpers/SoftmaxMCPHost"
            if existing:
                destination.parent.mkdir(parents=True)
                destination.write_text("existing-helper")
            env = dict(os.environ, PATH=str(tools) + os.pathsep + os.environ["PATH"],
                       FIXTURE_LOG=str(log), FIXTURE_ROOT=str(root),
                       SOFTMAX_HUB_HELPER_HOST_ONLY="1" if host_only else "0",
                       FAIL_QUERY="1" if fail_query else "0")
            result = subprocess.run(["bash", str(script), str(destination)], env=env,
                                    capture_output=True, timeout=20)
            calls = [json.loads(line) for line in log.read_text().splitlines()]
            if fail_query:
                self.assertEqual(result.returncode, 19, result.stderr)
                if existing:
                    self.assertEqual(destination.read_text(), "existing-helper")
                else:
                    self.assertFalse(destination.exists())
                return
            self.assertEqual(result.returncode, 0, result.stderr)
            expected = [os.uname().machine] if host_only else ["arm64", "x86_64"]
            self.assertEqual(destination.read_text(), "|".join("fixture-" + arch for arch in expected))
            self.assertEqual(destination.stat().st_mode & 0o777, 0o755)
            self.assertEqual(len(calls), 2 * len(expected))
            for index, arch in enumerate(expected):
                build, query = calls[2 * index:2 * index + 2]
                self.assertEqual(build[build.index("--arch") + 1], arch)
                self.assertEqual(query[query.index("--arch") + 1], arch)
                self.assertIn("--product", build)
                self.assertIn("--show-bin-path", query)
                for option in ("--package-path", "--configuration", "--scratch-path"):
                    self.assertEqual(build[build.index(option) + 1], query[query.index(option) + 1])
            self.assertEqual(list(destination.parent.glob(".SoftmaxMCPHost.*")), [])

    def test_universal_uses_reported_native_layout_and_preserves_spaces(self):
        self.run_fixture()

    def test_host_only_uses_reported_native_layout(self):
        self.run_fixture(host_only=True)

    def test_failed_path_query_preserves_existing_helper(self):
        self.run_fixture(fail_query=True, existing=True)

    def test_failed_path_query_does_not_publish_helper(self):
        self.run_fixture(fail_query=True)


if __name__ == "__main__":
    unittest.main()
