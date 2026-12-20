"""Exercise build-helper.sh's real flock and re-exec without Cargo or Xcode."""

from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "build-helper.sh"


class BuildHelperLockTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.target = self.root / "cargo target"
        self.target.mkdir()
        self.script = shutil.copy(SCRIPT, self.root)
        # Both invocations must exclude each other for the whole package step.
        # Use a single guard independent of the target spelling.
        (self.root / "helper-build-common.sh").write_text(
            r"""
package_rust_helper() {
    mkdir "$PROBE/active" || { echo "overlapping packaging" >&2; exit 1; }
    printf '%s\n' "$CARGO_TARGET_DIR" "$SOFTMAX_HELPER_LOCK_HELD" > "$4"
    sleep 0.2
    rmdir "$PROBE/active"
}
"""
        )

    def build(self, target, name, shared=True):
        env = dict(os.environ, PROBE=str(self.root), CARGO_TARGET_DIR=str(target))
        env.pop("SOFTMAX_HELPER_LOCK_HELD", None)
        env.pop("SOFTMAX_SHARED_CARGO_TARGET_DIR", None)
        if shared:
            env["SOFTMAX_SHARED_CARGO_TARGET_DIR"] = "1"
        output = self.root / name
        result = subprocess.run(
            ["bash", self.script, "hub", output],
            env=env, capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return output.read_text().splitlines()

    def test_shared_target_serializes_identical_and_aliased_paths(self):
        link = self.root / "alias"
        link.symlink_to(self.target, target_is_directory=True)
        physical = str(self.target)
        with ThreadPoolExecutor(max_workers=2) as pool:
            for alias in (physical, physical + "/", str(link)):
                with self.subTest(alias=alias):
                    first = pool.submit(self.build, physical, "first")
                    second = pool.submit(self.build, alias, "second")
                    for job in (first, second):
                        self.assertEqual(job.result(), [physical, physical])
                    self.assertTrue((self.target / ".softmax-helper.lock").is_file())

    def test_default_reexec_appends_helper_suffix_once(self):
        expected = self.target / "softmax-helpers" / "softmax-hub-link"
        self.assertEqual(self.build(self.target, "default", shared=False), [str(expected)] * 2)
        self.assertTrue((expected / ".softmax-helper.lock").is_file())
        self.assertFalse((expected / "softmax-helpers").exists())


if __name__ == "__main__":
    unittest.main()
