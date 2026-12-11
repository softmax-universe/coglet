"""Build-driver invocation contract; Cargo itself is exercised by real builds."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]
SCRIPT = ROOT / "sdk/guest-rust/build-compiled-pair.sh"


class CompiledPairDriverTests(unittest.TestCase):
    def probe(self, target, fail=False):
        with tempfile.TemporaryDirectory() as temp:
            cwd = Path(temp)
            cargo = cwd / "cargo"
            cargo.write_text(
                "#!/usr/bin/env python3\n"
                "import json,os,sys\n"
                "with open(os.environ['PROBE_LOG'],'a') as f:\n"
                " f.write(json.dumps([os.getcwd(),os.environ['CARGO_TARGET_DIR'],sys.argv[1:]])+'\\n')\n"
                "sys.exit(int(os.environ.get('PROBE_EXIT','0')))\n"
            )
            cargo.chmod(0o700)
            log = cwd / "log"
            env = {**os.environ, "PATH": str(cwd) + os.pathsep + os.environ["PATH"],
                   "PROBE_LOG": str(log), "PROBE_EXIT": "9" if fail else "0"}
            env.pop("CARGO_TARGET_DIR", None)
            if target is not None:
                env["CARGO_TARGET_DIR"] = target
            result = subprocess.run(["bash", str(SCRIPT)], cwd=cwd, env=env, check=False)
            rows = [json.loads(line) for line in log.read_text().splitlines()]
            expected = str(ROOT / "target/compiled-pair") if target is None else (
                target if target.startswith("/") else str(cwd / target))
            self.assertEqual(result.returncode, 9 if fail else 0)
            self.assertEqual(len(rows), 1 if fail else 2)
            for row, guest in zip(rows, ("face", "browser-work")):
                self.assertEqual(row[0], str(ROOT))
                self.assertEqual(row[1], expected)
                self.assertEqual(row[2], ["rustc", "--manifest-path",
                    str(ROOT / "coglets" / guest / "Cargo.toml"), "--target", "wasm32-wasip1",
                    "--release", "--lib", "--locked", "--", "-C", "link-arg=--max-memory=16777216"])

    def test_default_target_and_pinned_toolchain_cwd(self):
        self.probe(None)

    def test_relative_target_retains_caller_meaning(self):
        self.probe("relative build")

    def test_absolute_target_is_preserved(self):
        self.probe("/custom/build target")

    def test_failure_stops_before_second_guest(self):
        self.probe(None, fail=True)


if __name__ == "__main__":
    unittest.main()
