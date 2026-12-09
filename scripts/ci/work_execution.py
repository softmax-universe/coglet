#!/usr/bin/env python3
"""Execute the real compiled Work/Store/native qualification, never a zero-test filter."""
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
TEST = "peering_service::work_clock::tests::native_tests::installed_service_real_store_compiled_work_both_clock_signs"


def main():
    with tempfile.TemporaryDirectory(prefix="work-execution-") as target:
        env = os.environ.copy()
        env["CARGO_TARGET_DIR"] = target
        subprocess.run(
            ["cargo", "build", "--locked", "--release", "--target", "wasm32-wasip1"],
            cwd=ROOT / "coglets/fast-loop-work", env=env, check=True,
        )
        # The guest directory's .cargo/config.toml supplies its linker memory cap.
        env = os.environ.copy()
        env["COGLET_WORK_JOIN_WASM"] = str(Path(target) / "wasm32-wasip1/release/coglet_fast_loop_work.wasm")
        env["RUST_TEST_THREADS"] = "1"
        result = subprocess.run(
            ["cargo", "test", "--locked", "-p", "coglet-hub", "--lib", TEST,
             "--", "--ignored", "--exact"],
            cwd=ROOT, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )
        print(result.stdout, end="", flush=True)
        result.check_returncode()
        if result.stdout.count(f"test {TEST} ... ok") != 1 or not re.search(
            r"test result: ok\. 1 passed; 0 failed; 0 ignored;", result.stdout
        ):
            raise RuntimeError("Work native qualification must execute exactly one zero-skip passing test")


if __name__ == "__main__":
    main()
