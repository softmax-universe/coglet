#!/usr/bin/env python3
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
TESTS = {
    "coglet-hub": "peering_service::work_clock::tests::native_tests::installed_service_real_store_compiled_work_both_clock_signs",
    "coglet-runtime": "execution::work_origin::tests::peer_tests::calibration_tests::admission_tests::native_join::calibrated_native_memory_post_guest_expiry_preserves_original",
}


def main():
    with tempfile.TemporaryDirectory(prefix="work-execution-") as target:
        subprocess.run(
            ["cargo", "build", "--locked", "--release", "--target", "wasm32-wasip1"],
            cwd=ROOT / "coglets/fast-loop-work", env={**os.environ, "CARGO_TARGET_DIR": target}, check=True,
        )
        guests = Path(target) / "roles"
        subprocess.run(["bash", str(ROOT / "coglets/fast-loop-work/build-guests.sh"), str(guests)],
                       cwd=ROOT, env={**os.environ, "CARGO_TARGET_DIR": target}, check=True)
        subprocess.run(["cargo", "test", "--locked", "-p", "coglet-hub", "--features",
                        "optimizer-operator", "--test", "gate_rehearsal"], cwd=ROOT,
                       env={**os.environ, "COGLET_ROLE_GUESTS": str(guests)}, check=True)
        env = {**os.environ, "RUST_TEST_THREADS": "1",
               "COGLET_WORK_JOIN_WASM": str(guests / "fast-loop-ask.wasm")}
        for package, test in TESTS.items():
            features = ["--features", "native-engine"] if package == "coglet-runtime" else []
            result = subprocess.run(
                ["cargo", "test", "--locked", "-p", package, *features, "--lib", test,
                 "--", "--ignored", "--exact"],
                cwd=ROOT, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            )
            print(result.stdout, end="", flush=True)
            result.check_returncode()
            if result.stdout.count(f"test {test} ... ok") != 1 or not re.search(
                r"test result: ok\. 1 passed; 0 failed; 0 ignored;", result.stdout
            ):
                raise RuntimeError("Work qualification must execute each exact zero-skip test")


if __name__ == "__main__":
    main()
